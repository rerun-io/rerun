//! Combining several mapping sources into one fixed size list target.

use std::borrow::Cow;
use std::sync::Arc;

use arrow::array::{Array as _, ArrayRef, AsArray as _, ListArray, new_empty_array};
use arrow::buffer::{NullBuffer, OffsetBuffer};
use arrow::datatypes::{DataType, FieldRef};
use arrow::error::ArrowError;
use itertools::Itertools as _;
use re_chunk_store::{Chunk, RowId, UnitChunkShared};
use re_log_types::hash::Hash64;
use re_types_core::ComponentIdentifier;
use re_types_core::reflection::Reflection;
use vec1::Vec1;

use crate::ComponentMappingError;
use crate::blueprint_resolved_results::{ActiveRemapping, RemappingSource};
use crate::query::{ComponentCastRule, apply_selector, cast_list_values, recording_chunks_hash};

/// The fixed size list datatype of a target that sources are combined into.
struct CombinedTarget {
    item_field: FieldRef,
    size: i32,
}

impl CombinedTarget {
    /// Looks up the datatype of `target`.
    ///
    /// Fails if `target` isn't a fixed size list, or if its size differs from `num_sources`.
    fn new(
        target: ComponentIdentifier,
        num_sources: usize,
        reflection: &Reflection,
    ) -> Result<Self, ComponentMappingError> {
        match reflection.lookup_datatype(target) {
            Some(DataType::FixedSizeList(item_field, size)) => {
                let expected = usize::try_from(*size).unwrap_or_default();
                if expected == num_sources {
                    Ok(Self {
                        item_field: item_field.clone(),
                        size: *size,
                    })
                } else {
                    Err(ComponentMappingError::CombinedSourceCountMismatch {
                        target,
                        expected,
                        actual: num_sources,
                    })
                }
            }
            datatype => Err(ComponentMappingError::CombinedTargetNotFixedSizeList {
                target,
                datatype: datatype.cloned(),
            }),
        }
    }

    fn datatype(&self) -> DataType {
        DataType::FixedSizeList(self.item_field.clone(), self.size)
    }
}

/// Combines instance `i` of every source list array into instance `i` of a list of fixed size
/// lists.
///
/// The sources have the same number of rows.
/// A row is null if it is null in any source.
/// In every other row, all sources have the same number of instances, otherwise combining fails.
/// Each source is cast to the element datatype of `combined_target` first.
/// An instance is null if any of its source instances is null after the cast.
/// Every element of a null instance is NaN for floating point element types, and zero for integer
/// element types.
fn combine_list_arrays(
    target: ComponentIdentifier,
    combined_target: &CombinedTarget,
    sources: &Vec1<(&ActiveRemapping, ListArray)>,
) -> Result<ListArray, ComponentMappingError> {
    use arrow::array::{BooleanBufferBuilder, FixedSizeListArray};
    use arrow::datatypes::ArrowNativeType as _;

    re_tracing::profile_function!();

    let (first_remapping, first) = sources.first();
    let num_rows = first.len();
    if let Some((other, _)) = sources.iter().find(|(_, array)| array.len() != num_rows) {
        return Err(rows_differ(first_remapping, other));
    }

    let row_nulls = sources.iter().fold(None, |nulls, (_, array)| {
        NullBuffer::union(nulls.as_ref(), array.nulls())
    });
    let row_lengths = (0..num_rows)
        .map(|row| {
            if row_nulls.as_ref().is_some_and(|nulls| nulls.is_null(row)) {
                return Ok(0);
            }
            let first_count = first.value_length(row).as_usize();
            match sources
                .iter()
                .find(|(_, array)| array.value_length(row).as_usize() != first_count)
            {
                Some((other, array)) => Err(ComponentMappingError::CombinedInstanceCountMismatch {
                    first: first_remapping.summary(),
                    first_count,
                    other: other.summary(),
                    other_count: array.value_length(row).as_usize(),
                }),
                None => Ok(first_count),
            }
        })
        .collect::<Result<Vec<usize>, _>>()?;

    let item_datatype = combined_target.item_field.data_type();
    let values = sources.try_mapped_ref(|(_, array)| {
        let start = array.offsets()[0].as_usize();
        let end = array.offsets()[array.len()].as_usize();
        if start == end {
            // A source without values, like one with only null rows, can have any datatype.
            return Ok(new_empty_array(item_datatype));
        }
        let values = array.values().slice(start, end - start);
        arrow::compute::cast(&values, item_datatype).map_err(|err| {
            ComponentMappingError::CastFailed {
                source_datatype: values.data_type().clone(),
                target_datatype: item_datatype.clone(),
                err: Arc::new(err),
            }
        })
    })?;

    // The index in `values[source]` of the first instance of `row`.
    let value_start = |source: usize, row: usize| {
        let offsets = sources[source].1.offsets();
        offsets[row].as_usize() - offsets[0].as_usize()
    };
    let num_sources = sources.len();
    let num_instances = row_lengths.iter().sum::<usize>();

    let source_nulls = values
        .iter()
        .map(|values| values.logical_nulls())
        .collect::<Vec<_>>();
    let instance_nulls = if source_nulls.iter().any(Option::is_some) {
        let mut valid = BooleanBufferBuilder::new(num_instances);
        for (row, &length) in row_lengths.iter().enumerate() {
            for instance in 0..length {
                valid.append(source_nulls.iter().enumerate().all(|(source, nulls)| {
                    nulls
                        .as_ref()
                        .is_none_or(|nulls| nulls.is_valid(value_start(source, row) + instance))
                }));
            }
        }
        Some(NullBuffer::new(valid.finish())).filter(|nulls| nulls.null_count() > 0)
    } else {
        None
    };

    let combining_failed = |err| ComponentMappingError::combining_failed(target, err);
    let row_lengths_ref = &row_lengths;
    let element_indices = (0..num_rows).flat_map(move |row| {
        (0..row_lengths_ref[row]).flat_map(move |instance| {
            (0..num_sources).map(move |source| (source, value_start(source, row) + instance))
        })
    });
    let combined_values = interleave_values(
        &values,
        element_indices,
        num_instances * num_sources,
        instance_nulls
            .as_ref()
            .map(|nulls| nulls.expand(num_sources))
            .as_ref(),
    )
    .map_err(combining_failed)?;
    let combined = FixedSizeListArray::try_new(
        combined_target.item_field.clone(),
        combined_target.size,
        combined_values,
        instance_nulls,
    )
    .map_err(combining_failed)?;
    ListArray::try_new(
        Arc::new(arrow::datatypes::Field::new_list_field(
            combined_target.datatype(),
            true,
        )),
        OffsetBuffer::from_lengths(row_lengths),
        Arc::new(combined),
        row_nulls,
    )
    .map_err(combining_failed)
}

/// Builds an array of the elements of `values` at `indices`, which are pairs of a source and an
/// element index in it.
///
/// All `values` have the same datatype.
/// For primitive datatypes, the result has `element_nulls`, and its null elements are NaN for
/// floating point types and zero for integer types.
/// For other datatypes, an element is null if it is null in its source.
fn interleave_values(
    values: &Vec1<ArrayRef>,
    indices: impl Iterator<Item = (usize, usize)>,
    num_elements: usize,
    element_nulls: Option<&NullBuffer>,
) -> Result<ArrayRef, ArrowError> {
    use arrow::array::PrimitiveArray;
    use arrow::datatypes::{
        ArrowPrimitiveType, Float16Type, Float32Type, Float64Type, Int8Type, Int16Type, Int32Type,
        Int64Type, UInt8Type, UInt16Type, UInt32Type, UInt64Type,
    };

    fn primitive<T: ArrowPrimitiveType>(
        values: &[ArrayRef],
        indices: impl Iterator<Item = (usize, usize)>,
        num_elements: usize,
        element_nulls: Option<&NullBuffer>,
        null_value: T::Native,
    ) -> ArrayRef {
        let sources = values
            .iter()
            .map(|values| values.as_primitive::<T>().values())
            .collect::<Vec<_>>();
        let mut combined = Vec::with_capacity(num_elements);
        combined.extend(indices.map(|(source, index)| sources[source][index]));
        if let Some(element_nulls) = element_nulls {
            for (value, valid) in std::iter::zip(&mut combined, element_nulls.iter()) {
                if !valid {
                    *value = null_value;
                }
            }
        }
        Arc::new(PrimitiveArray::<T>::new(
            combined.into(),
            element_nulls.cloned(),
        ))
    }

    let datatype = values.first().data_type();
    let values = values.as_slice();
    Ok(match datatype {
        DataType::Float16 => primitive::<Float16Type>(
            values,
            indices,
            num_elements,
            element_nulls,
            <<Float16Type as ArrowPrimitiveType>::Native>::NAN,
        ),
        DataType::Float32 => {
            primitive::<Float32Type>(values, indices, num_elements, element_nulls, f32::NAN)
        }
        DataType::Float64 => {
            primitive::<Float64Type>(values, indices, num_elements, element_nulls, f64::NAN)
        }
        DataType::Int8 => primitive::<Int8Type>(values, indices, num_elements, element_nulls, 0),
        DataType::Int16 => primitive::<Int16Type>(values, indices, num_elements, element_nulls, 0),
        DataType::Int32 => primitive::<Int32Type>(values, indices, num_elements, element_nulls, 0),
        DataType::Int64 => primitive::<Int64Type>(values, indices, num_elements, element_nulls, 0),
        DataType::UInt8 => primitive::<UInt8Type>(values, indices, num_elements, element_nulls, 0),
        DataType::UInt16 => {
            primitive::<UInt16Type>(values, indices, num_elements, element_nulls, 0)
        }
        DataType::UInt32 => {
            primitive::<UInt32Type>(values, indices, num_elements, element_nulls, 0)
        }
        DataType::UInt64 => {
            primitive::<UInt64Type>(values, indices, num_elements, element_nulls, 0)
        }
        _ => {
            let indices = indices.collect::<Vec<_>>();
            let values = values
                .iter()
                .map(|values| values.as_ref())
                .collect::<Vec<_>>();
            arrow::compute::interleave(&values, &indices)?
        }
    })
}

/// The error for sources `first` and `other` that don't have the same rows.
///
/// If one of them is a column, the error says that columns are static.
fn rows_differ(first: &ActiveRemapping, other: &ActiveRemapping) -> ComponentMappingError {
    let is_column =
        |remapping: &ActiveRemapping| matches!(remapping.source, RemappingSource::Column(_));
    match (is_column(first), is_column(other)) {
        (true, false) => ComponentMappingError::ColumnRowsDiffer {
            column: first.summary(),
            other: other.summary(),
        },
        (false, true) => ComponentMappingError::ColumnRowsDiffer {
            column: other.summary(),
            other: first.summary(),
        },
        _ => ComponentMappingError::CombinedRowsDiffer {
            first: first.summary(),
            other: other.summary(),
        },
    }
}

/// Returns the array of the source of `remapping` in `chunk`, with the selector applied.
fn source_array(
    remapping: &ActiveRemapping,
    chunk: &Chunk,
) -> Result<ListArray, ComponentMappingError> {
    let array = match remapping.source_component() {
        Some(component) => chunk
            .components()
            .get_array(component)
            .ok_or(ComponentMappingError::NoComponentDataForQuery(component))?,
        None => chunk
            .components()
            .list_arrays()
            .exactly_one()
            .map_err(|arrays| ComponentMappingError::ColumnChunkComponents(arrays.count()))?,
    };
    apply_selector(remapping, array.clone())
}

/// The row id of a row that combines source rows with `source_row_ids`.
///
/// That is the row id of the sources if they all have the same one.
/// Otherwise it is a new row id at the time of the newest source row id, which only depends on
/// `source_row_ids`.
fn combined_row_id(source_row_ids: &Vec1<RowId>) -> RowId {
    let first = *source_row_ids.first();
    if source_row_ids.iter().all(|row_id| *row_id == first) {
        return first;
    }
    let newest = source_row_ids.iter().max().copied().unwrap_or(first);
    RowId::from_tuid(re_types_core::external::re_tuid::Tuid::from_nanos_and_inc(
        newest.as_tuid().nanos_since_epoch(),
        Hash64::hash(source_row_ids.as_slice()).hash64(),
    ))
}

/// Combines the source arrays into `target` of `base_chunk`, then applies `cast_rule`.
///
/// `base_chunk` has the data of `base_remapping` and the timelines of the result.
/// The rows of `source_chunks` are the source rows of the combined rows, and give their row ids,
/// see [`combined_row_id`].
fn combine_into_chunk(
    target: ComponentIdentifier,
    combined_target: &CombinedTarget,
    cast_rule: Option<ComponentCastRule>,
    arrays: &Vec1<(&ActiveRemapping, ListArray)>,
    base_remapping: &ActiveRemapping,
    base_chunk: &Chunk,
    source_chunks: &Vec1<&Chunk>,
) -> Result<Chunk, ComponentMappingError> {
    let combined = combine_list_arrays(target, combined_target, arrays)?;
    let combined = match cast_rule
        .and_then(|rule| rule.datatype_for(&combined.value_type()))
        .cloned()
    {
        Some(datatype) => cast_list_values(&combined, datatype)?,
        None => combined,
    };
    let base_component = match base_remapping.source_component() {
        Some(component) => component,
        None => {
            base_chunk
                .components()
                .component_descriptors()
                .exactly_one()
                .map_err(|descriptors| {
                    ComponentMappingError::ColumnChunkComponents(descriptors.count())
                })?
                .component
        }
    };
    let combined = base_chunk.with_shadowed_component(base_component, target, |_| Ok(combined))?;

    let row_ids = combined
        .row_ids_slice()
        .iter()
        .enumerate()
        .map(|(row, base_row_id)| {
            let source_row_ids = source_chunks.mapped_ref(|chunk| {
                chunk
                    .row_ids_slice()
                    .get(row)
                    .copied()
                    .unwrap_or(*base_row_id)
            });
            combined_row_id(&source_row_ids)
        })
        .collect::<Vec<_>>();
    if row_ids == combined.row_ids_slice() {
        return Ok(combined);
    }
    Chunk::from_native_row_ids(
        re_chunk_store::ChunkId::new(),
        combined.entity_path().clone(),
        None,
        &row_ids,
        combined.timelines().clone(),
        combined.components().clone(),
    )
    .map_err(|err| ComponentMappingError::combining_failed(target, err))
}

/// Looks up the query result of every combined source with `lookup`, in order.
///
/// Fails with the error of the first source that `lookup` fails for.
fn combined_source_results<'a, T: Clone>(
    remappings: &'a Vec1<ActiveRemapping>,
    lookup: impl Fn(&ActiveRemapping) -> Result<Cow<'a, T>, ComponentMappingError>,
) -> Result<Vec1<(&'a ActiveRemapping, Cow<'a, T>)>, ComponentMappingError> {
    remappings.try_mapped_ref(|remapping| Ok((remapping, lookup(remapping)?)))
}

/// Combines the latest-at results of the combined sources into a unit chunk of `target`.
///
/// The sources have the same row when they have the same row id, or when they are all static.
/// Returns the hash of all source row ids together with the combined chunk.
pub fn combine_latest_at<'a>(
    target: ComponentIdentifier,
    remappings: &'a Vec1<ActiveRemapping>,
    cast_rule: Option<ComponentCastRule>,
    reflection: &Reflection,
    lookup: impl Fn(&ActiveRemapping) -> Result<Cow<'a, UnitChunkShared>, ComponentMappingError>,
) -> Result<(Hash64, UnitChunkShared), ComponentMappingError> {
    let combined_target = CombinedTarget::new(target, remappings.len(), reflection)?;
    let units = combined_source_results(remappings, lookup)?;

    let recording_result_hash = Hash64::hash(
        units
            .iter()
            .map(|(_, unit)| unit.row_id())
            .collect::<Vec<_>>(),
    );
    let (first, first_unit) = units.first();
    let same_row = |unit: &UnitChunkShared| {
        if first_unit.is_static() {
            unit.is_static()
        } else {
            !unit.is_static() && unit.row_id() == first_unit.row_id()
        }
    };
    if let Some((other, _)) = units.iter().find(|(_, unit)| !same_row(unit)) {
        return Err(rows_differ(first, other));
    }
    let arrays = units
        .try_mapped_ref(|(remapping, unit)| Ok((*remapping, source_array(remapping, unit)?)))?;
    let combined = combine_into_chunk(
        target,
        &combined_target,
        cast_rule,
        &arrays,
        first,
        first_unit,
        &units.mapped_ref(|(_, unit)| &***unit),
    )?;
    let combined = Arc::new(combined)
        .to_unit()
        .expect("The source chunks were unit chunks.");
    Ok((recording_result_hash, combined))
}

/// Combines the range results of the combined sources into chunks of `target`.
///
/// The sources have the same rows when they have the same row ids, or when they have as many
/// chunks and the chunks at the same position are all static with the same number of rows.
/// Returns the hash of all source chunks together with the combined chunks.
pub fn combine_range<'a>(
    target: ComponentIdentifier,
    remappings: &'a Vec1<ActiveRemapping>,
    cast_rule: Option<ComponentCastRule>,
    reflection: &Reflection,
    lookup: impl Fn(&ActiveRemapping) -> Result<Cow<'a, Vec<Chunk>>, ComponentMappingError>,
) -> Result<(Hash64, Vec<Chunk>), ComponentMappingError> {
    re_tracing::profile_function!();

    let combined_target = CombinedTarget::new(target, remappings.len(), reflection)?;
    let per_source = combined_source_results(remappings, lookup)?;

    let recording_result_hash = Hash64::hash(
        per_source
            .iter()
            .map(|(_, chunks)| recording_chunks_hash(chunks))
            .collect::<Vec<_>>(),
    );

    let (_, first_chunks) = per_source.first();
    let have_same_rows = |a: &Chunk, b: &Chunk| {
        a.num_rows() == b.num_rows()
            && ((a.is_static() && b.is_static()) || a.row_ids_slice() == b.row_ids_slice())
    };
    let same_chunk_layout = per_source.iter().all(|(_, chunks)| {
        chunks.len() == first_chunks.len()
            && std::iter::zip(chunks.iter(), first_chunks.iter()).all(|(a, b)| have_same_rows(a, b))
    });

    let combined = if same_chunk_layout {
        (0..first_chunks.len())
            .map(|position| {
                let chunks =
                    per_source.mapped_ref(|(remapping, chunks)| (*remapping, &chunks[position]));
                let (base_remapping, base_chunk) = *chunks.first();
                let arrays = chunks.try_mapped_ref(|(remapping, chunk)| {
                    Ok((*remapping, source_array(remapping, chunk)?))
                })?;
                combine_into_chunk(
                    target,
                    &combined_target,
                    cast_rule,
                    &arrays,
                    base_remapping,
                    base_chunk,
                    &chunks.mapped_ref(|(_, chunk)| *chunk),
                )
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        let per_source =
            per_source.mapped_ref(|(remapping, chunks)| (*remapping, chunks.as_slice()));
        combine_range_by_row_id(target, &combined_target, cast_rule, &per_source)?
    };
    Ok((recording_result_hash, combined))
}

/// Casts the values of `array` to `item_datatype`.
///
/// An array without values gets an empty values array of `item_datatype`, because a selector
/// that finds nothing in a chunk can give values of any datatype.
fn with_item_datatype(
    array: &ListArray,
    item_datatype: &DataType,
) -> Result<ListArray, ComponentMappingError> {
    if array.offsets().first() != array.offsets().last() {
        return cast_list_values(array, item_datatype.clone());
    }
    Ok(ListArray::new(
        Arc::new(arrow::datatypes::Field::new_list_field(
            item_datatype.clone(),
            true,
        )),
        OffsetBuffer::new_zeroed(array.len()),
        new_empty_array(item_datatype),
        array.nulls().cloned(),
    ))
}

/// Combines range results whose sources have the same row ids in differently split chunks.
///
/// The result has the chunks of the first source.
fn combine_range_by_row_id(
    target: ComponentIdentifier,
    combined_target: &CombinedTarget,
    cast_rule: Option<ComponentCastRule>,
    per_source: &Vec1<(&ActiveRemapping, &[Chunk])>,
) -> Result<Vec<Chunk>, ComponentMappingError> {
    re_tracing::profile_function!();

    let (first, first_chunks) = per_source.first();
    let item_datatype = combined_target.item_field.data_type();
    let num_rows = |chunks: &[Chunk]| chunks.iter().map(|c| c.num_rows()).sum::<usize>();

    // Static rows have no row ids to align by.
    let has_static = |chunks: &[Chunk]| chunks.iter().any(|chunk| chunk.is_static());
    if let Some((static_source, _)) = per_source.iter().find(|(_, chunks)| has_static(chunks)) {
        let (other, _) = per_source
            .iter()
            .find(|(_, chunks)| !has_static(chunks))
            .unwrap_or_else(|| per_source.last());
        return Err(rows_differ(static_source, other));
    }

    // Per source: the array of every chunk, and the chunk and row of every row id.
    let sources = per_source.try_mapped_ref(|(remapping, chunks)| {
        if num_rows(chunks) != num_rows(first_chunks) {
            return Err(rows_differ(first, remapping));
        }
        let arrays = chunks
            .iter()
            .map(|chunk| with_item_datatype(&source_array(remapping, chunk)?, item_datatype))
            .collect::<Result<Vec<_>, _>>()?;
        let rows = chunks
            .iter()
            .enumerate()
            .flat_map(|(chunk_index, chunk)| {
                chunk
                    .row_ids_slice()
                    .iter()
                    .enumerate()
                    .map(move |(row, row_id)| (*row_id, (chunk_index, row)))
            })
            .collect::<ahash::HashMap<_, _>>();
        Ok((*remapping, arrays, rows))
    })?;

    first_chunks
        .iter()
        .map(|base_chunk| {
            let arrays = sources.try_mapped_ref(|(remapping, arrays, rows)| {
                let indices = base_chunk
                    .row_ids_slice()
                    .iter()
                    .map(|row_id| {
                        rows.get(row_id)
                            .copied()
                            .ok_or_else(|| rows_differ(first, remapping))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let arrays = arrays
                    .iter()
                    .map(|array| array as &dyn arrow::array::Array)
                    .collect::<Vec<_>>();
                let aligned = arrow::compute::interleave(&arrays, &indices)
                    .map_err(|err| ComponentMappingError::combining_failed(target, err))?;
                Ok((*remapping, aligned.as_list::<i32>().clone()))
            })?;
            combine_into_chunk(
                target,
                combined_target,
                cast_rule,
                &arrays,
                first,
                base_chunk,
                &Vec1::new(base_chunk),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::sync::Arc;

    use re_arrow_util::ArrowArrayDowncastRef as _;
    use re_chunk_store::{Chunk, LatestAtQuery, RangeQuery, RowId, UnitChunkShared};
    use re_log_types::{
        AbsoluteTimeRange, TimePoint, build_frame_nr,
        external::arrow::array::{ArrayRef, Float64Array, Int64Array, StructArray},
        hash::Hash64,
    };
    use re_sdk_types::archetypes::Points2D;
    use re_sdk_types::components::Position2D;
    use re_test_context::TestContext;
    use re_types_core::{ComponentDescriptor, ComponentIdentifier};
    use re_viewer_context::{
        ColumnValues, SourceColumn, SourceComponent, TableColumns, ViewId,
        VisualizerComponentMappings, VisualizerComponentSource,
    };

    use super::{ActiveRemapping, combine_range};
    use crate::ComponentMappingError;
    use crate::blueprint_resolved_results::RemappingSource;
    use crate::query::{
        latest_at_with_blueprint_resolved_data, range_with_blueprint_resolved_data,
        run_with_test_view_context, test_data_result, test_instruction,
    };

    fn f64s(values: &[f64]) -> ArrayRef {
        Arc::new(Float64Array::from(values.to_vec()))
    }

    fn i64s(values: &[i64]) -> ArrayRef {
        Arc::new(Int64Array::from(values.to_vec()))
    }

    fn frame(frame: i64) -> TimePoint {
        TimePoint::from([build_frame_nr(frame)])
    }

    fn positions() -> ComponentIdentifier {
        Points2D::descriptor_positions().component
    }

    /// Logs one chunk on `entity` per item of `rows`, with one row at its time point and with its
    /// arrays by component.
    fn log_rows(
        test_context: &mut TestContext,
        rows: impl IntoIterator<Item = (TimePoint, Vec<(&'static str, ArrayRef)>)>,
    ) {
        for (timepoint, arrays) in rows {
            test_context.log_entity("entity", |builder| {
                builder.with_row(
                    RowId::new(),
                    timepoint,
                    arrays
                        .into_iter()
                        .map(|(name, array)| (ComponentDescriptor::partial(name), array)),
                )
            });
        }
    }

    /// The source components of pairs of source component and selector, in order.
    /// An empty selector is none.
    fn combined_components(sources: &[(&'static str, &str)]) -> VisualizerComponentSource {
        VisualizerComponentSource::Sources(
            vec1::Vec1::try_from_vec(
                sources
                    .iter()
                    .map(|(source, selector)| {
                        SourceComponent {
                            component: (*source).into(),
                            selector: (*selector).to_owned(),
                        }
                        .into()
                    })
                    .collect(),
            )
            .expect("at least one source"),
        )
    }

    /// Returns the latest-at and range results of the mapping from `source` on `entity`, together
    /// with their query result hashes, in that order.
    fn query(
        test_context: &TestContext,
        target: ComponentIdentifier,
        source: VisualizerComponentSource,
    ) -> (
        [Result<Vec<Position2D>, ComponentMappingError>; 2],
        [Hash64; 2],
    ) {
        let instruction = test_instruction(VisualizerComponentMappings::from([(target, source)]));
        let data_result = test_data_result("entity");
        run_with_test_view_context(test_context, |ctx| {
            let latest = latest_at_with_blueprint_resolved_data(
                ctx,
                &LatestAtQuery::new("frame_nr".into(), 2),
                &data_result,
                [target],
                Some(&instruction),
            );
            let latest_hash = latest.query_result_hash();
            let latest = match latest.get_unit_chunk_with_source(target, true) {
                Some((_, Ok(Some(unit)))) => Ok(unit
                    .iter_component::<Position2D>(target)
                    .flat_map(|batch| batch.to_vec())
                    .collect()),
                Some((_, Err(err))) => Err(err.clone()),
                other => panic!("Expected a latest-at result, got {other:?}"),
            };

            let range = range_with_blueprint_resolved_data(
                ctx,
                &RangeQuery::new("frame_nr".into(), AbsoluteTimeRange::EVERYTHING),
                &data_result,
                [target],
                &instruction,
            );
            let range_hash = range.query_result_hash();
            let range = match range.component_sources[&target].error() {
                Some(err) => Err(err.clone()),
                None => Ok(chunk_positions(
                    &range.store_results.components[&target],
                    target,
                )),
            };
            ([latest, range], [latest_hash, range_hash])
        })
    }

    /// Returns the latest-at unit chunk of the mapping from `source` on `entity` at frame 2.
    fn query_unit(
        test_context: &TestContext,
        target: ComponentIdentifier,
        source: VisualizerComponentSource,
    ) -> UnitChunkShared {
        let instruction = test_instruction(VisualizerComponentMappings::from([(target, source)]));
        let data_result = test_data_result("entity");
        run_with_test_view_context(test_context, |ctx| {
            let latest = latest_at_with_blueprint_resolved_data(
                ctx,
                &LatestAtQuery::new("frame_nr".into(), 2),
                &data_result,
                [target],
                Some(&instruction),
            );
            match latest.get_unit_chunk_with_source(target, true) {
                Some((_, Ok(Some(unit)))) => unit.into_owned(),
                other => panic!("Expected a combined unit chunk, got {other:?}"),
            }
        })
    }

    /// Returns the `target` positions of all `chunks`, in order.
    fn chunk_positions(chunks: &[Chunk], target: ComponentIdentifier) -> Vec<Position2D> {
        chunks
            .iter()
            .flat_map(|chunk| {
                chunk
                    .iter_component::<Position2D>(target)
                    .flat_map(|batch| batch.to_vec())
            })
            .collect()
    }

    /// Asserts that latest-at and range queries of `source` for `target` on `entity` fail with
    /// an error that `is_expected` accepts.
    #[track_caller]
    fn assert_fails(
        test_context: &TestContext,
        target: ComponentIdentifier,
        source: VisualizerComponentSource,
        is_expected: fn(&ComponentMappingError) -> bool,
    ) {
        for result in query(test_context, target, source).0 {
            assert!(
                result.as_ref().is_err_and(is_expected),
                "unexpected result: {result:?}"
            );
        }
    }

    /// A test context with `x` and `y` in one row, with two and `num_y` instances.
    fn same_row(num_y: i64) -> TestContext {
        let mut test_context = TestContext::new();
        log_rows(
            &mut test_context,
            [(
                frame(1),
                vec![
                    ("x", f64s(&[1.0, 2.0])),
                    ("y", i64s(&(0..num_y).collect::<Vec<_>>())),
                ],
            )],
        );
        test_context
    }

    /// Two scalar components of different types are combined into 2D positions.
    /// Latest-at returns the combined values of the latest row, and range returns them for every
    /// row.
    #[test]
    fn combined_components_resolve_to_fixed_size_list_target() {
        let row = |x: [f64; 2], y: [i64; 2]| vec![("x", f64s(&x)), ("y", i64s(&y))];
        let mut test_context = TestContext::new();
        log_rows(
            &mut test_context,
            [
                (frame(1), row([11.0, 12.0], [103, 104])),
                (frame(2), row([21.0, 22.0], [203, 204])),
            ],
        );

        let ([latest, range], _) = query(
            &test_context,
            positions(),
            combined_components(&[("x", ""), ("y", "")]),
        );
        assert_eq!(
            latest.unwrap(),
            vec![Position2D::new(21.0, 203.0), Position2D::new(22.0, 204.0)]
        );
        assert_eq!(
            range.unwrap(),
            vec![
                Position2D::new(11.0, 103.0),
                Position2D::new(12.0, 104.0),
                Position2D::new(21.0, 203.0),
                Position2D::new(22.0, 204.0),
            ]
        );
    }

    /// Combining fails when the number of sources differs from the list size of the target.
    #[test]
    fn combined_source_count_must_match_target() {
        assert_fails(
            &same_row(2),
            positions(),
            combined_components(&[("x", ""), ("y", ""), ("x", "")]),
            |err| {
                matches!(
                    err,
                    ComponentMappingError::CombinedSourceCountMismatch {
                        expected: 2,
                        actual: 3,
                        ..
                    }
                )
            },
        );
    }

    /// Combining fails when the target isn't a fixed size list.
    #[test]
    fn combined_target_must_be_fixed_size_list() {
        assert_fails(
            &same_row(2),
            Points2D::descriptor_radii().component,
            combined_components(&[("x", ""), ("y", "")]),
            |err| {
                matches!(
                    err,
                    ComponentMappingError::CombinedTargetNotFixedSizeList { .. }
                )
            },
        );
    }

    /// Combining fails when the sources have different instance counts.
    #[test]
    fn combined_sources_must_have_same_instance_count() {
        assert_fails(
            &same_row(3),
            positions(),
            combined_components(&[("x", ""), ("y", "")]),
            |err| {
                matches!(
                    err,
                    ComponentMappingError::CombinedInstanceCountMismatch { .. }
                )
            },
        );
    }

    /// Combining fails for sources that are in different rows.
    #[test]
    fn combined_sources_in_different_rows() {
        let mut different_rows = TestContext::new();
        log_rows(
            &mut different_rows,
            [
                (frame(1), vec![("x", f64s(&[1.0, 2.0]))]),
                (frame(1), vec![("y", i64s(&[3, 4]))]),
            ],
        );
        assert_fails(
            &different_rows,
            positions(),
            combined_components(&[("x", ""), ("y", "")]),
            |err| matches!(err, ComponentMappingError::CombinedRowsDiffer { .. }),
        );
    }

    /// Each combined source applies its own selector before combining.
    /// Here both coordinates come from fields of one struct component.
    #[test]
    fn combined_components_apply_selector_per_source() {
        let point =
            StructArray::try_from(vec![("x", f64s(&[1.0, 2.0])), ("y", i64s(&[3, 4]))]).unwrap();
        let mut test_context = TestContext::new();
        log_rows(
            &mut test_context,
            [(frame(1), vec![("point", Arc::new(point) as ArrayRef)])],
        );

        for result in query(
            &test_context,
            positions(),
            combined_components(&[("point", ".x"), ("point", ".y")]),
        )
        .0
        {
            assert_eq!(
                result.unwrap(),
                vec![Position2D::new(1.0, 3.0), Position2D::new(2.0, 4.0)]
            );
        }
    }

    /// An instance with a null in one of its sources is null, and all its elements are NaN.
    /// Visualizers read the element values without checking for nulls, so they see NaN
    /// instead of a zero that looks like real data.
    #[test]
    fn combined_null_instance_is_nan() {
        use re_log_types::external::arrow::array::{Array as _, AsArray as _};
        use re_log_types::external::arrow::datatypes::Float32Type;

        let x = Arc::new(Float64Array::from(vec![Some(1.0), None])) as ArrayRef;
        let mut test_context = TestContext::new();
        log_rows(
            &mut test_context,
            [(frame(1), vec![("x", x), ("y", i64s(&[3, 4]))])],
        );

        let cell = query_unit(
            &test_context,
            positions(),
            combined_components(&[("x", ""), ("y", "")]),
        )
        .component_batch_raw(positions())
        .expect("a combined cell");
        let instances = cell.as_fixed_size_list();
        assert!(instances.is_valid(0));
        assert!(instances.is_null(1));
        let values = instances.values().as_primitive::<Float32Type>().values();
        assert_eq!(&values[..2], &[1.0, 3.0]);
        assert!(values[2].is_nan() && values[3].is_nan(), "{values:?}");
    }

    /// A row that is null in one source is null in the combined result, also when the other
    /// sources have instances in it.
    /// Here an optional selector doesn't find its field in the struct of one source.
    #[test]
    fn combined_null_row_from_optional_selector() {
        let point = StructArray::try_from(vec![("x", f64s(&[1.0, 2.0]))]).unwrap();
        let mut test_context = TestContext::new();
        log_rows(
            &mut test_context,
            [(frame(1), vec![("point", Arc::new(point) as ArrayRef)])],
        );

        for result in query(
            &test_context,
            positions(),
            combined_components(&[("point", ".x"), ("point", ".y?")]),
        )
        .0
        {
            assert_eq!(result.unwrap(), vec![]);
        }
    }

    /// Static sources logged in different rows are combined by latest-at and range queries.
    /// The combined row keeps its row id while the sources stay the same.
    /// A new row for one of the sources changes the combined values, the row id and the query
    /// result hashes.
    #[test]
    fn combined_static_sources_in_different_rows() {
        let source = combined_components(&[("x", ""), ("y", "")]);
        let mut test_context = TestContext::new();
        log_rows(
            &mut test_context,
            [
                (TimePoint::STATIC, vec![("x", f64s(&[1.0, 2.0]))]),
                (TimePoint::STATIC, vec![("y", i64s(&[3, 4]))]),
            ],
        );
        let (results, hashes) = query(&test_context, positions(), source.clone());
        for result in results {
            assert_eq!(
                result.unwrap(),
                vec![Position2D::new(1.0, 3.0), Position2D::new(2.0, 4.0)]
            );
        }
        let row_id = query_unit(&test_context, positions(), source.clone()).row_id();
        assert_eq!(
            query_unit(&test_context, positions(), source.clone()).row_id(),
            row_id,
            "the row id stays the same between queries"
        );

        log_rows(
            &mut test_context,
            [(TimePoint::STATIC, vec![("y", i64s(&[5, 6]))])],
        );
        let (results, new_hashes) = query(&test_context, positions(), source.clone());
        for result in results {
            assert_eq!(
                result.unwrap(),
                vec![Position2D::new(1.0, 5.0), Position2D::new(2.0, 6.0)]
            );
        }
        assert_ne!(
            query_unit(&test_context, positions(), source.clone()).row_id(),
            row_id
        );
        assert_ne!(hashes[0], new_hashes[0], "latest-at hash");
        assert_ne!(hashes[1], new_hashes[1], "range hash");
    }

    /// Bootstrapping a range query with a combined target adds the combined values from before
    /// the range, also when the range itself has no data.
    #[test]
    fn combined_target_merges_bootstrapped_data() {
        let target = positions();
        let instruction = test_instruction(VisualizerComponentMappings::from([(
            target,
            combined_components(&[("x", ""), ("y", "")]),
        )]));
        let data_result = test_data_result("entity");

        let mut test_context = TestContext::new();
        let mut expected = Vec::new();
        for (frame_nr, x, y) in [(1, 1.0, 2), (10, 3.0, 4)] {
            log_rows(
                &mut test_context,
                [(frame(frame_nr), vec![("x", f64s(&[x])), ("y", i64s(&[y]))])],
            );
            expected.push(Position2D::new(x as f32, y as f32));

            let positions = run_with_test_view_context(&test_context, |ctx| {
                let mut range = range_with_blueprint_resolved_data(
                    ctx,
                    &RangeQuery::new("frame_nr".into(), AbsoluteTimeRange::new(5, 20)),
                    &data_result,
                    [target],
                    &instruction,
                );
                let latest = latest_at_with_blueprint_resolved_data(
                    ctx,
                    &LatestAtQuery::new("frame_nr".into(), 4),
                    &data_result,
                    [target],
                    Some(&instruction),
                );
                range.merge_bootstrapped_data(latest);

                let error = range.component_sources[&target].error();
                assert!(error.is_none(), "{error:?}");
                chunk_positions(&range.store_results.components[&target], target)
            });
            assert_eq!(positions, expected, "after logging frame {frame_nr}");
        }
    }

    /// A chunk of `entity` with one row of component `name` per pair of `rows` and `values`.
    fn chunk(name: &'static str, rows: &[(RowId, i64)], values: &[ArrayRef]) -> Chunk {
        let mut builder = Chunk::builder("entity");
        for ((row_id, frame_nr), array) in std::iter::zip(rows, values) {
            builder = builder.with_row(
                *row_id,
                frame(*frame_nr),
                [(ComponentDescriptor::partial(name), array.clone())],
            );
        }
        builder.build().unwrap()
    }

    /// A range query combines sources that have the same rows in differently split chunks, like
    /// the pieces of a chunk that was split by column and then by row.
    /// This also holds when a source has a different datatype in each chunk, and when an
    /// optional selector finds nothing in some chunks, which makes those rows empty.
    #[test]
    fn combined_range_aligns_differently_split_chunks() {
        let rows = [(RowId::new(), 1), (RowId::new(), 2)];
        let x_chunks = vec![chunk("x", &rows, &[f64s(&[1.0]), f64s(&[2.0])])];
        let point = |field: &str, value: i64| {
            Arc::new(StructArray::try_from(vec![(field, i64s(&[value]))]).unwrap()) as ArrayRef
        };
        let remapping = |source: &'static str, selector: Option<&str>| ActiveRemapping {
            source: RemappingSource::Component(source.into()),
            selector: selector.map(|selector| selector.parse().unwrap()),
        };

        let cases = [
            (
                remapping("y", None),
                vec![
                    chunk("y", &rows[1..], &[i64s(&[4])]),
                    chunk("y", &rows[..1], &[i64s(&[3])]),
                ],
                vec![Position2D::new(1.0, 3.0), Position2D::new(2.0, 4.0)],
            ),
            (
                remapping("y", None),
                vec![
                    chunk("y", &rows[1..], &[i64s(&[4])]),
                    chunk("y", &rows[..1], &[f64s(&[3.0])]),
                ],
                vec![Position2D::new(1.0, 3.0), Position2D::new(2.0, 4.0)],
            ),
            (
                remapping("point", Some(".y?")),
                vec![
                    chunk("point", &rows[1..], &[point("y", 4)]),
                    chunk("point", &rows[..1], &[point("z", 3)]),
                ],
                vec![Position2D::new(2.0, 4.0)],
            ),
        ];

        let test_context = TestContext::new();
        run_with_test_view_context(&test_context, |ctx| {
            for (other, other_chunks, expected) in cases {
                let remappings = vec1::vec1![remapping("x", None), other];
                let (_, chunks) = combine_range(
                    positions(),
                    &remappings,
                    None,
                    ctx.viewer_ctx.reflection(),
                    |remapping| {
                        Ok(Cow::Owned(
                            if remapping.source == RemappingSource::Component("x".into()) {
                                x_chunks.clone()
                            } else {
                                other_chunks.clone()
                            },
                        ))
                    },
                )
                .unwrap();
                assert_eq!(
                    chunk_positions(&chunks, positions()),
                    expected,
                    "{other_chunks:?}"
                );
            }
        });
    }

    /// A table with columns of one value per record.
    ///
    /// Every read of a column gives the same values and row id.
    struct TestTable {
        columns: Vec<(&'static str, ColumnValues)>,
    }

    impl TableColumns for TestTable {
        fn column(
            &self,
            column: &re_viewer_context::ColumnName,
        ) -> Option<Result<ColumnValues, Box<dyn std::error::Error + Send + Sync>>> {
            self.columns
                .iter()
                .find(|(name, _)| *name == column.as_str())
                .map(|(_, values)| Ok(values.clone()))
        }
    }

    /// A test context with an empty `entity` and a table with the given columns for the test view.
    fn table_test_context(columns: Vec<(&'static str, ArrayRef)>) -> TestContext {
        let columns = columns
            .into_iter()
            .map(|(name, values)| {
                (
                    name,
                    ColumnValues {
                        row_id: RowId::new(),
                        values,
                    },
                )
            })
            .collect();
        let mut test_context = TestContext::new();
        test_context
            .active_tables
            .insert(ViewId::invalid(), Arc::new(TestTable { columns }));
        test_context
    }

    /// A column with a selector, where an empty selector is none.
    fn column(column: &'static str, selector: &str) -> SourceColumn {
        SourceColumn {
            column: column.into(),
            selector: selector.to_owned(),
        }
    }

    /// A column source reads the values of the column, cast to the target's datatype, both for
    /// latest-at and range queries. A column with the name of the target is read the same way.
    #[test]
    fn column_source_reads_table_column() {
        let values = || {
            Arc::new(
                re_log_types::external::arrow::array::FixedSizeListArray::from_iter_primitive::<
                    re_log_types::external::arrow::datatypes::Float64Type,
                    _,
                    _,
                >(
                    [Some([Some(1.0), Some(2.0)]), Some([Some(3.0), Some(4.0)])],
                    2,
                ),
            ) as ArrayRef
        };
        let test_context = table_test_context(vec![
            ("position", values()),
            ("Points2D:positions", values()),
        ]);
        let expected = vec![Position2D::new(1.0, 2.0), Position2D::new(3.0, 4.0)];

        for name in ["position", "Points2D:positions"] {
            let source = column(name, "").into();
            for result in query(&test_context, positions(), source).0 {
                assert_eq!(result.unwrap(), expected, "{name}");
            }
        }
    }

    /// Two scalar columns of different types are combined into 2D positions, with a selector
    /// per column. Both queries give the same values, and the query result hash stays the same
    /// while the table does.
    #[test]
    fn combined_columns_resolve_to_fixed_size_list_target() {
        let point = StructArray::try_from(vec![("y", i64s(&[3, 4]))]).unwrap();
        let test_context =
            table_test_context(vec![("x", f64s(&[1.0, 2.0])), ("point", Arc::new(point))]);
        let source = VisualizerComponentSource::Sources(vec1::vec1![
            column("x", "").into(),
            column("point", ".y").into()
        ]);

        let (results, hashes) = query(&test_context, positions(), source.clone());
        for result in results {
            assert_eq!(
                result.unwrap(),
                vec![Position2D::new(1.0, 3.0), Position2D::new(2.0, 4.0)]
            );
        }
        assert_eq!(hashes, query(&test_context, positions(), source).1);
    }

    /// A latest-at query of a column source gives values that share the Arrow buffer of the
    /// table column, so the values are not copied.
    #[test]
    fn column_source_does_not_copy_values() {
        let column_values = Float64Array::from(vec![1.0, 2.0, 3.0]);
        let test_context = table_test_context(vec![("x", Arc::new(column_values.clone()))]);
        let target = ComponentIdentifier::from("target");
        let instruction = test_instruction(VisualizerComponentMappings::from([(
            target,
            column("x", "").into(),
        )]));
        let data_result = test_data_result("entity");

        let unit = run_with_test_view_context(&test_context, |ctx| {
            let latest = latest_at_with_blueprint_resolved_data(
                ctx,
                &LatestAtQuery::new("frame_nr".into(), 2),
                &data_result,
                [target],
                Some(&instruction),
            );
            match latest.get_unit_chunk_with_source(target, true) {
                Some((_, Ok(Some(unit)))) => unit.into_owned(),
                other => panic!("Expected a column unit chunk, got {other:?}"),
            }
        });

        let values = unit.component_batch_raw(target).unwrap();
        let values = values.downcast_array_ref::<Float64Array>().unwrap();
        assert_eq!(values, &column_values);
        assert_eq!(
            values.values().as_ptr(),
            column_values.values().as_ptr(),
            "the query values should use the buffer of the column values"
        );
    }

    /// A column source is an error without a table, and for a column the table doesn't have.
    /// A combined source with such a column is an error too.
    #[test]
    fn column_source_without_column_is_an_error() {
        let combined = || {
            VisualizerComponentSource::Sources(vec1::vec1![
                column("x", "").into(),
                column("y", "").into()
            ])
        };

        for source in [column("y", "").into(), combined()] {
            assert_fails(&TestContext::new(), positions(), source.clone(), |err| {
                matches!(err, ComponentMappingError::NoTable(_))
            });
            let test_context = table_test_context(vec![("x", f64s(&[1.0]))]);
            assert_fails(
                &test_context,
                positions(),
                source,
                |err| matches!(err, ComponentMappingError::ColumnNotFound(column) if column.as_str() == "y"),
            );
        }
    }

    /// A column can't be combined with a temporal source component, in either order.
    /// The error says that the column is static.
    #[test]
    fn column_with_temporal_component_is_an_error() {
        let mut test_context = table_test_context(vec![("x", f64s(&[1.0]))]);
        log_rows(&mut test_context, [(frame(1), vec![("y", i64s(&[2]))])]);
        let y = || SourceComponent::simple_map("y".into()).into();
        let x = || column("x", "").into();

        for sources in [vec1::vec1![x(), y()], vec1::vec1![y(), x()]] {
            assert_fails(
                &test_context,
                positions(),
                VisualizerComponentSource::Sources(sources),
                |err| matches!(err, ComponentMappingError::ColumnRowsDiffer { .. }),
            );
        }
    }

    /// The query result hashes of a column source follow the row id of the column.
    /// A new row id with the same values gives new hashes.
    #[test]
    fn column_source_hash_follows_row_id() {
        let source = || column("x", "").into();
        let hashes = |test_context: &TestContext| {
            let (results, hashes) = query(test_context, positions(), source());
            for result in results {
                assert_eq!(result.unwrap(), vec![Position2D::new(1.0, 2.0)]);
            }
            hashes
        };
        let values = || {
            Arc::new(
                re_log_types::external::arrow::array::FixedSizeListArray::from_iter_primitive::<
                    re_log_types::external::arrow::datatypes::Float64Type,
                    _,
                    _,
                >([Some([Some(1.0), Some(2.0)])], 2),
            ) as ArrayRef
        };

        let test_context = table_test_context(vec![("x", values())]);
        let new_row_id = table_test_context(vec![("x", values())]);
        let [latest, range] = hashes(&test_context);
        let [new_latest, new_range] = hashes(&new_row_id);
        assert_eq!(hashes(&test_context), [latest, range]);
        assert_ne!(latest, new_latest, "latest-at hash");
        assert_ne!(range, new_range, "range hash");
    }
}
