use std::borrow::Cow;
use std::sync::Arc;

use itertools::Itertools as _;
use nohash_hasher::{IntMap, IntSet};
use re_arrow_util::ArrowArrayDowncastRef as _;
use re_chunk_store::{LatestAtQuery, RangeQuery, RowId};
use re_log_types::{
    TimeInt,
    external::arrow::{self, array::Array as _},
    hash::Hash64,
};
use re_query::LatestAtResults;
use re_types_core::{Archetype, ComponentIdentifier};
use re_viewer_context::{
    DataResult, QueryContext, QueryRange, ViewContext, ViewQuery, ViewerContext,
    VisualizabilityConstraints, VisualizerComponentSource,
};

use crate::blueprint_resolved_results::{
    ActiveRemapping, BlueprintResolvedLatestAtResults, BlueprintResolvedRangeResults,
    CheckedComponentSource, ComponentSourcesMap, RemappingSource, ValueSource,
};
use crate::combined_sources::{combine_latest_at, combine_range};
use crate::component_mapping_query_plan::{
    ComponentMappingQueryPlan, annotation_context_resolves, has_non_empty_override,
};
use crate::{BlueprintResolvedResults, ComponentMappingError};

/// Resolve a visible time range — the range of a [`QueryRange::TimeRange`] — into absolute times.
///
/// Cursor-relative boundaries resolve against the current time cursor, falling back to
/// [`TimeInt::ZERO`] when there is none. Every view that queries a time range must resolve it this
/// way, or two views given the same range would end up showing different data.
pub fn resolve_visible_time_range(
    ctx: &ViewerContext<'_>,
    time_range: &re_sdk_types::encodings::TimeRange,
) -> re_log_types::AbsoluteTimeRange {
    let cursor = ctx.time_ctrl.time_int().unwrap_or(TimeInt::ZERO);
    re_log_types::AbsoluteTimeRange::from_relative_time_range(time_range, cursor)
}

pub use re_viewer_context::ComponentCastRule;

/// Casts to a `ListArray` with values matching `target_value_datatype`.
///
/// Returns `source` unchanged if already the correct type (zero-copy).
fn cast_list_array(
    source: &arrow::array::ListArray,
    target_list_datatype: &arrow::datatypes::DataType,
) -> Result<arrow::array::ListArray, arrow::error::ArrowError> {
    // Happy path: already the right type.
    if source.data_type() == target_list_datatype {
        return Ok(source.clone());
    }

    // Cast the entire list array to the target type, handling both value type
    // changes (e.g., Int32 → Float32) and structural changes (e.g., FixedSizeList → List).
    let casted = arrow::compute::cast(source, target_list_datatype)?;

    casted
        .try_downcast_array::<arrow::array::ListArray>()
        .map_err(|err| {
            arrow::error::ArrowError::CastError(format!("Expected a ListArray after cast: {err}"))
        })
}

/// How to decide the cast destination for a remapped target slot.
enum CastTarget {
    /// Cast to a fixed datatype or skip the cast entirely when `None`.
    Fixed(Option<arrow::datatypes::DataType>),

    /// Derive the destination from the element datatype via the rule.
    Polymorphic(ComponentCastRule),
}

impl CastTarget {
    /// The datatype to cast a list of `value_type` elements to, if any.
    fn datatype_for(
        &self,
        value_type: &arrow::datatypes::DataType,
    ) -> Option<arrow::datatypes::DataType> {
        match self {
            Self::Fixed(dt) => dt.clone(),
            Self::Polymorphic(rule) => rule.datatype_for(value_type).cloned(),
        }
    }
}

/// Hash of the ids of `chunks`, in order.
pub fn recording_chunks_hash(chunks: &[re_chunk_store::Chunk]) -> Hash64 {
    use std::hash::{BuildHasher as _, Hash as _, Hasher as _};

    let mut hasher = re_log_types::hash::HASH_RANDOM_STATE.build_hasher();
    chunks.len().hash(&mut hasher);
    for chunk in chunks {
        chunk.id().hash(&mut hasher);
    }
    Hash64::from_u64(hasher.finish())
}

/// Applies the selector of `mapping` to every row of `arr`, if it has one.
pub fn apply_selector(
    mapping: &ActiveRemapping,
    arr: arrow::array::ListArray,
) -> Result<arrow::array::ListArray, ComponentMappingError> {
    let Some(selector) = &mapping.selector else {
        return Ok(arr);
    };
    Ok(re_lenses::default_runtime()
        .execute_per_row(selector, &arr)
        .map_err(ComponentMappingError::SelectorExecutionFailed)?
        .unwrap_or_else(|| {
            arrow::array::ListArray::new_null(
                arrow::datatypes::Field::new_list_field(arr.value_type(), true).into(),
                arr.len(),
            )
        }))
}

/// Applies the component mapping's selector, then casts to the target datatype.
fn transform_chunk(
    target: ComponentIdentifier,
    mapping: &ActiveRemapping,
    cast: &CastTarget,
    chunk: &re_chunk_store::Chunk,
) -> Result<re_chunk_store::Chunk, ComponentMappingError> {
    let source = match mapping.source_component() {
        Some(component) => component,
        None => {
            chunk
                .components()
                .component_descriptors()
                .exactly_one()
                .map_err(|descriptors| {
                    ComponentMappingError::ColumnChunkComponents(descriptors.count())
                })?
                .component
        }
    };

    // Keep the chunk (and its id) when an identity mapping would not change its datatype.
    if mapping.is_identity(target)
        && let Some(arr) = chunk.components().get_array(source)
    {
        let value_type = arr.value_type();
        if cast
            .datatype_for(&value_type)
            .is_none_or(|dt| dt == value_type)
        {
            return Ok(chunk.clone());
        }
    }

    chunk.with_shadowed_component(source, target, |arr| {
        let transformed = apply_selector(mapping, arr)?;

        // Apply casting if target datatype is known.
        if let Some(dt) = cast.datatype_for(&transformed.value_type()) {
            cast_list_values(&transformed, dt)
        } else {
            Ok(transformed)
        }
    })
}

/// Casts `array` to a list of `value_datatype`.
pub fn cast_list_values(
    array: &arrow::array::ListArray,
    value_datatype: arrow::datatypes::DataType,
) -> Result<arrow::array::ListArray, ComponentMappingError> {
    // TODO(grtlr): Ideally we'd make a more informed guess about nullability here.
    // But in the context of components setting the `ListArray` to nullable is the safe choice.
    let target_field = Arc::new(arrow::datatypes::Field::new_list_field(
        value_datatype,
        true,
    ));

    // If every row is null, there are no values to convert, so the nulls can take the target type
    // directly. This happens e.g. when a selector produces no output: its nulls keep the source
    // type, and Arrow refuses to cast between unrelated types even when no row holds a value.
    if array.null_count() == array.len() {
        return Ok(arrow::array::ListArray::new_null(target_field, array.len()));
    }

    let target_list_datatype = arrow::datatypes::DataType::List(target_field);
    cast_list_array(array, &target_list_datatype).map_err(|err| ComponentMappingError::CastFailed {
        source_datatype: array.data_type().clone(),
        target_datatype: target_list_datatype,
        err: Arc::new(err),
    })
}

/// Decide how the cast destination is chosen for one remapped target slot.
///
/// With a polymorphic `rule`, the destination is derived per-chunk from the post-selector
/// element datatype. Without a rule, fall back to the target component's
/// reflection-registered datatype.
fn cast_target_for_remapping(
    rule: Option<ComponentCastRule>,
    target: &ComponentIdentifier,
    reflection: &re_types_core::reflection::Reflection,
) -> CastTarget {
    match rule {
        Some(rule) => CastTarget::Polymorphic(rule),
        None => CastTarget::Fixed(reflection.lookup_datatype(*target).cloned()),
    }
}

/// Whether the chunks of `remapping`'s source are used for `target` as they are.
///
/// That is the case for a source component that is the target, without a selector or cast rule.
/// A table column is never used as it is: its chunks always go through the selector and cast, and
/// are added to the query results.
fn uses_source_as_is(
    target: ComponentIdentifier,
    remapping: &ActiveRemapping,
    cast_rule: Option<ComponentCastRule>,
) -> bool {
    remapping.is_identity(target) && cast_rule.is_none()
}

/// Applies `remapping` to the range query chunks of its source for `target`.
///
/// Returns `None` if the chunks are used as they are.
fn transform_range_chunks(
    target: ComponentIdentifier,
    remapping: &ActiveRemapping,
    cast_rule: Option<ComponentCastRule>,
    reflection: &re_types_core::reflection::Reflection,
    chunks: &[re_chunk_store::Chunk],
) -> Result<Option<Vec<re_chunk_store::Chunk>>, ComponentMappingError> {
    if uses_source_as_is(target, remapping, cast_rule) {
        return Ok(None);
    }
    let cast = cast_target_for_remapping(cast_rule, &target, reflection);
    chunks
        .iter()
        .map(|chunk| transform_chunk(target, remapping, &cast, chunk))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Applies `remapping` to the latest-at unit chunk of its source for `target`.
///
/// Returns `None` if the chunk is used as it is.
fn transform_unit_chunk(
    target: ComponentIdentifier,
    remapping: &ActiveRemapping,
    cast_rule: Option<ComponentCastRule>,
    reflection: &re_types_core::reflection::Reflection,
    chunk: &re_chunk_store::UnitChunkShared,
) -> Result<Option<re_chunk_store::UnitChunkShared>, ComponentMappingError> {
    if uses_source_as_is(target, remapping, cast_rule) {
        return Ok(None);
    }
    let cast = cast_target_for_remapping(cast_rule, &target, reflection);
    let chunk = transform_chunk(target, remapping, &cast, chunk)?;
    Ok(Some(
        Arc::new(chunk)
            .to_unit()
            .expect("The source chunk was a unit chunk."),
    ))
}

/// The values of `column` in the table of the view, as a static unit chunk of `entity_path` that
/// has them as the component `target`.
///
/// The chunk shares the Arrow buffers of the column values, so they are not copied.
/// The chunk id follows the row id of the values, so it stays the same as long as they do.
fn table_column_chunk(
    ctx: &ViewContext<'_>,
    entity_path: &re_log_types::EntityPath,
    target: ComponentIdentifier,
    column: &re_viewer_context::ColumnName,
) -> Result<re_chunk_store::UnitChunkShared, ComponentMappingError> {
    let column_failed = |err| ComponentMappingError::ColumnFailed {
        column: column.clone(),
        err,
    };
    let table_columns = ctx
        .table_columns()
        .ok_or_else(|| ComponentMappingError::NoTable(column.clone()))?;
    let re_viewer_context::ColumnValues { row_id, values } = table_columns
        .column(column)
        .ok_or_else(|| ComponentMappingError::ColumnNotFound(column.clone()))?
        .map_err(column_failed)?;

    let chunk = re_chunk::Chunk::builder_with_id(
        re_chunk::ChunkId::from_tuid(row_id.as_tuid()),
        entity_path.clone(),
    )
    .with_row(
        row_id,
        // Table rows are always static.
        re_log_types::TimePoint::STATIC,
        [(re_types_core::ComponentDescriptor::partial(target), values)],
    )
    .build()
    .map_err(|err| column_failed(Arc::new(err)))?;
    Ok(Arc::new(chunk)
        .to_unit()
        .expect("The column chunk has exactly one row."))
}

/// Determines the exact reason why a component was not found.
fn component_not_found_error(
    component: ComponentIdentifier,
    entity_path: &re_log_types::EntityPath,
    missing_virtual_chunks: &[re_chunk_store::ChunkId],
    manifest_pending: bool,
    entity_db: &re_entity_db::EntityDb,
    store_engine: &re_query::StorageEngineReadGuard<'_>,
    timeline_name: Option<re_log_types::TimelineName>,
) -> ComponentMappingError {
    // Check whether the component is *ever* present on this entity.
    // Since static data would show up in both latest-at & range queries, we only care about temporal data here.
    if timeline_name.is_some_and(|timeline_name| {
        entity_db.entity_has_temporal_data_on_timeline_for_component(
            store_engine,
            &timeline_name,
            entity_path,
            component,
        )
    }) {
        ComponentMappingError::NoComponentDataForQuery(component)
    } else {
        // Check whether the data *might* come in later.
        if !missing_virtual_chunks.is_empty()
            && let Some(rrd_manifest) = entity_db.rrd_manifest_index().manifest()
        {
            let store = store_engine.store();

            let timeline = timeline_name
                .and_then(|timeline_name| store.schema().timelines().get(&timeline_name).copied());

            for missing_root_chunk_id in missing_virtual_chunks
                .iter()
                .flat_map(|chunk_id| store.find_root_chunks(chunk_id))
            {
                if let Some(per_component) = rrd_manifest.static_map().get(entity_path)
                    && per_component.get(&component) == Some(&missing_root_chunk_id)
                {
                    return ComponentMappingError::NoComponentDataForQueryButIsFetchable(component);
                }

                if let Some(timeline) = &timeline
                    && let Some(per_timeline) = rrd_manifest.temporal_map().get(entity_path)
                    && let Some(per_component) = per_timeline.get(timeline)
                    && let Some(per_chunk) = per_component.get(&component)
                    && per_chunk.contains_key(&missing_root_chunk_id)
                {
                    return ComponentMappingError::NoComponentDataForQueryButIsFetchable(component);
                }
            }
        }

        // Seems the lack of data is just specific to our current query.
        let available_components = store_engine.schema().all_components_for_entity(entity_path);
        if manifest_pending
            || available_components.is_some_and(|components| components.contains(&component))
        {
            ComponentMappingError::NoComponentDataForQuery(component)
        } else {
            // The component does not exist on the entity - maybe it's a typo, so provide similar.
            ComponentMappingError::component_not_present_on_entity(
                component,
                available_components.into_iter().flatten().copied(),
            )
        }
    }
}

/// Queries for the given `components` using range semantics with blueprint support.
/// All rows use the annotations in effect at the start of the range.
///
/// Data will be resolved, in order of priority:
/// - Data overrides from the blueprint
/// - Data resolved from annotation context, when selected
/// - Data from the recording
/// - Default data from the blueprint
/// - Fallback from the visualizer
/// - Placeholder from the component.
///
/// Data should be accessed via the [`crate::BlueprintResolvedResultsExt`] trait which is implemented for
/// [`crate::BlueprintResolvedResults`].
pub fn range_with_blueprint_resolved_data<'a>(
    ctx: &'a ViewContext<'a>,
    range_query: &RangeQuery,
    data_result: &'a re_viewer_context::DataResult,
    components: impl IntoIterator<Item = ComponentIdentifier>,
    visualizer_instruction: &'a re_viewer_context::VisualizerInstruction,
) -> BlueprintResolvedRangeResults<'a> {
    re_tracing::profile_function!(data_result.entity_path.to_string());

    let query_info = ctx
        .viewer_ctx
        .view_class_registry()
        .visualizer_query_info(visualizer_instruction.visualizer_type);
    let mut queried_components = components.into_iter().collect::<IntSet<_>>();
    let annotation_query = add_annotation_context_components(&mut queried_components, query_info);
    let visualizer_constraints = query_info.map(|info| &info.constraints);

    // TODO(andreas): It would be great to avoid querying for overrides & store values that aren't used due to explicit source components.
    // Logic gets surprisingly complicated quickly though.

    let overrides = query_overrides(
        ctx.viewer_ctx,
        visualizer_instruction,
        queried_components.iter().copied(),
    );

    let ComponentMappingQueryPlan {
        recording_queried_components,
        mut component_sources,
    } = ComponentMappingQueryPlan::new(
        Some(&visualizer_instruction.component_mappings),
        annotation_query,
        &overrides,
        queried_components,
    );

    let manifest_pending = ctx.recording().is_downloading_manifest();
    let engine = ctx.recording_engine();
    let mut store_results = engine.cache().range(
        re_chunk_store::ChunkTrackingMode::Report,
        range_query,
        &data_result.entity_path,
        recording_queried_components.iter().copied(),
    );

    // Now that we know which store components are present, we can auto-determine all component sources that haven't been explicitly assigned yet.
    auto_determine_remaining_sources(
        annotation_query,
        &mut component_sources,
        recording_queried_components,
        |component| store_results.components.contains_key(&component),
        visualizer_constraints,
        &overrides,
    );

    // Buffer remapped components so every mapping reads the original query results.
    // This keeps chained mappings independent of their iteration order.
    let mut remapped_store_results = Vec::new();

    // Process sources - find missing components in the store and apply remappings.
    #[expect(clippy::iter_over_hash_type)]
    for (target, checked_source) in &mut component_sources {
        if checked_source.error().is_some() {
            continue;
        }

        // Sources that don't read values have no remappings.
        let Some(remappings) = checked_source.remappings() else {
            continue;
        };

        // The chunks of a source from the recording or the table.
        // Borrow instead of removing because multiple mappings may reference the same source.
        let lookup = |remapping: &ActiveRemapping| match &remapping.source {
            RemappingSource::Component(component) => store_results
                .components
                .get(component)
                .map(Cow::Borrowed)
                .ok_or_else(|| {
                    component_not_found_error(
                        *component,
                        &data_result.entity_path,
                        store_results.missing_chunks(),
                        manifest_pending,
                        ctx.recording(),
                        &engine,
                        Some(range_query.timeline),
                    )
                }),
            RemappingSource::Column(column) => {
                table_column_chunk(ctx, &data_result.entity_path, *target, column)
                    .map(|unit| Cow::Owned(vec![Arc::unwrap_or_clone(unit.into_chunk())]))
            }
        };

        let cast_rule = query_info
            .and_then(|info| info.component_cast_rules.get(target))
            .copied();
        let result = if let [remapping] = remappings.as_slice() {
            lookup(remapping).map(|chunks| {
                // Preserve source identity before transformations allocate new chunk IDs.
                let recording_result_hash = recording_chunks_hash(&chunks);
                let chunks = transform_range_chunks(
                    *target,
                    remapping,
                    cast_rule,
                    ctx.viewer_ctx.reflection(),
                    &chunks,
                );
                (recording_result_hash, chunks)
            })
        } else {
            combine_range(
                *target,
                remappings,
                cast_rule,
                ctx.viewer_ctx.reflection(),
                lookup,
            )
            .map(|(recording_result_hash, chunks)| (recording_result_hash, Ok(Some(chunks))))
        };

        let source_hash = result.as_ref().map_or(Hash64::ZERO, |(hash, _)| *hash);
        checked_source.recording_result_hash =
            cast_rule.map_or(source_hash, |rule| Hash64::hash((source_hash, rule)));
        match result.and_then(|(_, chunks)| chunks) {
            Ok(Some(chunks)) => remapped_store_results.push((*target, chunks)),
            Ok(None) => {}
            Err(err) => checked_source.set_error(err),
        }
    }
    store_results.components.extend(remapped_store_results);

    let query_context = QueryContext {
        view_ctx: ctx,
        target_entity_path: &data_result.entity_path,
        instruction_id: Some(visualizer_instruction.id),
        archetype_name: None,
        query: LatestAtQuery::new(range_query.timeline, range_query.range.min),
        annotation_context: None,
    };

    drop(engine);
    let resolved_annotations = lookup_annotations(&query_context, &component_sources);
    let annotation_context = resolved_annotations.annotations();
    let mut results = BlueprintResolvedRangeResults {
        pending_data: manifest_pending
            || store_results.any_missing_chunks()
            || resolved_annotations.is_pending()
            || overrides.any_missing_chunks()
            || ctx.query_result.view_defaults.any_missing_chunks(),
        annotation_input_hash: Hash64::ZERO,
        overrides,
        store_results,
        query_context,
        view_defaults: &ctx.query_result.view_defaults,
        component_sources,
        annotation_resolved: IntMap::default(),
        annotation_context_row_id: annotation_context.map(re_viewer_context::Annotations::row_id),
    };
    results.resolve_annotation_context(annotation_context, annotation_query, range_query.timeline);
    results
}

/// Queries for the given `components` using latest-at semantics with blueprint support.
///
/// Data will be resolved, in order of priority:
/// - Data overrides from the blueprint
/// - Data resolved from annotation context, when selected
/// - Data from the recording
/// - Default data from the blueprint
/// - Fallback from the visualizer
/// - Placeholder from the component.
///
/// Data should be accessed via the [`crate::BlueprintResolvedResultsExt`] trait which is implemented for
/// [`crate::BlueprintResolvedResults`].
pub fn latest_at_with_blueprint_resolved_data<'a>(
    ctx: &'a ViewContext<'a>,
    latest_at_query: &LatestAtQuery,
    data_result: &'a re_viewer_context::DataResult,
    components: impl IntoIterator<Item = ComponentIdentifier>,
    visualizer_instruction: Option<&'a re_viewer_context::VisualizerInstruction>,
) -> BlueprintResolvedLatestAtResults<'a> {
    latest_at_with_blueprint_resolved_data_and_cast_policy(
        ctx,
        latest_at_query,
        data_result,
        components,
        visualizer_instruction,
        CastPolicy::Visualizer,
    )
}

#[derive(Clone, Copy)]
pub enum CastPolicy {
    /// Apply the visualizer's per-component rules, if any.
    Visualizer,

    /// Use ordinary component remapping so typed editors read values without visualizer-specific casts.
    Component,
}

pub fn latest_at_with_blueprint_resolved_data_and_cast_policy<'a>(
    ctx: &'a ViewContext<'a>,
    latest_at_query: &LatestAtQuery,
    data_result: &'a re_viewer_context::DataResult,
    components: impl IntoIterator<Item = ComponentIdentifier>,
    visualizer_instruction: Option<&'a re_viewer_context::VisualizerInstruction>,
    cast_policy: CastPolicy,
) -> BlueprintResolvedLatestAtResults<'a> {
    // This is called very frequently, don't put a profile scope here.

    let query_info = visualizer_instruction.and_then(|instruction| {
        ctx.viewer_ctx
            .view_class_registry()
            .visualizer_query_info(instruction.visualizer_type)
    });
    let mut recording_queried_components = components.into_iter().collect::<IntSet<_>>();
    let annotation_query =
        add_annotation_context_components(&mut recording_queried_components, query_info);
    let visualizer_constraints = query_info.map(|info| &info.constraints);

    // TODO(andreas): It would be great to avoid querying for overrides & store values that aren't used due to explicit source components.
    // Logic gets surprisingly complicated quickly though.

    let overrides = if let Some(visualizer_instruction) = visualizer_instruction {
        query_overrides(
            ctx.viewer_ctx,
            visualizer_instruction,
            recording_queried_components.iter().copied(),
        )
    } else {
        query_overrides_at_path(
            ctx.viewer_ctx,
            data_result.override_base_path(),
            recording_queried_components.iter().copied(),
        )
    };

    let ComponentMappingQueryPlan {
        recording_queried_components: queried_components,
        mut component_sources,
    } = ComponentMappingQueryPlan::new(
        visualizer_instruction.map(|instruction| &instruction.component_mappings),
        annotation_query,
        &overrides,
        recording_queried_components,
    );

    let manifest_pending = ctx.recording().is_downloading_manifest();
    let engine = ctx.viewer_ctx.recording_engine();
    let mut store_results = engine.cache().latest_at(
        re_chunk_store::ChunkTrackingMode::Report,
        latest_at_query,
        &data_result.entity_path,
        queried_components.iter().copied(),
    );

    // Now that we know which store components are present, we can auto-determine all component sources that haven't been explicitly assigned yet.
    auto_determine_remaining_sources(
        annotation_query,
        &mut component_sources,
        queried_components,
        |component| store_results.components.contains_key(&component),
        visualizer_constraints,
        &overrides,
    );

    // Buffer remapped components so every mapping reads the original query results.
    // This keeps chained mappings independent of their iteration order.
    let mut remapped_store_results = Vec::new();

    // Process sources - find missing components in the store and apply remappings.
    #[expect(clippy::iter_over_hash_type)]
    for (target, checked_source) in &mut component_sources {
        if checked_source.error().is_some() {
            continue;
        }

        // Sources that don't read values have no remappings.
        let Some(remappings) = checked_source.remappings() else {
            continue;
        };

        // The unit chunk of a source from the recording or the table.
        let lookup = |remapping: &ActiveRemapping| match &remapping.source {
            RemappingSource::Component(component) => store_results
                .components
                .get(component)
                .map(Cow::Borrowed)
                .ok_or_else(|| {
                    component_not_found_error(
                        *component,
                        &data_result.entity_path,
                        store_results.missing_chunks(),
                        manifest_pending,
                        ctx.viewer_ctx.recording(),
                        &engine,
                        latest_at_query.timeline(),
                    )
                }),
            RemappingSource::Column(column) => {
                table_column_chunk(ctx, &data_result.entity_path, *target, column).map(Cow::Owned)
            }
        };

        let cast_rule = match cast_policy {
            CastPolicy::Visualizer => query_info
                .and_then(|info| info.component_cast_rules.get(target))
                .copied(),
            CastPolicy::Component => None,
        };
        let result = if let [remapping] = remappings.as_slice() {
            lookup(remapping).map(|chunk| {
                let recording_result_hash = Hash64::hash(chunk.row_id());
                let chunk = transform_unit_chunk(
                    *target,
                    remapping,
                    cast_rule,
                    ctx.viewer_ctx.reflection(),
                    &chunk,
                );
                (recording_result_hash, chunk)
            })
        } else {
            combine_latest_at(
                *target,
                remappings,
                cast_rule,
                ctx.viewer_ctx.reflection(),
                lookup,
            )
            .map(|(recording_result_hash, chunk)| (recording_result_hash, Ok(Some(chunk))))
        };

        let source_hash = result.as_ref().map_or(Hash64::ZERO, |(hash, _)| *hash);
        checked_source.recording_result_hash =
            cast_rule.map_or(source_hash, |rule| Hash64::hash((source_hash, rule)));
        match result.and_then(|(_, chunk)| chunk) {
            Ok(Some(chunk)) => remapped_store_results.push((*target, chunk)),
            Ok(None) => {}
            Err(err) => checked_source.set_error(err),
        }
    }
    store_results.components.extend(remapped_store_results);

    let query_context = QueryContext {
        view_ctx: ctx,
        target_entity_path: &data_result.entity_path,
        instruction_id: visualizer_instruction.map(|instruction| instruction.id),
        archetype_name: None,
        query: latest_at_query.clone(),
        annotation_context: None,
    };

    drop(engine);
    let resolved_annotations = lookup_annotations(&query_context, &component_sources);
    let annotation_context = resolved_annotations.annotations();
    let mut results = BlueprintResolvedLatestAtResults {
        pending_data: manifest_pending
            || store_results.any_missing_chunks()
            || resolved_annotations.is_pending()
            || overrides.any_missing_chunks()
            || ctx.query_result.view_defaults.any_missing_chunks(),
        annotation_input_hash: Hash64::ZERO,
        overrides,
        store_results,
        view_defaults: &ctx.query_result.view_defaults,
        query_context,
        component_sources,
        annotation_resolved: IntMap::default(),
        annotation_context_row_id: annotation_context.map(re_viewer_context::Annotations::row_id),
    };
    results.resolve_annotation_context(annotation_context, annotation_query);
    results
}

/// Computes the component sources for all components not yet present in `component_sources` by checking for overrides and store results.
fn auto_determine_remaining_sources(
    annotation_context: Option<&re_viewer_context::AnnotationContextQuery>,
    component_sources: &mut ComponentSourcesMap<'_>,
    queried_components: IntSet<ComponentIdentifier>,
    has_store_result: impl Fn(ComponentIdentifier) -> bool,
    visualizer_constraints: Option<&VisualizabilityConstraints>,
    overrides: &LatestAtResults,
) {
    #[expect(clippy::iter_over_hash_type)] // Doing that to fill another hashmap.
    for component in queried_components {
        let std::collections::hash_map::Entry::Vacant(entry) = component_sources.entry(component)
        else {
            continue;
        };

        let has_annotation_ids = annotation_context.is_some_and(|context| {
            has_store_result(context.class_ids)
                || context.keypoint_ids.is_some_and(&has_store_result)
        });

        let is_required = visualizer_constraints
            .is_some_and(|constraints| constraints.is_required_component(component));
        let checked_source = if has_non_empty_override(overrides, component) {
            CheckedComponentSource::new(Cow::Owned(VisualizerComponentSource::Override))
        } else if has_store_result(component) || is_required {
            // Required components must remain recording-backed when auto-mapped: a view default
            // cannot make an otherwise incompatible entity satisfy a visualizer's requirements.
            CheckedComponentSource::new(Cow::Owned(VisualizerComponentSource::simple_map(
                component,
            )))
            .with_remappings(vec1::vec1![ActiveRemapping {
                source: RemappingSource::Component(component),
                selector: None,
            }])
        } else if annotation_context_resolves(annotation_context, component) && has_annotation_ids {
            CheckedComponentSource::new(Cow::Owned(VisualizerComponentSource::AnnotationContext))
        } else {
            CheckedComponentSource::new(Cow::Owned(VisualizerComponentSource::Default))
        };

        entry.insert(checked_source);
    }
}

fn lookup_annotations(
    ctx: &QueryContext<'_>,
    sources: &ComponentSourcesMap<'_>,
) -> crate::AnnotationLookup {
    if sources
        .values()
        .any(|source| matches!(source.value_source(), Some(ValueSource::AnnotationContext)))
    {
        crate::AnnotationMapCache::find(
            &ctx.view_ctx
                .viewer_ctx
                .active_recording_store_view_context(),
            &ctx.query,
            ctx.target_entity_path,
        )
    } else {
        crate::AnnotationLookup::Ready(None)
    }
}

fn add_annotation_context_components<'a>(
    components: &mut IntSet<ComponentIdentifier>,
    info: Option<&'a re_viewer_context::VisualizerQueryInfo>,
) -> Option<&'a re_viewer_context::AnnotationContextQuery> {
    let query = info?.annotation_context.as_ref()?;
    if !query
        .targets
        .iter()
        .any(|target| components.contains(&target.descriptor().component))
    {
        return None;
    }
    components.insert(query.class_ids);
    components.extend(query.keypoint_ids);
    Some(query)
}

fn query_overrides(
    ctx: &ViewerContext<'_>,
    visualizer_instruction: &re_viewer_context::VisualizerInstruction,
    components: impl IntoIterator<Item = ComponentIdentifier>,
) -> LatestAtResults {
    if visualizer_instruction.component_overrides.is_empty() {
        LatestAtResults::empty("<overrides>".into(), ctx.current_query())
    } else {
        query_overrides_at_path(
            ctx,
            &visualizer_instruction.override_path,
            components
                .into_iter()
                .filter(|c| visualizer_instruction.component_overrides.contains(c)),
        )
    }
}

fn query_overrides_at_path(
    ctx: &ViewerContext<'_>,
    blueprint_path: &re_log_types::EntityPath,
    components: impl IntoIterator<Item = ComponentIdentifier>,
) -> LatestAtResults {
    // First see if any components have overrides.
    let mut overrides = LatestAtResults::empty("<overrides>".into(), ctx.current_query());

    let blueprint_engine = &ctx.store_context.blueprint.storage_engine();

    for component in components {
        // TODO(andreas): Batch these queries?
        let component_override_result = blueprint_engine.cache().latest_at(
            re_chunk_store::ChunkTrackingMode::Report,
            ctx.blueprint_query,
            blueprint_path,
            [component],
        );

        // If we successfully find a non-empty override, add it to our results.
        if let Some(value) = component_override_result.get_if_loaded(component) {
            let index = value.index(ctx.blueprint_query.timeline().as_ref());

            // NOTE: This can never happen, but I'd rather it happens than an unwrap.
            re_log::debug_assert!(index.is_some(), "{value:#?}");
            let index = index.unwrap_or((TimeInt::STATIC, RowId::ZERO));

            overrides.add(component, index, value.clone());
        }
    }
    overrides
}

pub trait DataResultQuery {
    fn latest_at_with_blueprint_resolved_data<'a, A: re_types_core::Archetype>(
        &'a self,
        ctx: &'a ViewContext<'a>,
        latest_at_query: &'a LatestAtQuery,
        visualizer_instruction: Option<&'a re_viewer_context::VisualizerInstruction>,
    ) -> BlueprintResolvedLatestAtResults<'a>;

    fn latest_at_with_blueprint_resolved_data_for_component<'a>(
        &'a self,
        ctx: &'a ViewContext<'a>,
        latest_at_query: &'a LatestAtQuery,
        component: ComponentIdentifier,
        visualizer_instruction: Option<&'a re_viewer_context::VisualizerInstruction>,
    ) -> BlueprintResolvedLatestAtResults<'a>;

    /// Queries for the given components, taking into account:
    /// * visible history if enabled
    /// * blueprint overrides and defaults
    /// * annotation-context resolution if requested
    fn query_components_with_history<'a>(
        &'a self,
        ctx: &'a ViewContext<'a>,
        view_query: &ViewQuery<'_>,
        components: impl IntoIterator<Item = ComponentIdentifier>,
        visualizer_instruction: &'a re_viewer_context::VisualizerInstruction,
    ) -> BlueprintResolvedResults<'a>;

    /// Queries for all components of an archetype, taking into account:
    /// * visible history if enabled
    /// * blueprint overrides & defaults
    fn query_archetype_with_history<'a, A: Archetype>(
        &'a self,
        ctx: &'a ViewContext<'a>,
        view_query: &ViewQuery<'_>,
        visualizer_instruction: &'a re_viewer_context::VisualizerInstruction,
    ) -> BlueprintResolvedResults<'a> {
        self.query_components_with_history(
            ctx,
            view_query,
            A::all_component_identifiers(),
            visualizer_instruction,
        )
    }
}

impl DataResultQuery for DataResult {
    fn latest_at_with_blueprint_resolved_data<'a, A: re_types_core::Archetype>(
        &'a self,
        ctx: &'a ViewContext<'a>,
        latest_at_query: &'a LatestAtQuery,
        visualizer_instruction: Option<&'a re_viewer_context::VisualizerInstruction>,
    ) -> BlueprintResolvedLatestAtResults<'a> {
        latest_at_with_blueprint_resolved_data(
            ctx,
            latest_at_query,
            self,
            A::all_component_identifiers(),
            visualizer_instruction,
        )
    }

    fn latest_at_with_blueprint_resolved_data_for_component<'a>(
        &'a self,
        ctx: &'a ViewContext<'a>,
        latest_at_query: &'a LatestAtQuery,
        component: ComponentIdentifier,
        visualizer_instruction: Option<&'a re_viewer_context::VisualizerInstruction>,
    ) -> BlueprintResolvedLatestAtResults<'a> {
        latest_at_with_blueprint_resolved_data(
            ctx,
            latest_at_query,
            self,
            std::iter::once(component),
            visualizer_instruction,
        )
    }

    fn query_components_with_history<'a>(
        &'a self,
        ctx: &'a ViewContext<'a>,
        view_query: &ViewQuery<'_>,
        components: impl IntoIterator<Item = ComponentIdentifier>,
        visualizer_instruction: &'a re_viewer_context::VisualizerInstruction,
    ) -> BlueprintResolvedResults<'a> {
        match self.query_range() {
            QueryRange::TimeRange(time_range) => {
                let range_query = RangeQuery::new(
                    view_query.timeline,
                    re_log_types::AbsoluteTimeRange::from_relative_time_range(
                        time_range,
                        view_query.latest_at,
                    ),
                );
                let results = range_with_blueprint_resolved_data(
                    ctx,
                    &range_query,
                    self,
                    components,
                    visualizer_instruction,
                );
                (range_query, results).into()
            }
            QueryRange::LatestAt => {
                let latest_query = LatestAtQuery::new(view_query.timeline, view_query.latest_at);
                let results = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &latest_query,
                    self,
                    components,
                    Some(visualizer_instruction),
                );
                (latest_query, results).into()
            }
        }
    }
}

#[cfg(test)]
pub use tests::{run_with_test_view_context, test_data_result, test_instruction};

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use re_chunk_store::{LatestAtQuery, RangeQuery, RowId};
    use re_log_types::{
        AbsoluteTimeRange, EntityPath, TimePoint, TimelineName, build_frame_nr,
        external::arrow::datatypes::DataType, hash::Hash64,
    };
    use re_query::LatestAtResults;
    use re_sdk_types::archetypes::{self, Points3D};
    use re_sdk_types::blueprint::components::VisualizerInstructionId;
    use re_sdk_types::components::{self, ClassId, Color, KeypointId, Position3D};
    use re_test_context::TestContext;
    use re_types_core::{
        Component as _, ComponentDescriptor, ComponentIdentifier, ViewClassIdentifier,
    };
    use re_viewer_context::{
        DataQueryResult, DataResult, QueryRange, SingleRequiredComponentConstraint,
        SourceComponent, ViewContext, ViewId, ViewSystemIdentifier, VisualizerComponentMappings,
        VisualizerComponentSource, VisualizerInstruction,
    };

    use super::{
        ComponentCastRule, auto_determine_remaining_sources,
        latest_at_with_blueprint_resolved_data, range_with_blueprint_resolved_data,
    };
    use crate::blueprint_resolved_results::ComponentSourcesMap;
    use crate::{BlueprintResolvedResults, ComponentMappingError};

    pub fn test_instruction(mappings: VisualizerComponentMappings) -> VisualizerInstruction {
        VisualizerInstruction::new(
            VisualizerInstructionId::new_random(),
            ViewSystemIdentifier::from_static_str("Test"),
            &EntityPath::from("override"),
            mappings,
        )
    }

    #[test]
    fn auto_determination_keeps_required_components_recording_backed() {
        let component_desc = archetypes::Scalars::descriptor_scalars();
        let constraints =
            SingleRequiredComponentConstraint::new::<components::Scalar>(&component_desc).into();
        let overrides = LatestAtResults::empty(EntityPath::root(), LatestAtQuery::new_static());

        // Even if there's no store results, required components should still be backed by the recording.
        // (down the line this becomes an error)
        for has_store_result in [false, true] {
            let mut component_sources = ComponentSourcesMap::default();
            auto_determine_remaining_sources(
                None,
                &mut component_sources,
                std::iter::once(component_desc.component).collect(),
                |_| has_store_result,
                Some(&constraints),
                &overrides,
            );

            let checked_source = &component_sources[&component_desc.component];
            assert_eq!(
                checked_source.source(),
                &VisualizerComponentSource::simple_map(component_desc.component)
            );
            assert!(checked_source.error().is_none());
        }
    }

    /// Invalid selectors and incompatible selector outputs must remain distinguishable to callers.
    #[test]
    fn mapped_component_with_incompatible_schema_reports_query_errors() {
        use re_log_types::external::arrow::array::{
            Array as _, ArrayRef, Float64Array, StructArray,
        };

        let mut test_context = TestContext::new();
        let source = ComponentDescriptor::partial("custom:message");
        let target = archetypes::Scalars::descriptor_scalars().component;
        let number = Arc::new(Float64Array::from(vec![1.0])) as ArrayRef;
        for (entity, input) in [
            ("scalar", number.clone()),
            // `.data` exists but is a struct where the target expects a number.
            (
                "incompatible_field",
                Arc::new(
                    StructArray::try_from(vec![(
                        "data",
                        Arc::new(StructArray::try_from(vec![("nested", number.clone())]).unwrap())
                            as ArrayRef,
                    )])
                    .unwrap(),
                ) as ArrayRef,
            ),
            // No `.data` field, so the selector suppresses the output.
            (
                "missing_field",
                Arc::new(StructArray::try_from(vec![("other", number)]).unwrap()) as ArrayRef,
            ),
        ] {
            test_context.log_entity(entity, |builder| {
                builder.with_row(RowId::new(), TimePoint::STATIC, [(source.clone(), input)])
            });
        }
        let instruction = test_instruction(VisualizerComponentMappings::from([(
            target,
            SourceComponent {
                component: source.component,
                selector: ".data".into(),
            }
            .into(),
        )]));

        run_with_test_view_context(&test_context, |ctx| {
            for entity in ["scalar", "incompatible_field", "missing_field"] {
                let data_result = test_data_result(entity);
                let latest = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &LatestAtQuery::new_static(),
                    &data_result,
                    [target],
                    Some(&instruction),
                );
                let result = latest.get_unit_chunk_with_source(target, true).unwrap().1;
                if entity == "missing_field" {
                    // The selector suppresses the missing `.data` field. If the query returns a
                    // chunk, the mapped component must be all nulls.
                    if let Some(chunk) = result.unwrap() {
                        let array = chunk.components().get_array(target).unwrap();
                        assert_eq!(array.null_count(), array.len());
                    }
                    continue;
                }
                let error = result.unwrap_err();
                assert!(
                    matches!(
                        (entity, &error),
                        ("scalar", ComponentMappingError::SelectorExecutionFailed(_))
                            | (
                                "incompatible_field",
                                ComponentMappingError::CastFailed { .. }
                            )
                    ),
                    "{entity}: {error:?}"
                );
            }
        });
    }

    #[test]
    fn mapped_component_without_data_for_query_reports_specific_error() {
        let mut test_context = TestContext::new();
        let entity_path = EntityPath::from("entity");
        let source = archetypes::Scalars::descriptor_scalars().component;
        let target = "target".into();

        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_archetype_auto_row([build_frame_nr(10)], &archetypes::Scalars::single(1.0))
        });

        let data_result = test_data_result(entity_path);
        let instruction = test_instruction(VisualizerComponentMappings::from([(
            target,
            SourceComponent {
                component: source,
                selector: String::new(),
            }
            .into(),
        )]));

        run_with_test_view_context(&test_context, move |ctx| {
            let latest_query = LatestAtQuery::new(TimelineName::log_tick(), 0);
            let latest_results = latest_at_with_blueprint_resolved_data(
                ctx,
                &latest_query,
                &data_result,
                [target],
                Some(&instruction),
            );
            let (latest_source, latest_result) = latest_results
                .get_unit_chunk_with_source(target, true)
                .expect("Expected a component source from latest-at query");
            assert_eq!(
                latest_source,
                &VisualizerComponentSource::simple_map(source)
            );
            assert!(
                matches!(
                    latest_result,
                    Err(ComponentMappingError::NoComponentDataForQuery(component))
                        if *component == source
                ),
                "Expected NoComponentDataForQuery from latest-at query, got {latest_result:?}"
            );

            let range_query =
                RangeQuery::new(TimelineName::log_tick(), AbsoluteTimeRange::new(0, 0));
            let range_results = range_with_blueprint_resolved_data(
                ctx,
                &range_query,
                &data_result,
                [target],
                &instruction,
            );
            let range_result = range_results
                .component_sources
                .get(&target)
                .expect("Expected a component source from range query");
            assert_eq!(
                range_result.source(),
                &VisualizerComponentSource::simple_map(source)
            );
            assert!(
                matches!(
                    range_result.error(),
                    Some(ComponentMappingError::NoComponentDataForQuery(component))
                        if *component == source
                ),
                "Expected NoComponentDataForQuery from range query, got {range_result:?}"
            );
        });
    }

    #[derive(Default)]
    struct AnnotationTestVisualizer;

    impl re_viewer_context::IdentifiedViewSystem for AnnotationTestVisualizer {
        fn identifier() -> ViewSystemIdentifier {
            ViewSystemIdentifier::from_static_str("Test")
        }
    }

    impl re_viewer_context::VisualizerSystem for AnnotationTestVisualizer {
        fn visualizer_query_info(
            &self,
            _app_options: &re_viewer_context::AppOptions,
        ) -> re_viewer_context::VisualizerQueryInfo {
            re_viewer_context::VisualizerQueryInfo {
                relevant_archetype: None,
                constraints: re_viewer_context::VisualizabilityConstraints::None,
                queried: Default::default(),
                component_cast_rules: Default::default(),
                annotation_context: Some(
                    re_viewer_context::AnnotationContextQuery::new(
                        Points3D::descriptor_class_ids().component,
                        [
                            re_viewer_context::AnnotationContextTarget::color(
                                Points3D::descriptor_colors(),
                            ),
                            re_viewer_context::AnnotationContextTarget::label(
                                Points3D::descriptor_labels(),
                            ),
                        ],
                    )
                    .with_keypoint_ids(Points3D::descriptor_keypoint_ids().component),
                ),
            }
        }

        fn execute(
            &self,
            _ctx: &ViewContext<'_>,
            _query: &re_viewer_context::ViewQuery<'_>,
            _context_systems: &re_viewer_context::ViewContextCollection,
        ) -> Result<
            re_viewer_context::VisualizerExecutionOutput,
            re_viewer_context::ViewSystemExecutionError,
        > {
            Ok(Default::default())
        }
    }

    #[derive(Default)]
    struct CastTestVisualizer<const USE_FLOAT64: bool>;

    impl<const USE_FLOAT64: bool> re_viewer_context::IdentifiedViewSystem
        for CastTestVisualizer<USE_FLOAT64>
    {
        fn identifier() -> ViewSystemIdentifier {
            ViewSystemIdentifier::from_static_str("CastTest")
        }
    }

    impl<const USE_FLOAT64: bool> re_viewer_context::VisualizerSystem
        for CastTestVisualizer<USE_FLOAT64>
    {
        fn visualizer_query_info(
            &self,
            _app_options: &re_viewer_context::AppOptions,
        ) -> re_viewer_context::VisualizerQueryInfo {
            let colors = Points3D::descriptor_colors();
            let rule = ComponentCastRule::Fixed(if USE_FLOAT64 {
                &DataType::Float64
            } else {
                &DataType::Float32
            });
            re_viewer_context::VisualizerQueryInfo {
                component_cast_rules: std::iter::once((colors.component, rule)).collect(),
                ..re_viewer_context::VisualizerQueryInfo::single_required_component::<Color>(
                    &colors,
                    std::slice::from_ref(&colors),
                )
            }
        }

        fn execute(
            &self,
            _ctx: &ViewContext<'_>,
            _query: &re_viewer_context::ViewQuery<'_>,
            _context_systems: &re_viewer_context::ViewContextCollection,
        ) -> Result<
            re_viewer_context::VisualizerExecutionOutput,
            re_viewer_context::ViewSystemExecutionError,
        > {
            Ok(Default::default())
        }
    }

    #[derive(Default)]
    struct BlueprintQueryTestView<const USE_FLOAT64: bool = true>;

    impl<const USE_FLOAT64: bool> re_viewer_context::ViewClass for BlueprintQueryTestView<USE_FLOAT64> {
        fn identifier() -> ViewClassIdentifier {
            "BlueprintQueryTest".into()
        }

        fn display_name(&self) -> &'static str {
            "Blueprint query test"
        }

        fn icon(&self) -> &'static re_ui::Icon {
            &re_ui::icons::VIEW_UNKNOWN
        }

        fn help(&self, _os: egui::os::OperatingSystem) -> re_ui::Help {
            re_ui::Help::new("test")
        }

        fn on_register(
            &self,
            registry: &mut re_viewer_context::ViewSystemRegistrator<'_>,
        ) -> Result<(), re_viewer_context::ViewClassRegistryError> {
            registry.register_visualizer::<CastTestVisualizer<USE_FLOAT64>>()?;
            registry.register_visualizer::<AnnotationTestVisualizer>()
        }

        fn layout_priority(&self) -> re_viewer_context::ViewClassLayoutPriority {
            re_viewer_context::ViewClassLayoutPriority::Low
        }

        fn spawn_heuristics(
            &self,
            _ctx: &re_viewer_context::ViewerContext<'_>,
            _spawn_context: re_viewer_context::ViewSpawnContext,
        ) -> re_viewer_context::ViewSpawnHeuristics {
            re_viewer_context::ViewSpawnHeuristics::root()
        }

        fn ui(
            &self,
            _ctx: &re_viewer_context::ViewerContext<'_>,
            _missing: &re_chunk_store::MissingChunkReporter,
            _ui: &mut egui::Ui,
            _state: &mut dyn re_viewer_context::ViewState,
            _query: &re_viewer_context::ViewQuery<'_>,
            _output: re_viewer_context::SystemExecutionOutput,
        ) -> Result<re_viewer_context::ViewClassUiOutput, re_viewer_context::ViewSystemExecutionError>
        {
            Ok(Default::default())
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum StaticAnnotationIds {
        None,
        Class,
        Keypoint,
    }

    /// Logs a static point with optional IDs and color, but no `AnnotationContext`.
    /// Tests that need class definitions must log them separately.
    fn static_point_fixture(
        annotation_ids: StaticAnnotationIds,
        with_recorded_color: bool,
    ) -> StaticPointFixture {
        let mut test_context = TestContext::new();
        test_context.register_view_class::<BlueprintQueryTestView>();
        let entity_path = EntityPath::from("entity");
        test_context.log_entity(entity_path.clone(), |builder| {
            let builder = builder.with_component_batches(
                RowId::new(),
                TimePoint::STATIC,
                [(
                    Points3D::descriptor_positions(),
                    &[Position3D::new(1.0, 2.0, 3.0)] as _,
                )],
            );
            let builder = if with_recorded_color {
                builder.with_component_batches(
                    RowId::new(),
                    TimePoint::STATIC,
                    [(
                        Points3D::descriptor_colors(),
                        &[Color::from_rgb(1, 2, 3)] as _,
                    )],
                )
            } else {
                builder
            };

            if annotation_ids == StaticAnnotationIds::Class {
                builder.with_component_batches(
                    RowId::new(),
                    TimePoint::STATIC,
                    [(Points3D::descriptor_class_ids(), &[ClassId::from(42)] as _)],
                )
            } else if annotation_ids == StaticAnnotationIds::Keypoint {
                builder.with_component_batches(
                    RowId::new(),
                    TimePoint::STATIC,
                    [(
                        Points3D::descriptor_keypoint_ids(),
                        &[KeypointId::from(7)] as _,
                    )],
                )
            } else {
                builder
            }
        });

        let data_result = test_data_result(entity_path);

        StaticPointFixture {
            test_context,
            data_result,
        }
    }

    /// Owns the test data needed to run equivalent latest-at and range annotation queries.
    struct StaticPointFixture {
        test_context: TestContext,
        data_result: DataResult,
    }

    impl StaticPointFixture {
        /// Runs latest-at and range queries for `target` so tests can compare their component sources.
        fn annotation_outcomes(
            &self,
            target: ComponentIdentifier,
            mappings: VisualizerComponentMappings,
        ) -> AnnotationOutcomes {
            run_with_test_view_context(&self.test_context, |ctx| {
                let instruction = test_instruction(mappings);
                let latest = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &LatestAtQuery::new_static(),
                    &self.data_result,
                    [target],
                    Some(&instruction),
                );
                let range = range_with_blueprint_resolved_data(
                    ctx,
                    &RangeQuery::new(TimelineName::log_tick(), AbsoluteTimeRange::EVERYTHING),
                    &self.data_result,
                    [target],
                    &instruction,
                );

                AnnotationOutcomes {
                    latest_source: latest.component_sources[&target].source().clone(),
                    range_source: range.component_sources[&target].source().clone(),
                    latest_resolved: latest.annotation_resolved.contains_key(&target),
                    latest_colors: latest
                        .annotation_resolved
                        .get(&target)
                        .filter(|_| target == Points3D::descriptor_colors().component)
                        .map(|chunk| {
                            chunk
                                .iter_component::<Color>(target)
                                .flat_map(|batch| batch.to_vec())
                                .collect::<Vec<_>>()
                        }),
                    range_colors: range
                        .annotation_resolved
                        .get(&target)
                        .filter(|_| target == Points3D::descriptor_colors().component)
                        .map(|chunks| {
                            chunks
                                .iter()
                                .flat_map(|chunk| {
                                    chunk
                                        .iter_component::<Color>(target)
                                        .flat_map(|batch| batch.to_vec())
                                })
                                .collect::<Vec<_>>()
                        }),
                }
            })
        }
    }

    /// Results used to assert annotation resolution across latest-at and range queries.
    struct AnnotationOutcomes {
        latest_source: VisualizerComponentSource,
        range_source: VisualizerComponentSource,
        latest_resolved: bool,
        latest_colors: Option<Vec<Color>>,
        range_colors: Option<Vec<Color>>,
    }

    /// Without recorded colors, IDs generate the same colors with an absent or empty annotation context.
    #[test]
    fn missing_annotation_context_preserves_generated_colors() {
        for ids in [StaticAnnotationIds::Class, StaticAnnotationIds::Keypoint] {
            let mut data = static_point_fixture(ids, false);
            let target = Points3D::descriptor_colors().component;
            let expected = data.annotation_outcomes(target, Default::default());
            assert!(
                expected
                    .latest_colors
                    .as_ref()
                    .is_some_and(|colors| !colors.is_empty())
            );
            assert!(
                expected
                    .range_colors
                    .as_ref()
                    .is_some_and(|colors| !colors.is_empty())
            );

            data.test_context.log_entity("/", |builder| {
                builder.with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &archetypes::AnnotationContext::new(components::AnnotationContext::default()),
                )
            });
            let actual = data.annotation_outcomes(target, Default::default());
            assert_eq!(actual.latest_colors, expected.latest_colors);
            assert_eq!(actual.range_colors, expected.range_colors);
        }
    }

    /// A point with a class ID but no logged color inherits its parent's class color at the query time.
    /// A later change to that color must not affect an earlier query, even when the cursor is at the later frame.
    #[test]
    fn inherited_annotation_colors_follow_the_latest_at_query() {
        let mut data = static_point_fixture(StaticAnnotationIds::Class, false);
        let early = Color::from_rgb(255, 0, 0);
        let late = Color::from_rgb(0, 255, 0);
        for (frame, color) in [(1, early), (5, late)] {
            data.test_context.log_entity("/", |builder| {
                builder.with_archetype_auto_row(
                    [build_frame_nr(frame)],
                    &archetypes::AnnotationContext::new([(42, "class", color.0)]),
                )
            });
        }
        data.test_context.set_active_timeline("frame_nr");
        data.test_context.set_time(5);
        run_with_test_view_context(&data.test_context, |ctx| {
            let instruction = test_instruction(Default::default());
            let target = Points3D::descriptor_colors().component;
            for (query, expected) in [
                (LatestAtQuery::new("frame_nr".into(), 2), early),
                (ctx.current_query(), late),
            ] {
                let result = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &query,
                    &data.data_result,
                    [target],
                    Some(&instruction),
                );
                assert_eq!(result.get_mono::<Color>(target), Some(expected));
            }
        });
    }

    /// Static IDs must materialize annotation colors in both latest-at and range queries when no colors are recorded.
    #[test]
    fn static_queries_resolve_annotations_without_recorded_colors() {
        for ids in [StaticAnnotationIds::Class, StaticAnnotationIds::Keypoint] {
            let data = static_point_fixture(ids, false);
            let outcomes = data.annotation_outcomes(
                Points3D::descriptor_colors().component,
                VisualizerComponentMappings::default(),
            );

            for source in [outcomes.latest_source, outcomes.range_source] {
                assert_eq!(source, VisualizerComponentSource::AnnotationContext);
            }
            assert!(outcomes.latest_resolved);
            assert!(
                outcomes
                    .latest_colors
                    .as_ref()
                    .is_some_and(|colors| colors.len() == 1)
            );
            assert_eq!(outcomes.latest_colors, outcomes.range_colors);
        }
    }

    /// Recorded colors win automatically even with IDs, but an explicit annotation source must not mix them in.
    #[test]
    fn recorded_colors_win_unless_annotations_are_explicitly_selected() {
        let color = Points3D::descriptor_colors().component;
        for ids in [StaticAnnotationIds::Class, StaticAnnotationIds::Keypoint] {
            let data = static_point_fixture(ids, true);
            let automatic = data.annotation_outcomes(color, VisualizerComponentMappings::default());
            for source in [automatic.latest_source, automatic.range_source] {
                assert_eq!(source, VisualizerComponentSource::simple_map(color));
            }
            assert!(!automatic.latest_resolved);
            assert!(automatic.range_colors.is_none());

            let explicit = data.annotation_outcomes(
                color,
                VisualizerComponentMappings::from([(
                    color,
                    VisualizerComponentSource::AnnotationContext,
                )]),
            );
            let without_recorded = static_point_fixture(ids, false)
                .annotation_outcomes(color, VisualizerComponentMappings::default());
            for source in [explicit.latest_source, explicit.range_source] {
                assert_eq!(source, VisualizerComponentSource::AnnotationContext);
            }
            assert!(explicit.latest_resolved);
            assert_eq!(explicit.latest_colors, without_recorded.latest_colors);
            assert_eq!(explicit.range_colors, without_recorded.range_colors);
            assert_ne!(explicit.latest_colors, Some(vec![Color::from_rgb(1, 2, 3)]));
        }
    }

    /// A recorded color does not prevent an unrecorded label from independently selecting annotation context.
    #[test]
    fn selected_annotation_context_uses_defaults_for_missing_values() {
        let data = static_point_fixture(StaticAnnotationIds::Class, true);
        let automatic = data.annotation_outcomes(
            Points3D::descriptor_labels().component,
            VisualizerComponentMappings::default(),
        );
        for source in [automatic.latest_source, automatic.range_source] {
            assert_eq!(source, VisualizerComponentSource::AnnotationContext);
        }
        assert!(automatic.latest_resolved);
    }

    /// Explicit annotation selection without IDs must not fall back to recorded colors or fabricate annotation values.
    #[test]
    fn annotation_context_only_resolves_when_annotation_ids_are_present() {
        let color = Points3D::descriptor_colors().component;
        let data = static_point_fixture(StaticAnnotationIds::None, true);
        let automatic = data.annotation_outcomes(color, VisualizerComponentMappings::default());
        for source in [automatic.latest_source, automatic.range_source] {
            assert_eq!(source, VisualizerComponentSource::simple_map(color));
        }
        assert!(!automatic.latest_resolved);

        let explicit = data.annotation_outcomes(
            color,
            VisualizerComponentMappings::from([(
                color,
                VisualizerComponentSource::AnnotationContext,
            )]),
        );
        for source in [explicit.latest_source, explicit.range_source] {
            assert_eq!(source, VisualizerComponentSource::AnnotationContext);
        }
        assert!(!explicit.latest_resolved);

        assert_eq!(explicit.range_colors, Some(Vec::new()));
    }

    /// Creates a visible, interactive latest-at [`DataResult`] with no visualizer instructions.
    pub fn test_data_result(entity_path: impl Into<EntityPath>) -> DataResult {
        DataResult {
            entity_path: entity_path.into(),
            any_visualizers_available: true,
            visualizer_instructions: Vec::new(),
            tree_prefix_only: false,
            visible: true,
            interactive: true,
            override_base_path: EntityPath::from("override"),
            query_range: QueryRange::LatestAt,
        }
    }

    /// Runs `func` with the minimal [`ViewContext`] backed by `test_context` and returns its output.
    pub fn run_with_test_view_context<R>(
        test_context: &TestContext,
        func: impl FnOnce(&ViewContext<'_>) -> R,
    ) -> R {
        let mut result = None;
        test_context.run(&egui::Context::default(), |viewer_ctx| {
            let ctx = ViewContext {
                viewer_ctx,
                view_id: ViewId::invalid(),
                view_class_identifier: ViewClassIdentifier::from_static_str("Test"),
                space_origin: &EntityPath::root(),
                view_state: &(),
                query_result: &DataQueryResult::default(),
            };
            result = Some(func(&ctx));
        });
        result.expect("Test context did not run")
    }

    // Component mappings are parallel assignments, not sequential transformations.
    //
    // Given A ← B and B ← C, A must resolve to the original B rather than the remapped B
    // for both latest-at and range queries, regardless of mapping iteration order.
    #[test]
    fn chained_mappings_read_original_components_independent_of_mapping_order() {
        let mut test_context = TestContext::new();

        let entity_path = EntityPath::from("entity");
        let descriptors = ["a", "b", "c"]
            .map(|name| ComponentDescriptor::partial(name).with_component_type(Color::name()));
        let [a, b, c] = descriptors
            .each_ref()
            .map(|descriptor| descriptor.component);
        let original_b = Color::from_rgb(1, 2, 3);
        let original_c = Color::from_rgb(4, 5, 6);

        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_component_batches(
                RowId::new(),
                TimePoint::STATIC,
                [
                    (descriptors[1].clone(), &[original_b] as _),
                    (descriptors[2].clone(), &[original_c] as _),
                ],
            )
        });

        let data_result = test_data_result(entity_path);

        let range_query = RangeQuery::new(TimelineName::log_tick(), AbsoluteTimeRange::EVERYTHING);
        let mapping_pairs = [
            (a, VisualizerComponentSource::simple_map(b)),
            (b, VisualizerComponentSource::simple_map(c)),
        ];

        run_with_test_view_context(&test_context, move |ctx| {
            for mappings in [
                VisualizerComponentMappings::from(mapping_pairs.clone()),
                VisualizerComponentMappings::from([
                    mapping_pairs[1].clone(),
                    mapping_pairs[0].clone(),
                ]),
            ] {
                let instruction = test_instruction(mappings);
                let latest = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &LatestAtQuery::new_static(),
                    &data_result,
                    [a, b],
                    Some(&instruction),
                );
                assert_eq!(latest.get_mono::<Color>(a), Some(original_b));

                let range = range_with_blueprint_resolved_data(
                    ctx,
                    &range_query,
                    &data_result,
                    [a, b],
                    &instruction,
                );
                let range_color = range.store_results.components[&a][0]
                    .iter_component::<Color>(a)
                    .next()
                    .unwrap()
                    .as_slice()[0];
                assert_eq!(range_color, original_b);
            }
        });
    }

    fn identity_cast_fixture() -> (TestContext, DataResult, VisualizerInstruction) {
        use re_viewer_context::IdentifiedViewSystem as _;

        let mut test_context = TestContext::new_with_view_class::<BlueprintQueryTestView>();
        let entity_path = EntityPath::from("entity");
        let descriptor = Points3D::descriptor_colors();
        let component = descriptor.component;

        test_context.log_entity(entity_path.clone(), |builder| {
            builder.with_component_batches(
                RowId::new(),
                TimePoint::STATIC,
                [(descriptor, &[Color::from_rgb(1, 2, 3)] as _)],
            )
        });

        let data_result = test_data_result(entity_path);
        let cast_instruction = VisualizerInstruction {
            visualizer_type: CastTestVisualizer::<true>::identifier(),
            ..test_instruction(VisualizerComponentMappings::from([(
                component,
                VisualizerComponentSource::identity(component),
            )]))
        };

        (test_context, data_result, cast_instruction)
    }

    #[test]
    fn query_result_hashes_track_cast_rule_changes() {
        let (mut test_context, data_result, instruction) = identity_cast_fixture();
        let component = Points3D::descriptor_colors().component;
        let hashes = |test_context: &TestContext| {
            run_with_test_view_context(test_context, |ctx| {
                let latest = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &LatestAtQuery::new_static(),
                    &data_result,
                    [component],
                    Some(&instruction),
                );
                let range = range_with_blueprint_resolved_data(
                    ctx,
                    &RangeQuery::new(TimelineName::log_tick(), AbsoluteTimeRange::EVERYTHING),
                    &data_result,
                    [component],
                    &instruction,
                );
                (latest.query_result_hash(), range.query_result_hash())
            })
        };

        let (latest_f64, range_f64) = hashes(&test_context);
        // Keep the recording and instruction unchanged; register the same visualizer with a Float32 rule.
        test_context.view_class_registry = Default::default();
        test_context.register_view_class::<BlueprintQueryTestView<false>>();
        let (latest_f32, range_f32) = hashes(&test_context);
        assert_ne!(latest_f64, latest_f32, "latest-at hash");
        assert_ne!(range_f64, range_f32, "range hash");
    }

    #[test]
    fn identity_mapping_applies_cast_rule() {
        let (test_context, data_result, cast_instruction) = identity_cast_fixture();
        let component = Points3D::descriptor_colors().component;
        run_with_test_view_context(&test_context, move |ctx| {
            let latest = latest_at_with_blueprint_resolved_data(
                ctx,
                &LatestAtQuery::new_static(),
                &data_result,
                [component],
                Some(&cast_instruction),
            );
            assert_eq!(
                latest.get_raw_cell(component).unwrap().data_type(),
                &DataType::Float64
            );

            let range = range_with_blueprint_resolved_data(
                ctx,
                &RangeQuery::new(TimelineName::log_tick(), AbsoluteTimeRange::EVERYTHING),
                &data_result,
                [component],
                &cast_instruction,
            );
            assert_eq!(
                range.store_results.components[&component][0]
                    .components()
                    .get_array(component)
                    .unwrap()
                    .value_type(),
                DataType::Float64
            );
        });
    }

    /// Logs both rows in one source chunk, so different range slices share a recording dependency.
    /// Remapping `source` to `target` allocates fresh output chunks on each query.
    fn remapped_color_fixture(
        second_frame: i64,
    ) -> (TestContext, DataResult, VisualizerInstruction) {
        let mut test_context = TestContext::new();
        let descriptor = ComponentDescriptor::partial("source").with_component_type(Color::name());
        let instruction = test_instruction(VisualizerComponentMappings::from([(
            "target".into(),
            VisualizerComponentSource::simple_map(descriptor.component),
        )]));
        test_context.log_entity("entity", |mut builder| {
            for (frame, color) in [
                (1, Color::from_rgb(1, 2, 3)),
                (second_frame, Color::from_rgb(4, 5, 6)),
            ] {
                builder = builder.with_component_batches(
                    RowId::new(),
                    [build_frame_nr(frame)],
                    [(descriptor.clone(), &[color] as _)],
                );
            }
            builder
        });
        (test_context, test_data_result("entity"), instruction)
    }

    fn color_defaults(
        colors: impl IntoIterator<Item = (ComponentIdentifier, Color)>,
    ) -> LatestAtResults {
        let mut defaults =
            LatestAtResults::empty(EntityPath::from("defaults"), LatestAtQuery::new_static());
        for (component, color) in colors {
            let unit = re_chunk_store::Chunk::builder("defaults")
                .with_component_batches(
                    RowId::new(),
                    TimePoint::STATIC,
                    [(ComponentDescriptor::partial(component), &[color] as _)],
                )
                .build()
                .unwrap()
                .into_unit()
                .unwrap();
            defaults.components.insert(component, unit);
        }
        defaults
    }

    /// Latest-at cache identity follows the selected row and source, not cursor movement between rows.
    /// Defaults are dependencies only when selected; selecting one makes recording dependencies irrelevant.
    #[test]
    fn latest_query_result_hash_tracks_selected_data_not_cursor_or_unused_defaults() {
        let (test_context, data_result, instruction) = remapped_color_fixture(10);
        let target = "target".into();
        let defaults = color_defaults([(target, Color::from_rgb(7, 8, 9))]);
        run_with_test_view_context(&test_context, |ctx| {
            let resolve = |time| {
                let query = LatestAtQuery::new("frame_nr".into(), time);
                latest_at_with_blueprint_resolved_data(
                    ctx,
                    &query,
                    &data_result,
                    [target],
                    Some(&instruction),
                )
            };
            let mut first = resolve(2);
            let original = first.query_result_hash();
            assert_eq!(original, resolve(3).query_result_hash());
            assert_ne!(original, resolve(10).query_result_hash());
            first.view_defaults = &defaults;
            assert_eq!(original, first.query_result_hash());

            let mut selected_default = resolve(2);
            selected_default.view_defaults = &defaults;
            selected_default.component_sources.insert(
                target,
                crate::blueprint_resolved_results::CheckedComponentSource::new(
                    std::borrow::Cow::Owned(VisualizerComponentSource::Default),
                ),
            );
            let default_hash = selected_default.query_result_hash();
            assert_ne!(original, default_hash);
            selected_default
                .component_sources
                .get_mut(&target)
                .unwrap()
                .recording_result_hash = Hash64::from_u64(42);
            assert_eq!(default_hash, selected_default.query_result_hash());
        });
    }

    /// Range cache identity must survive remapping allocations but distinguish query bounds, options,
    /// and entities, even when the source chunks are identical.
    /// Mappings for components outside the query must not invalidate it.
    #[test]
    fn range_query_result_hash_tracks_selection_and_stable_remapping() {
        let (test_context, data_result, instruction) = remapped_color_fixture(2);
        let target = "target".into();
        run_with_test_view_context(&test_context, |ctx| {
            let query = RangeQuery::new("frame_nr".into(), AbsoluteTimeRange::EVERYTHING);
            let resolve = |query: &RangeQuery| {
                range_with_blueprint_resolved_data(ctx, query, &data_result, [target], &instruction)
            };
            let first = resolve(&query);
            let second = resolve(&query);
            assert_ne!(
                first.store_results.components[&target][0].id(),
                second.store_results.components[&target][0].id()
            );
            assert_eq!(first.query_result_hash(), second.query_result_hash());

            let sliced_query = RangeQuery::new("frame_nr".into(), AbsoluteTimeRange::new(1, 1));
            let sliced = resolve(&sliced_query);
            assert_eq!(
                first.component_sources[&target].recording_result_hash,
                sliced.component_sources[&target].recording_result_hash
            );
            assert_eq!(sliced.store_results.components[&target][0].num_rows(), 1);
            assert_ne!(first.query_result_hash(), sliced.query_result_hash());
            assert_ne!(
                first.query_result_hash(),
                resolve(&query.clone().keep_extra_timelines(true)).query_result_hash()
            );

            let mut unrelated_instruction = instruction.clone();
            unrelated_instruction
                .component_mappings
                .insert("unused".into(), VisualizerComponentSource::Default);
            let unrelated_mapping = range_with_blueprint_resolved_data(
                ctx,
                &query,
                &data_result,
                [target],
                &unrelated_instruction,
            );
            assert_eq!(
                first.query_result_hash(),
                unrelated_mapping.query_result_hash()
            );

            let mut other_entity = resolve(&query);
            let other_path = EntityPath::from("other");
            other_entity.query_context.target_entity_path = &other_path;
            assert_ne!(first.query_result_hash(), other_entity.query_result_hash());
        });
    }

    /// A fixed query must invalidate as data arrives, including the transition from no data.
    /// Equal values at new timestamps still change the result; writes to another entity do not.
    #[test]
    fn range_query_result_hash_tracks_arriving_data() {
        let mut test_context = TestContext::new();
        let descriptor = ComponentDescriptor::partial("color").with_component_type(Color::name());
        let component = descriptor.component;
        let data_result = test_data_result("entity");
        let instruction = test_instruction(VisualizerComponentMappings::default());
        let hash = |test_context: &TestContext| {
            run_with_test_view_context(test_context, |ctx| {
                range_with_blueprint_resolved_data(
                    ctx,
                    &RangeQuery::new("frame_nr".into(), AbsoluteTimeRange::EVERYTHING),
                    &data_result,
                    [component],
                    &instruction,
                )
                .query_result_hash()
            })
        };
        let mut previous = hash(&test_context);
        for tick in 1..=2 {
            test_context.log_entity("entity", |builder| {
                builder.with_component_batches(
                    RowId::new(),
                    [build_frame_nr(tick)],
                    [(descriptor.clone(), &[Color::from_rgb(1, 2, 3)] as _)],
                )
            });
            let current = hash(&test_context);
            assert_ne!(previous, current);
            previous = current;
        }
        test_context.log_entity("unrelated", |builder| {
            builder.with_component_batches(
                RowId::new(),
                [build_frame_nr(3)],
                [(descriptor, &[Color::from_rgb(1, 2, 3)] as _)],
            )
        });
        assert_eq!(previous, hash(&test_context));
    }

    /// Recording-backed ranges depend on relevant defaults because range zipping can use them in gaps.
    /// An explicit override masks both defaults and recording dependencies, but its own presence matters.
    #[test]
    fn range_query_result_hash_only_tracks_consumed_blueprint_inputs() {
        let mut test_context = TestContext::new();
        let descriptor = ComponentDescriptor::partial("color").with_component_type(Color::name());
        let component = descriptor.component;
        let unrelated = "unrelated".into();
        test_context.log_entity("entity", |builder| {
            builder.with_component_batches(
                RowId::new(),
                TimePoint::STATIC,
                [(descriptor.clone(), &[Color::from_rgb(1, 2, 3)] as _)],
            )
        });
        let data_result = test_data_result("entity");
        let instruction = test_instruction(VisualizerComponentMappings::default());
        let unrelated_defaults = color_defaults([(unrelated, Color::from_rgb(7, 8, 9))]);
        let mut relevant_defaults = color_defaults([(component, Color::from_rgb(4, 5, 6))]);
        let unit = relevant_defaults.components[&component].clone();
        relevant_defaults
            .components
            .extend(unrelated_defaults.components.clone());
        run_with_test_view_context(&test_context, |ctx| {
            let query = RangeQuery::new(TimelineName::log_tick(), AbsoluteTimeRange::EVERYTHING);
            let mut results = range_with_blueprint_resolved_data(
                ctx,
                &query,
                &data_result,
                [component],
                &instruction,
            );
            let original = results.query_result_hash();
            results.view_defaults = &unrelated_defaults;
            assert_eq!(original, results.query_result_hash());
            results.view_defaults = &relevant_defaults;
            assert_ne!(original, results.query_result_hash());

            results.component_sources.insert(
                component,
                crate::blueprint_resolved_results::CheckedComponentSource::new(
                    std::borrow::Cow::Owned(VisualizerComponentSource::Override),
                ),
            );
            results.overrides.components.insert(component, unit);
            let overridden = results.query_result_hash();
            results.view_defaults = &unrelated_defaults;
            results
                .component_sources
                .get_mut(&component)
                .unwrap()
                .recording_result_hash = Hash64::from_u64(42);
            assert_eq!(overridden, results.query_result_hash());
            results.overrides.components.clear();
            assert_ne!(overridden, results.query_result_hash());
        });
    }

    #[test]
    fn query_result_hash_changes_with_component_mappings() {
        let test_context = TestContext::new();

        let data_result = test_data_result("entity");

        let target_a = "target_a".into();
        let target_b = "target_b".into();
        let source_a = "source_a".into();
        let source_b = "source_b".into();

        let instruction_id = VisualizerInstructionId::new_random();

        let test_mappings = [
            ("empty", VisualizerComponentMappings::default()),
            (
                "override",
                VisualizerComponentMappings::from([(
                    target_a,
                    VisualizerComponentSource::Override,
                )]),
            ),
            (
                "default",
                VisualizerComponentMappings::from([(target_a, VisualizerComponentSource::Default)]),
            ),
            (
                "source",
                VisualizerComponentMappings::from([(
                    target_a,
                    VisualizerComponentSource::simple_map(source_a),
                )]),
            ),
            (
                "selector",
                VisualizerComponentMappings::from([(
                    target_a,
                    SourceComponent {
                        component: source_a,
                        selector: "$.field".to_owned(),
                    }
                    .into(),
                )]),
            ),
            (
                "other source",
                VisualizerComponentMappings::from([(
                    target_a,
                    SourceComponent {
                        component: source_b,
                        selector: "$.field".to_owned(),
                    }
                    .into(),
                )]),
            ),
            (
                "other target",
                VisualizerComponentMappings::from([(
                    target_b,
                    SourceComponent {
                        component: source_b,
                        selector: "$.field".to_owned(),
                    }
                    .into(),
                )]),
            ),
        ];

        run_with_test_view_context(&test_context, move |ctx| {
            let range_query =
                RangeQuery::new(TimelineName::log_tick(), AbsoluteTimeRange::EVERYTHING);

            let query_hashes = |component_mappings: VisualizerComponentMappings| {
                let instruction = VisualizerInstruction::new(
                    instruction_id,
                    ViewSystemIdentifier::from_static_str("Test"),
                    &EntityPath::from("override"),
                    component_mappings,
                );
                let latest_results = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &ctx.current_query(),
                    &data_result,
                    [target_a, target_b],
                    Some(&instruction),
                );
                let range_results = range_with_blueprint_resolved_data(
                    ctx,
                    &range_query,
                    &data_result,
                    [target_a, target_b],
                    &instruction,
                );

                (
                    BlueprintResolvedResults::from((ctx.current_query(), latest_results))
                        .query_result_hash(),
                    BlueprintResolvedResults::from((range_query.clone(), range_results))
                        .query_result_hash(),
                )
            };

            for pair in test_mappings
                .into_iter()
                .map(|(name, mappings)| (name, query_hashes(mappings)))
                .collect::<Vec<_>>()
                .windows(2)
            {
                let [(previous_name, previous), (current_name, current)] = pair else {
                    unreachable!();
                };
                assert_ne!(
                    previous.0, current.0,
                    "Latest-at hash did not change from {previous_name} to {current_name}"
                );
                assert_ne!(
                    previous.1, current.1,
                    "Range hash did not change from {previous_name} to {current_name}"
                );
            }
        });
    }
}
