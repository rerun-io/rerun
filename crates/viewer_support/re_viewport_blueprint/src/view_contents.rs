use std::sync::Arc;

use arrow::array::AsArray as _;
use nohash_hasher::{IntMap, IntSet};
use re_entity_db::external::re_chunk_store::LatestAtQuery;
use re_entity_db::{EntityDb, EntityTree};
use re_log::ResultExt as _;
use re_log_types::path::RuleEffect;
use re_log_types::{
    EntityPath, EntityPathFilter, EntityPathHash, EntityPathSubs, ResolvedEntityPathFilter,
    ResolvedEntityPathRule, Timeline,
};
use re_mutex::Mutex;
use re_sdk_types::blueprint::components::{QueryExpression, VisualizerInstructionId};
use re_sdk_types::blueprint::encodings::ComponentSourceKind;
use re_sdk_types::blueprint::{
    archetypes as blueprint_archetypes, components as blueprint_components,
};
use re_sdk_types::{FromArrow as _, ViewClassIdentifier};
use re_viewer_context::{
    DataQueryResult, DataResult, DataResultHandle, DataResultNode, DataResultTree,
    IndicatedEntities, PerVisualizerType, QueryRange, ViewId, ViewSystemIdentifier, ViewerContext,
    VisualizableEntities, VisualizableReason, VisualizerComponentMappings, VisualizerInstruction,
};
use slotmap::SlotMap;
use smallvec::SmallVec;

use crate::{ViewBlueprint, ViewProperty};

/// All the visualizable entities in a view mapped to visualizer+reason.
type VisualizableEntitiesPerVisualizerInView<'a> =
    IntMap<EntityPathHash, Vec<(ViewSystemIdentifier, &'a VisualizableReason)>>;

/// Data to be added to a view, built from a [`blueprint_archetypes::ViewContents`].
///
/// During execution, it will walk an [`EntityTree`] and return a [`DataResultTree`]
/// containing any entities that match a [`ResolvedEntityPathFilter`].
///
/// Note: [`ViewContents`] doesn't implement Clone because it depends on its parent's [`ViewId`]
/// used for identifying the path of its data in the blueprint store. It's ambiguous
/// whether the intent is for a clone to write to the same place.
///
/// If you want a new view otherwise identical to an existing one, use
/// [`ViewBlueprint::duplicate`].
#[derive(Clone, Debug)]
pub struct ViewContents {
    view_id: ViewId,

    view_class_identifier: ViewClassIdentifier,

    /// Deserialized entity path filter.
    ///
    /// Consider this read-only.
    entity_path_filter: ResolvedEntityPathFilter,

    /// Update entity path filter.
    ///
    /// Mutations go to this value and should be saved to the blueprint store when they occur.
    new_entity_path_filter: Arc<Mutex<ResolvedEntityPathFilter>>,
}

impl ViewContents {
    /// Creates a new [`ViewContents`].
    ///
    /// This [`ViewContents`] is ephemeral. It must be saved by calling
    /// `save_to_blueprint_store` on the enclosing `ViewBlueprint`.
    pub fn new(
        view_id: ViewId,
        view_class_identifier: ViewClassIdentifier,
        entity_path_filter: ResolvedEntityPathFilter,
    ) -> Self {
        let new_entity_path_filter = Arc::new(Mutex::new(entity_path_filter.clone()));

        Self {
            view_id,
            view_class_identifier,
            entity_path_filter,
            new_entity_path_filter,
        }
    }

    /// Computes the override path for a given entity in a given view.
    pub fn base_override_path_for_entity(id: ViewId, entity_path: &EntityPath) -> EntityPath {
        blueprint_archetypes::ViewContents::blueprint_base_visualizer_path_for_entity(
            id.uuid(),
            entity_path,
        )
    }

    /// Attempt to load a [`ViewContents`] from the blueprint store.
    pub fn from_db_or_default(
        view_id: ViewId,
        blueprint_db: &EntityDb,
        query: &LatestAtQuery,
        view_class_identifier: ViewClassIdentifier,
        subst_env: &EntityPathSubs,
    ) -> Self {
        let property = ViewProperty::from_archetype_with_db::<blueprint_archetypes::ViewContents>(
            blueprint_db,
            query,
            view_id,
        );
        let expressions = match property.component_array_or_empty::<QueryExpression>(
            blueprint_archetypes::ViewContents::descriptor_query().component,
        ) {
            Ok(expressions) => expressions,

            Err(err) => {
                re_log::warn_once!(
                    "Failed to load ViewContents for {:?} from blueprint store at {:?}: {}",
                    view_id,
                    property.blueprint_store_path,
                    err
                );
                Default::default()
            }
        };
        let query = expressions.iter().map(|qe| qe.0.as_str());
        let entity_path_filter =
            EntityPathFilter::from_query_expressions(query).resolve_forgiving(subst_env);

        let new_entity_path_filter = Arc::new(Mutex::new(entity_path_filter.clone()));

        Self {
            view_id,
            view_class_identifier,
            entity_path_filter,
            new_entity_path_filter,
        }
    }

    /// Persist the entire [`ViewContents`] to the blueprint store.
    ///
    /// This only needs to be called if the [`ViewContents`] was created with [`Self::new`].
    ///
    /// Otherwise, incremental calls to `set_` functions will write just the necessary component
    /// update directly to the store.
    pub fn save_to_blueprint_store(&self, ctx: &ViewerContext<'_>) {
        self.save_entity_path_filter_to_blueprint(ctx);
    }

    pub fn entity_path_filter(&self) -> &ResolvedEntityPathFilter {
        &self.entity_path_filter
    }

    /// Sets the entity path filter to the provided one.
    pub fn set_entity_path_filter(
        &self,
        ctx: &ViewerContext<'_>,
        entity_path_filter: ResolvedEntityPathFilter,
    ) {
        *self.new_entity_path_filter.lock() = entity_path_filter;
        self.save_entity_path_filter_to_blueprint(ctx);
    }

    /// Perform arbitrary mutation on the entity path filter.
    ///
    /// Using this method avoids triggering multiple writes to the blueprint store.
    pub fn mutate_entity_path_filter(
        &self,
        ctx: &ViewerContext<'_>,
        f: impl FnOnce(&mut ResolvedEntityPathFilter),
    ) {
        f(&mut self.new_entity_path_filter.lock());
        self.save_entity_path_filter_to_blueprint(ctx);
    }

    /// Remove a subtree and any existing rules that it would match.
    ///
    /// Because most-specific matches win, if we only add a subtree exclusion
    /// it can still be overridden by existing inclusions. This method ensures
    /// that not only do we add a subtree exclusion, but clear out any existing
    /// inclusions or (now redundant) exclusions that would match the subtree.
    pub fn remove_subtree_and_matching_rules(&self, ctx: &ViewerContext<'_>, path: EntityPath) {
        self.new_entity_path_filter
            .lock()
            .remove_subtree_and_matching_rules(path);

        self.save_entity_path_filter_to_blueprint(ctx);
    }

    /// Directly add an exclusion rule to the [`EntityPathFilter`].
    ///
    /// This is a direct modification of the filter and will not do any simplification
    /// related to overlapping or conflicting rules.
    ///
    /// If you are trying to remove an entire subtree, prefer using [`Self::remove_subtree_and_matching_rules`].
    pub fn raw_add_entity_exclusion(&self, ctx: &ViewerContext<'_>, rule: ResolvedEntityPathRule) {
        self.new_entity_path_filter
            .lock()
            .add_rule(RuleEffect::Exclude, rule);

        self.save_entity_path_filter_to_blueprint(ctx);
    }

    /// Directly add an inclusion rule to the [`EntityPathFilter`].
    ///
    /// This is a direct modification of the filter and will not do any simplification
    /// related to overlapping or conflicting rules.
    pub fn raw_add_entity_inclusion(&self, ctx: &ViewerContext<'_>, rule: ResolvedEntityPathRule) {
        self.new_entity_path_filter
            .lock()
            .add_rule(RuleEffect::Include, rule);

        self.save_entity_path_filter_to_blueprint(ctx);
    }

    /// Remove rules for a given entity.
    pub fn remove_filter_rule_for(&self, ctx: &ViewerContext<'_>, ent_path: &EntityPath) {
        self.new_entity_path_filter.lock().remove_rule_for(ent_path);

        self.save_entity_path_filter_to_blueprint(ctx);
    }

    /// Save the entity path filter.
    fn save_entity_path_filter_to_blueprint(&self, ctx: &ViewerContext<'_>) {
        ViewProperty::from_archetype_for_view::<blueprint_archetypes::ViewContents>(
            ctx,
            self.view_id,
        )
        .save_blueprint_component(
            ctx,
            &blueprint_archetypes::ViewContents::descriptor_query(),
            &self
                .new_entity_path_filter
                .lock()
                .iter_unresolved_expressions()
                .map(|s| blueprint_components::QueryExpression(s.into()))
                .collect::<Vec<_>>(),
        );
    }

    /// Build up the initial [`DataQueryResult`] for this [`ViewContents`]
    ///
    /// Note that this result will not have any resolved overrides. Those can
    /// be added by separately calling `DataQueryPropertyResolver::update_overrides` on
    /// the result.
    pub fn build_data_result_tree(
        &self,
        ctx: &re_viewer_context::ActiveStoreContext<'_>,
        active_timeline: Option<&Timeline>,
        view_class_registry: &re_viewer_context::ViewClassRegistry,
        blueprint_query: &LatestAtQuery,
        query_range: &QueryRange,
        visualizable_entities_per_visualizer: &PerVisualizerType<&VisualizableEntities>,
        indicated_entities_per_visualizer: &PerVisualizerType<&IndicatedEntities>,
    ) -> DataQueryResult {
        re_tracing::profile_function!();

        let mut data_results = SlotMap::<DataResultHandle, DataResultNode>::default();

        let class_entry =
            view_class_registry.get_class_entry_or_log_error(self.view_class_identifier);

        // TODO(andreas): Build this only once for every type of view.
        let visualizable_entities_per_visualizer_in_view: VisualizableEntitiesPerVisualizerInView<
            '_,
        > = {
            re_tracing::profile_scope!("visualizable_entities_per_visualizer_in_view");

            let mut visualizable_entities_per_visualizer_in_view = IntMap::default();
            #[expect(clippy::iter_over_hash_type)] // Filling another hash map.
            for (visualizer, visualizable_entities) in visualizable_entities_per_visualizer.iter() {
                // Skip over visualizers that aren't used in this view.
                if !class_entry.visualizer_system_ids.contains(visualizer) {
                    continue;
                }

                #[expect(clippy::iter_over_hash_type)] // Filling another hash map.
                for (entity_path, reason) in visualizable_entities.iter() {
                    visualizable_entities_per_visualizer_in_view
                        .entry(entity_path.hash())
                        .or_insert_with(Vec::new)
                        .push((*visualizer, reason));
                }
            }
            visualizable_entities_per_visualizer_in_view
        };

        let executor = QueryExpressionEvaluator {
            visualizable_entities_per_visualizer_in_view:
                &visualizable_entities_per_visualizer_in_view,
            blueprint: ctx.blueprint,
            blueprint_query,
            entity_path_filter: &self.entity_path_filter,
            view_id: self.view_id,
        };

        let mut num_matching_entities = 0;
        let mut num_visualized_entities = 0;
        let mut entities_with_instruction_only_mappings = IntSet::default();
        let root_handle = {
            re_tracing::profile_scope!("add_entity_tree_to_data_results_recursive");
            executor.add_entity_tree_to_data_results_recursive(
                ctx.recording.storage_engine().store().entity_tree(),
                &mut data_results,
                &mut num_matching_entities,
                &mut num_visualized_entities,
                &mut entities_with_instruction_only_mappings,
            )
        };

        let defaults_path = ViewBlueprint::defaults_path(self.view_id);
        let component_defaults = {
            let engine = ctx.blueprint.storage_engine();
            engine.cache().latest_at(
                re_chunk_store::ChunkTrackingMode::Report,
                blueprint_query,
                &defaults_path,
                engine
                    .schema()
                    .all_components_for_entity(&defaults_path)
                    .into_iter()
                    .flatten()
                    .copied(),
            )
        };

        let mut query_result = DataQueryResult {
            tree: DataResultTree::new(data_results, root_handle),
            num_matching_entities,
            num_visualized_entities,
            view_defaults: component_defaults,
        };

        // TODO(andreas): integrate with `add_entity_tree_to_data_results_recursive` above.
        let resolver = DataQueryPropertyResolver {
            view_query_range: query_range,
            view_class: class_entry.class.as_ref(),
            visualizable_entities_per_visualizer_in_view:
                &visualizable_entities_per_visualizer_in_view,
            indicated_entities_per_visualizer,
            entities_with_instruction_only_mappings: &entities_with_instruction_only_mappings,
        };

        resolver.update_overrides(
            ctx.blueprint,
            blueprint_query,
            active_timeline,
            &mut query_result,
        );

        query_result
    }
}

/// Helper struct for executing the query from [`ViewContents`]
///
/// This restructures the [`QueryExpression`] into several sets that are
/// used to efficiently determine if we should continue the walk or switch
/// to a pure recursive evaluation.
struct QueryExpressionEvaluator<'a> {
    visualizable_entities_per_visualizer_in_view: &'a VisualizableEntitiesPerVisualizerInView<'a>,
    blueprint: &'a EntityDb,
    blueprint_query: &'a LatestAtQuery,
    entity_path_filter: &'a ResolvedEntityPathFilter,
    view_id: ViewId,
}

impl QueryExpressionEvaluator<'_> {
    fn add_entity_tree_to_data_results_recursive(
        &self,
        tree: &EntityTree,
        data_results: &mut SlotMap<DataResultHandle, DataResultNode>,
        num_matching_entities: &mut usize,
        num_visualized_entities: &mut usize,
        entities_with_instruction_only_mappings: &mut IntSet<EntityPathHash>,
    ) -> Option<DataResultHandle> {
        let filter_evaluation = self.entity_path_filter.evaluate(&tree.path);

        // Early-out optimization
        if !filter_evaluation.subtree_included {
            return None;
        }

        let entity_path = &tree.path;

        let matches_filter = filter_evaluation.matches;
        *num_matching_entities += matches_filter as usize;

        // If there are no visualizers at all, we can skip over some things.
        // Also, it's nice to inform the UI about how many entities we could show.
        let any_visualizers_available = matches_filter
            && self
                .visualizable_entities_per_visualizer_in_view
                .get(&entity_path.hash())
                .is_some_and(|visualizer| !visualizer.is_empty());
        // Visualizers can't tell from the store alone whether an entity with a combined or column
        // mapping can be visualized, so such entities are visualized whenever their instructions are.
        let has_instruction_only_mappings = matches_filter
            && !any_visualizers_available
            && self.has_instruction_only_mapping(entity_path);
        if has_instruction_only_mappings {
            entities_with_instruction_only_mappings.insert(entity_path.hash());
        }
        *num_visualized_entities +=
            (any_visualizers_available || has_instruction_only_mappings) as usize;

        let children: SmallVec<[_; 4]> = tree
            .children
            .values()
            .filter_map(|subtree| {
                self.add_entity_tree_to_data_results_recursive(
                    subtree,
                    data_results,
                    num_matching_entities,
                    num_visualized_entities,
                    entities_with_instruction_only_mappings,
                )
            })
            .collect();

        // Ignore empty nodes.
        // Since we recurse downwards, this prunes any branches that don't have anything to contribute to the scene
        // and aren't directly included.
        let exact_included = filter_evaluation.matches_exactly;
        if exact_included
            || !children.is_empty()
            || any_visualizers_available
            || has_instruction_only_mappings
        {
            Some(data_results.insert(DataResultNode {
                data_result: DataResult {
                    entity_path: entity_path.clone(),
                    any_visualizers_available,
                    visualizer_instructions: Default::default(), // Determined later during `update_overrides_recursive`.
                    tree_prefix_only: !matches_filter,
                    visible: true, // Determined later during `update_overrides_recursive`.
                    interactive: true, // Determined later during `update_overrides_recursive`.
                    override_base_path: ViewContents::base_override_path_for_entity(
                        self.view_id,
                        entity_path,
                    ),
                    query_range: QueryRange::default(), // Determined later during `update_overrides_recursive`.
                },
                children,
            }))
        } else {
            None
        }
    }

    /// Whether `entity_path` has a visualizer instruction in this view that combines several
    /// sources into one component, or that reads a column of a table.
    fn has_instruction_only_mapping(&self, entity_path: &EntityPath) -> bool {
        let id_component =
            blueprint_archetypes::ActiveVisualizers::descriptor_instruction_ids().component;
        let component_map_component =
            blueprint_archetypes::VisualizerInstruction::descriptor_component_map().component;

        let base_path = ViewContents::base_override_path_for_entity(self.view_id, entity_path);
        let has_instructions = self
            .blueprint
            .storage_engine()
            .schema()
            .all_components_for_entity(&base_path)
            .is_some_and(|components| components.contains(&id_component));
        if !has_instructions {
            return false;
        }

        self.blueprint
            .latest_at(self.blueprint_query, &base_path, [id_component])
            .component_batch::<blueprint_components::VisualizerInstructionId>(id_component)
            .into_iter()
            .flatten()
            .any(|instruction_id| {
                let override_path =
                    VisualizerInstruction::override_path_for(&base_path, &instruction_id);
                self.blueprint
                    .latest_at(
                        self.blueprint_query,
                        &override_path,
                        [component_map_component],
                    )
                    .component_batch::<blueprint_components::VisualizerComponentMapping>(
                        component_map_component,
                    )
                    .into_iter()
                    .flatten()
                    .any(|mapping| {
                        mapping.0.sources.len() > 1
                            || mapping
                                .0
                                .sources
                                .iter()
                                .any(|source| source.kind == ComponentSourceKind::Column)
                    })
            })
    }
}

struct DataQueryPropertyResolver<'a> {
    view_query_range: &'a QueryRange,
    view_class: &'a dyn re_viewer_context::ViewClass,
    visualizable_entities_per_visualizer_in_view: &'a VisualizableEntitiesPerVisualizerInView<'a>,
    indicated_entities_per_visualizer: &'a PerVisualizerType<&'a IndicatedEntities>,
    entities_with_instruction_only_mappings: &'a IntSet<EntityPathHash>,
}

impl DataQueryPropertyResolver<'_> {
    /// Recursively walk the [`DataResultTree`] and update each node.
    ///
    /// This will accumulate the recursive properties at each step down the tree, and then merge
    /// with individual overrides on each step.
    #[expect(clippy::fn_params_excessive_bools)] // TODO(emilk): remove bool parameters
    fn update_overrides_recursive(
        &self,
        blueprint: &EntityDb,
        blueprint_query: &LatestAtQuery,
        active_timeline: Option<&Timeline>,
        query_result: &mut DataQueryResult,
        handle: DataResultHandle,
        default_query_range: &QueryRange,
        parent_visible: bool,
        parent_interactive: bool,
    ) {
        // This is called very frequently, don't put a profile scope here.

        let Some(node) = query_result.tree.data_results.get_mut(handle) else {
            return;
        };
        // Set defaults for time-range/visible/interactive.
        node.data_result.query_range = *default_query_range;
        node.data_result.visible = parent_visible;
        node.data_result.interactive = parent_interactive;

        let override_base_path = &node.data_result.override_base_path;

        // If the user has overridden the visualizers, update which visualizers are used.
        let id_component =
            blueprint_archetypes::ActiveVisualizers::descriptor_instruction_ids().component;
        let type_component =
            blueprint_archetypes::VisualizerInstruction::descriptor_visualizer_type().component;
        let component_map_component =
            blueprint_archetypes::VisualizerInstruction::descriptor_component_map().component;

        // Update visualizers from overrides.
        // Explicit visualizer instructions apply to entities with available visualizers,
        // and to entities with a combined mapping.
        // Heuristics only run for entities with available visualizers.
        let applies_instructions = !node.data_result.tree_prefix_only
            && (node.data_result.any_visualizers_available
                || self
                    .entities_with_instruction_only_mappings
                    .contains(&node.data_result.entity_path.hash()));
        let explicit_instruction_ids = if applies_instructions {
            blueprint
                .latest_at(
                    blueprint_query,
                    &node.data_result.override_base_path,
                    [id_component],
                )
                .component_batch::<blueprint_components::VisualizerInstructionId>(id_component)
        } else {
            None
        };
        if let Some(visualizer_instruction_ids) = explicit_instruction_ids {
            node.data_result.visualizer_instructions = visualizer_instruction_ids
                .into_iter()
                .map(|instruction_id| {
                    let visualizer_override_path = VisualizerInstruction::override_path_for(
                        &node.data_result.override_base_path,
                        &instruction_id,
                    );
                    let visualizer_type = blueprint
                        .latest_at(blueprint_query, &visualizer_override_path, [type_component])
                        .component_mono_quiet::<blueprint_components::VisualizerType>(
                            type_component,
                        )
                        .and_then(|vt| {
                            ViewSystemIdentifier::try_new(vt.as_str()).ok_or_log_error_once()
                        })
                        .unwrap_or_else(|| "No type specified".into());

                    VisualizerInstruction::new(
                        instruction_id,
                        visualizer_type,
                        &node.data_result.override_base_path,
                        // We're checking on stored component mappings later on since we also want to do so for otherwise
                        // heuristically generated visualizers.
                        // Practically, there should be no mappings stored if we're using heuristic visualizers,
                        // but we want to be consistent with overrides & mappings from the store both applying always.
                        VisualizerComponentMappings::default(),
                    )
                })
                .collect();
        } else if node.data_result.any_visualizers_available {
            // We don't have explicit visualizer instruction ids stored on the override base path.
            // Recover existing ids from override children - this is important because at some
            // point we changed the algorithm to generate IDs for recommendations!
            // We fall back to new deterministic ids for any that don't have one.
            //
            // We use UUIDs created via
            // `VisualizerInstructionId::new_deterministic(hash, index)` which stores
            // the index in the low 64 bits of the UUID. We extract that index to
            // build a map from index → existing instruction id.
            let mut known_ids: IntMap<u64, VisualizerInstructionId> = Default::default();
            let bp_engine = blueprint.storage_engine();
            if let Some(subtree) = bp_engine
                .store()
                .entity_tree()
                .subtree(&node.data_result.override_base_path)
            {
                for child_tree in subtree.children.values() {
                    let Some(last) = child_tree.path.last() else {
                        continue;
                    };

                    let Ok(uuid) = last
                        .unescaped_str()
                        .parse::<re_sdk_types::external::uuid::Uuid>()
                    else {
                        continue;
                    };

                    let (_high, low) = uuid.as_u64_pair();
                    let id =
                        VisualizerInstructionId::from(re_sdk_types::encodings::Uuid::from(uuid));
                    known_ids.insert(low, id);
                }
            }

            // Ask the `ViewClass` to choose visualizers heuristically.
            let visualizers_with_reason: &[(ViewSystemIdentifier, &VisualizableReason)] = self
                .visualizable_entities_per_visualizer_in_view
                .get(&node.data_result.entity_path.hash())
                .map_or(&[], |visualizers_with_reason| {
                    visualizers_with_reason.as_slice()
                });

            let recommended_visualizers = self.view_class.recommended_visualizers_for_entity(
                &node.data_result.entity_path,
                visualizers_with_reason,
                self.indicated_entities_per_visualizer,
            );
            node.data_result.visualizer_instructions = recommended_visualizers
                .into_auto_spawned()
                .into_iter()
                .flat_map(|(visualizer_type, mappings_per_visualizer_type)| {
                    mappings_per_visualizer_type
                        .into_iter()
                        .map(move |component_mappings| (visualizer_type, component_mappings))
                })
                .enumerate()
                .map(|(index, (visualizer_type, component_mappings))| {
                    let id = known_ids.remove(&(index as u64)).unwrap_or_else(|| {
                        VisualizerInstructionId::new_deterministic(
                            &node.data_result.entity_path,
                            index,
                        )
                    });
                    component_mappings.into_visualizer_instruction(
                        id,
                        visualizer_type,
                        &node.data_result.override_base_path,
                    )
                })
                .collect();
        }

        // Map visualizer instruction IDs to data result handles for later use.
        query_result
            .tree
            .data_results_by_visualizer_instruction
            .extend(
                node.data_result
                    .visualizer_instructions
                    .iter()
                    .map(|vi| (vi.id, handle)),
            );

        let blueprint_engine = blueprint.storage_engine();

        // Gather "special" overrides directly on the base path (per entity).
        for &component in blueprint_engine
            .schema()
            .all_components_for_entity(override_base_path)
            .into_iter()
            .flatten()
        {
            if let Some(component_data) = blueprint_engine
                    .cache()
                    .latest_at(re_chunk_store::ChunkTrackingMode::Report, blueprint_query, override_base_path, [component])
                    .component_batch_raw(component)
                &&
                    // We regard empty overrides as non-existent. This is important because there is no other way of doing component-clears.
                     !component_data.is_empty()
            {
                // Handle special overrides:
                //
                // Visible time range override.
                if component
                    == blueprint_archetypes::VisibleTimeRanges::descriptor_ranges().component
                {
                    if let Some(active_timeline) = active_timeline
                        && let Ok(visible_time_ranges) =
                            blueprint_components::VisibleTimeRange::from_arrow(&component_data)
                        && let Some(time_range) = visible_time_ranges.iter().find(|range| {
                            range.timeline.as_str() == active_timeline.name().as_str()
                        })
                    {
                        node.data_result.query_range = QueryRange::TimeRange(time_range.0.range);
                    }
                }
                // Visible override.
                else if component
                    == blueprint_archetypes::EntityBehavior::descriptor_visible().component
                {
                    if let Some(visible_array) = component_data.as_boolean_opt() {
                        // We already checked for non-empty above, so this should be safe.
                        node.data_result.visible = visible_array.value(0);
                    }
                }
                // Interactive override.
                else if component
                    == blueprint_archetypes::EntityBehavior::descriptor_interactive().component
                    && let Some(interactive_array) = component_data.as_boolean_opt()
                {
                    // We already checked for non-empty above, so this should be safe.
                    node.data_result.interactive = interactive_array.value(0);
                }
            }
        }

        for instruction in &mut node.data_result.visualizer_instructions {
            // Gather "real" overrides on visualizer instruction specific path.
            // TODO(andreas): Why not keep the component data while we're here? Could speed up things a lot down the line.
            for &component in blueprint_engine
                .schema()
                .all_components_for_entity(&instruction.override_path)
                .into_iter()
                .flatten()
            {
                if let Some(component_data) = blueprint_engine
                        .cache()
                        .latest_at(re_chunk_store::ChunkTrackingMode::Report, blueprint_query, &instruction.override_path, [component])
                        .component_batch_raw(component) &&
                    // We regard empty overrides as non-existent. This is important because there is no other way of doing component-clears.
                     !component_data.is_empty()
                {
                    instruction.component_overrides.insert(component);
                }
            }

            // Gather component mappings. If we previously generated some via heuristic, we extend/overwrite those in favor of the ones stored in the store.
            if let Some(mappings_from_store) = blueprint
                .latest_at(
                    blueprint_query,
                    &instruction.override_path,
                    [component_map_component], // TODO(andreas): Should we batch more queries in general together here?
                )
                .component_batch::<blueprint_components::VisualizerComponentMapping>(
                    component_map_component,
                )
            {
                for blueprint_components::VisualizerComponentMapping(mapping) in mappings_from_store
                {
                    let target = mapping
                        .target_component()
                        .warn_on_err_once("Ignoring component mapping");
                    let source =
                        re_viewer_context::VisualizerComponentSource::from_blueprint_mapping(
                            &mapping,
                        )
                        .warn_on_err_once("Ignoring component mapping");

                    // The stored mapping replaces any heuristic mapping for the same target.
                    // A stored mapping that can't be read leaves the target without a mapping.
                    match (target, source) {
                        (Some(target), Some(source)) => {
                            instruction.component_mappings.insert(target, source);
                        }
                        (Some(target), None) => {
                            instruction.component_mappings.remove(&target);
                        }
                        (None, _) => {}
                    }
                }
            }
        }

        let children = node.children.clone(); // Borrow-checker workaround.
        let visible = node.data_result.visible;
        let interactive = node.data_result.interactive;

        for child in children {
            self.update_overrides_recursive(
                blueprint,
                blueprint_query,
                active_timeline,
                query_result,
                child,
                default_query_range,
                visible,
                interactive,
            );
        }
    }

    /// Recursively walk the [`DataResultTree`] and update each node.
    pub fn update_overrides(
        &self,
        blueprint: &EntityDb,
        blueprint_query: &LatestAtQuery,
        active_timeline: Option<&Timeline>,
        query_result: &mut DataQueryResult,
    ) {
        re_tracing::profile_function!();

        if let Some(root) = query_result.tree.root_handle() {
            let default_query_range = self.view_query_range;
            let parent_visible = true;
            let parent_interactive = true;

            self.update_overrides_recursive(
                blueprint,
                blueprint_query,
                active_timeline,
                query_result,
                root,
                default_query_range,
                parent_visible,
                parent_interactive,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use re_chunk::{Chunk, RowId};
    use re_log_types::example_components::{MyPoint, MyPoints};
    use re_log_types::{StoreId, TimePoint};
    use re_sdk_types::blueprint::encodings::{ComponentMappingSource, VisualizerComponentMapping};
    use re_viewer_context::{
        ActiveStoreContext, FallbackProviderRegistry, IdentifiedViewSystem as _, StoreCache,
        ViewClass as _, ViewClassRegistry, blueprint_timeline,
    };

    use super::*;
    use crate::test_view_class::{TestViewClass, TestVisualizer};

    fn frame_timeline() -> Timeline {
        Timeline::new_sequence("frame")
    }

    fn test_view_class_registry() -> ViewClassRegistry {
        let mut view_class_registry = ViewClassRegistry::default();
        let mut fallback_registry = FallbackProviderRegistry::default();
        view_class_registry
            .add_class::<TestViewClass>(
                &Default::default(),
                &re_viewer_context::AppOptions::test(),
                &mut fallback_registry,
            )
            .expect("registering test view class should succeed");
        view_class_registry
    }

    /// A recording with a point on `parent`, `parent/skipped/child1` and `parent/skipped/child2`.
    fn test_recording() -> EntityDb {
        let mut recording = EntityDb::new(StoreId::random(
            re_log_types::StoreKind::Recording,
            "test_app",
        ));
        let timepoint = TimePoint::from_iter([(frame_timeline(), 10)]);

        for entity_path in ["parent", "parent/skipped/child1", "parent/skipped/child2"] {
            let row_id = RowId::new();
            let point = MyPoint::new(1.0, 2.0);
            let chunk = Chunk::builder(entity_path)
                .with_component_batch(
                    row_id,
                    timepoint.clone(),
                    (MyPoints::descriptor_points(), &[point] as _),
                )
                .build()
                .unwrap();

            recording.add_chunk(&Arc::new(chunk)).unwrap();
        }
        recording
    }

    /// The `TestVisualizer` visualizes `parent` and `parent/skipped/child1`, but not
    /// `parent/skipped/child2`.
    fn test_visualizable_entities() -> PerVisualizerType<VisualizableEntities> {
        let mut visualizable_entities_for_visualizer_systems =
            PerVisualizerType::<VisualizableEntities>::default();

        visualizable_entities_for_visualizer_systems
            .0
            .entry(TestVisualizer::identifier())
            .or_insert_with(|| {
                VisualizableEntities(
                    [
                        (EntityPath::from("parent"), VisualizableReason::Always),
                        (
                            EntityPath::from("parent/skipped/child1"),
                            VisualizableReason::Always,
                        ),
                    ]
                    .into_iter()
                    .collect(),
                )
            });
        visualizable_entities_for_visualizer_systems
    }

    #[test]
    fn test_query_results() {
        let space_env = EntityPathSubs::empty();

        let recording = test_recording();
        let blueprint = EntityDb::new(StoreId::random(
            re_log_types::StoreKind::Blueprint,
            "test_app",
        ));
        let view_class_identifier = TestViewClass::identifier();
        let timeline_frame = frame_timeline();
        let view_class_registry = test_view_class_registry();
        let visualizable_entities_for_visualizer_systems = test_visualizable_entities();

        let time_ctrl = re_viewer_context::TimeControl::for_recording(&recording, None);
        let ctx = ActiveStoreContext {
            blueprint: &blueprint,
            default_blueprint: None,
            recording: &recording,
            caches: &StoreCache::new(&view_class_registry, &recording),
            time_ctrl: &time_ctrl,
        };

        struct Scenario {
            filter: &'static str,
            outputs: Vec<&'static str>,
        }

        let scenarios: Vec<Scenario> = vec![
            Scenario {
                filter: "+ /**",
                outputs: vec![
                    "/**",
                    "/parent",
                    "/parent/skipped",
                    "/parent/skipped/child1", // Only child 1 has visualizers
                ],
            },
            Scenario {
                filter: "+ parent/skipped/**",
                outputs: vec![
                    "/**",
                    "/parent/**", // Only included because is a prefix
                    "/parent/skipped",
                    "/parent/skipped/child1", // Only child 1 has visualizers
                ],
            },
            Scenario {
                filter: r"+ parent
                          + parent/skipped/child2",
                outputs: vec![
                    "/**", // Trivial intermediate group -- could be collapsed
                    "/parent",
                    "/parent/skipped/**", // Trivial intermediate group -- could be collapsed
                    "/parent/skipped/child2",
                ],
            },
            Scenario {
                filter: r"+ parent/skipped
                          + parent/skipped/child2
                          + parent/**",
                outputs: vec![
                    "/**",
                    "/parent",
                    "/parent/skipped",        // Included because an exact match
                    "/parent/skipped/child1", // Included because an exact match
                    "/parent/skipped/child2",
                ],
            },
            Scenario {
                filter: r"+ parent/skipped
                          + parent/skipped/child2
                          + parent/**
                          - parent",
                outputs: vec![
                    "/**",
                    "/parent/**",             // Parent leaf has been excluded
                    "/parent/skipped",        // Included because an exact match
                    "/parent/skipped/child1", // Included because an exact match
                    "/parent/skipped/child2",
                ],
            },
            Scenario {
                filter: r"+ parent/**
                          - parent/skipped/**",
                outputs: vec!["/**", "/parent"], // None of the children are hit since excluded
            },
            Scenario {
                filter: r"+ parent/**
                          + parent/skipped/child2
                          - parent/skipped/child1",
                outputs: vec![
                    "/**",
                    "/parent",
                    "/parent/skipped",
                    "/parent/skipped/child2", // No child1 since skipped.
                ],
            },
            Scenario {
                filter: r"+ not/found",
                // TODO(jleibs): Making this work requires merging the EntityTree walk with a minimal-coverage ExactMatchTree walk
                // not crucial for now until we expose a free-form UI for entering paths.
                // vec!["/**", "not/**", "not/found"]),
                outputs: vec![],
            },
        ];

        for (i, Scenario { filter, outputs }) in scenarios.into_iter().enumerate() {
            let view_id = ViewId::random();
            let contents = ViewContents::new(
                view_id,
                view_class_identifier,
                EntityPathFilter::parse_forgiving(filter).resolve_forgiving(&space_env),
            );

            let query_range = QueryRange::LatestAt;

            let query_result = contents.build_data_result_tree(
                &ctx,
                Some(&timeline_frame),
                &view_class_registry,
                &LatestAtQuery::latest(blueprint_timeline()),
                &query_range,
                &visualizable_entities_for_visualizer_systems.as_ref(),
                &PerVisualizerType::default(),
            );

            let mut visited = vec![];
            query_result.tree.visit(&mut |node| {
                let result = &node.data_result;
                if result.entity_path == EntityPath::root() {
                    visited.push("/**".to_owned());
                } else if result.tree_prefix_only {
                    visited.push(format!("{}/**", result.entity_path));
                    assert!(result.visualizer_instructions.is_empty());
                } else {
                    visited.push(result.entity_path.to_string());
                }
                true
            });

            assert_eq!(visited, outputs, "Scenario {i}, filter: {filter}");
        }
    }

    /// Writes a visualizer instruction with `mapping` for `parent/skipped/child2`, which no
    /// visualizer can show, optionally clears the instruction list afterwards, and builds a view
    /// of the whole tree.
    ///
    /// Returns the number of visualized entities and the data result of `parent/skipped/child2`.
    fn without_available_visualizers(
        mapping: &VisualizerComponentMapping,
        clear_instructions: bool,
    ) -> (usize, Option<DataResult>) {
        let recording = test_recording();
        let mut blueprint = EntityDb::new(StoreId::random(
            re_log_types::StoreKind::Blueprint,
            "test_app",
        ));
        let view_class_registry = test_view_class_registry();
        let visualizable_entities = test_visualizable_entities();
        let view_id = ViewId::random();

        let entity = EntityPath::from("parent/skipped/child2");
        let base_path = ViewContents::base_override_path_for_entity(view_id, &entity);
        let instruction_id = VisualizerInstructionId::new_deterministic(&entity, 0);
        let mut write = |path: EntityPath, archetype: &dyn re_sdk_types::AsComponents| {
            let timepoint = re_viewer_context::blueprint_timepoint_for_writes(&blueprint);
            let chunk = Chunk::builder(path)
                .with_archetype_auto_row(timepoint, archetype)
                .build()
                .unwrap();
            blueprint.add_chunk(&Arc::new(chunk)).unwrap();
        };
        write(
            VisualizerInstruction::override_path_for(&base_path, &instruction_id),
            &blueprint_archetypes::VisualizerInstruction::new(
                TestVisualizer::identifier().as_str(),
            )
            .with_component_map([mapping.clone()]),
        );
        write(
            base_path.clone(),
            &blueprint_archetypes::ActiveVisualizers::new([instruction_id]),
        );
        if clear_instructions {
            write(
                base_path,
                &blueprint_archetypes::ActiveVisualizers::new(Vec::<VisualizerInstructionId>::new()),
            );
        }

        let time_ctrl = re_viewer_context::TimeControl::for_recording(&recording, None);
        let ctx = ActiveStoreContext {
            blueprint: &blueprint,
            default_blueprint: None,
            recording: &recording,
            caches: &StoreCache::new(&view_class_registry, &recording),
            time_ctrl: &time_ctrl,
        };
        let contents = ViewContents::new(
            view_id,
            TestViewClass::identifier(),
            EntityPathFilter::parse_forgiving("+ /**").resolve_forgiving(&EntityPathSubs::empty()),
        );
        let query_result = contents.build_data_result_tree(
            &ctx,
            Some(&frame_timeline()),
            &view_class_registry,
            &LatestAtQuery::latest(blueprint_timeline()),
            &QueryRange::LatestAt,
            &visualizable_entities.as_ref(),
            &PerVisualizerType::default(),
        );
        (
            query_result.num_visualized_entities,
            query_result
                .tree
                .lookup_result_by_path(entity.hash())
                .cloned(),
        )
    }

    /// An entity that no visualizer can show gets the visualizer instructions written for it in
    /// the blueprint, with their component mappings, only if one of them combines several sources
    /// or reads a table column. It then counts as visualized.
    /// A mapping with one component source, or an instruction list that was cleared, gives it no
    /// instructions.
    #[test]
    fn only_combined_or_column_mappings_apply_without_available_visualizers() {
        // `parent` and `parent/skipped/child1` have available visualizers.
        let num_others = 2;
        let combined = VisualizerComponentMapping::new_sources(
            "target",
            [
                ComponentMappingSource::source_component("x"),
                ComponentMappingSource::source_component("y"),
            ],
        );

        let (num_visualized, data_result) = without_available_visualizers(&combined, false);
        assert_eq!(num_visualized, num_others + 1);
        let data_result = data_result.expect("the entity is in the view");
        let [instruction] = data_result.visualizer_instructions.as_slice() else {
            panic!("Expected one instruction, got {data_result:?}");
        };
        assert_eq!(instruction.visualizer_type, TestVisualizer::identifier());
        assert_eq!(
            instruction.component_mappings,
            std::iter::once((
                "target".into(),
                re_viewer_context::VisualizerComponentSource::from_blueprint_mapping(&combined)
                    .unwrap()
            ))
            .collect()
        );

        let column = VisualizerComponentMapping::new_sources(
            "target",
            [ComponentMappingSource::column("source")],
        );
        let (num_visualized, data_result) = without_available_visualizers(&column, false);
        assert_eq!(num_visualized, num_others + 1);
        let data_result = data_result.expect("the entity is in the view");
        assert_eq!(
            data_result.visualizer_instructions.len(),
            1,
            "{data_result:?}"
        );

        let single_source = VisualizerComponentMapping::new_source_component("target", "source");
        for (mapping, clear_instructions) in [(single_source, false), (combined, true)] {
            let (num_visualized, data_result) =
                without_available_visualizers(&mapping, clear_instructions);
            assert_eq!(
                num_visualized, num_others,
                "{mapping:?}, cleared: {clear_instructions}"
            );
            assert!(
                data_result.is_none_or(|r| r.visualizer_instructions.is_empty()),
                "{mapping:?}, cleared: {clear_instructions}"
            );
        }
    }
}
