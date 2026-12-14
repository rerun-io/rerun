//! A recording with one entity that has one instance per row of a table,
//! and the columns of the table.
//!
//! The view layout shows this recording in a view.
//! Visualizers read the columns through component mappings with column sources.

use std::sync::{Arc, OnceLock};

use ahash::HashMap;
use arrow::array::{
    Array as _, ArrayRef, Int32Array, ListArray, RecordBatch, UInt64Array, new_null_array,
};
use arrow::datatypes::{DataType, UnionMode};
use arrow::error::ArrowError;
use itertools::Itertools as _;
use re_arrow_util::{ArrowArrayDowncastRef as _, concat_arrays};
use re_byte_size::SizeBytes as _;
use re_chunk_store::external::re_chunk::{Chunk, ChunkError};
use re_entity_db::EntityDb;
use re_log_types::{EntityPath, TimePoint};
use re_types_core::{ComponentDescriptor, RowId};
use re_viewer_context::{ColumnName, ColumnValues, TableColumns};

/// The entity of a rows recording, with one instance per row of a table.
pub const ROWS_ENTITY_PATH: &str = "/rows";

/// The component of [`ROWS_ENTITY_PATH`] with the index of each row.
pub const ROWS_INDEX_COMPONENT: &str = "row_index";

/// The values of a column of [`RowsColumns`] could not be built.
#[derive(thiserror::Error, Debug)]
enum ColumnValuesError {
    #[error("Failed to build the values of a column: {0}")]
    Arrow(#[from] ArrowError),

    #[error("Column {column:?} has values of more than one type: {datatypes}")]
    MixedDatatypes { column: String, datatypes: String },

    #[error("Column {column:?} is a dictionary, which is not supported: {datatype}")]
    Dictionary { column: String, datatype: DataType },

    #[error("Column {column:?} has cells without a single value, and values of type {datatype}")]
    UnsupportedValues { column: String, datatype: DataType },
}

/// A column of the query result.
#[derive(Clone, Debug)]
pub struct QueryColumn {
    /// The physical name, which column sources use.
    pub name: ColumnName,

    /// The index of the column in every batch of the query result.
    pub index: usize,
}

/// The chunk of a rows recording with `num_rows` rows.
///
/// A rows recording has one entity, [`ROWS_ENTITY_PATH`], with one instance per row of a table.
/// The entity has a single static component, [`ROWS_INDEX_COMPONENT`], with the values `0..n`
/// for `n` rows.
/// So the recording only depends on the number of rows, and a new chunk replaces the rows of
/// the previous one.
/// The columns of the table are read through [`RowsColumns`], and instance `i` of the entity is
/// row `i` of the query result.
pub fn rows_chunk(num_rows: usize) -> Result<Chunk, ChunkError> {
    re_tracing::profile_function!();

    let index = UInt64Array::from_iter_values(0..num_rows as u64);
    Chunk::builder(EntityPath::from(ROWS_ENTITY_PATH))
        .with_row(
            RowId::new(),
            TimePoint::STATIC,
            [(
                ComponentDescriptor::partial(ROWS_INDEX_COMPONENT),
                Arc::new(index) as ArrayRef,
            )],
        )
        .build()
}

/// The number of rows of a rows recording, or `None` if it has no rows chunk.
pub fn rows_recording_num_rows(recording: &EntityDb) -> Option<usize> {
    let component = ComponentDescriptor::partial(ROWS_INDEX_COMPONENT).component;
    let engine = recording.storage_engine();
    let results = engine.cache().latest_at(
        re_chunk_store::ChunkTrackingMode::Ignore,
        &re_chunk_store::LatestAtQuery::latest(re_log_types::TimelineName::log_time()),
        &EntityPath::from(ROWS_ENTITY_PATH),
        [component],
    );
    match results.get(component) {
        re_entity_db::external::re_query::ComponentState::Loaded(unit) => {
            Some(unit.component_batch_raw(component)?.len())
        }
        re_entity_db::external::re_query::ComponentState::Absent
        | re_entity_db::external::re_query::ComponentState::NotLoaded => None,
    }
}

/// The columns of a query result, as read by column sources.
///
/// Each cell becomes one value.
/// A cell with exactly one value keeps it, and a cell with zero or several values is null.
/// Value `i` of every column is row `i` of the query result.
///
/// The columns hold references to the arrays of the batches and copy no data when they are
/// built.
/// The values of a column are built when they're first read, and kept after that.
/// [`Self::new`] keeps the values of a column of a previous [`RowsColumns`] when its arrays are
/// the same, compared by pointer and not by content.
pub struct RowsColumns {
    /// The number of rows of all batches.
    num_rows: usize,
    columns: HashMap<ColumnName, Arc<RowsColumn>>,
}

impl RowsColumns {
    /// Keeps the arrays of `columns` in `batches`.
    ///
    /// Takes the values of each column of `previous` that has the same arrays in every batch,
    /// with the same row id.
    /// For every other column, takes the values of each batch of `previous` that has the same
    /// array.
    pub fn new<'a>(
        batches: impl IntoIterator<Item = &'a RecordBatch>,
        columns: impl IntoIterator<Item = QueryColumn>,
        previous: Option<&Self>,
    ) -> Self {
        re_tracing::profile_function!();

        let batches = batches.into_iter().collect_vec();
        let num_rows = batches.iter().map(|batch| batch.num_rows()).sum();
        let previous = previous.map(|previous| &previous.columns);
        let mut by_name: HashMap<ColumnName, Arc<RowsColumn>> = HashMap::default();
        // The first of several columns with the same name is kept.
        for QueryColumn { name, index } in columns {
            by_name.entry(name).or_insert_with_key(|name| {
                let previous = previous.and_then(|previous| previous.get(name));
                RowsColumn::new(&batches, index, previous)
            });
        }
        Self {
            num_rows,
            columns: by_name,
        }
    }

    /// The number of rows of all batches.
    pub fn num_rows(&self) -> usize {
        self.num_rows
    }

    /// The size of the values built so far, shared with other owners by an even split.
    ///
    /// Leaves out the arrays of the batches.
    pub fn built_values_size_bytes(&self) -> u64 {
        self.columns
            .values()
            .map(|column| {
                let values = column.values.get().and_then(|values| values.as_ref().ok());
                let batch_values = column
                    .batches
                    .iter()
                    .filter_map(|batch| batch.single_values.get()?.as_ref().ok()?.as_ref());
                std::iter::chain(values.map(|values| &values.values), batch_values)
                    .map(|values| values.total_size_bytes())
                    .sum::<u64>()
            })
            .sum()
    }
}

impl TableColumns for RowsColumns {
    fn column(
        &self,
        name: &ColumnName,
    ) -> Option<Result<ColumnValues, Arc<dyn std::error::Error + Send + Sync>>> {
        let column = self.columns.get(name)?;
        Some(
            column
                .values
                .get_or_init(|| {
                    column
                        .build_values(name, self.num_rows)
                        .map_err(|err| err as Arc<dyn std::error::Error + Send + Sync>)
                })
                .clone(),
        )
    }
}

/// One column of a query result.
struct RowsColumn {
    /// The column in each batch of the query result.
    batches: Vec<Arc<BatchColumn>>,

    /// One value for each row of all batches, in order.
    ///
    /// Built when the column is first read, and kept after that.
    values: OnceLock<Result<ColumnValues, Arc<dyn std::error::Error + Send + Sync>>>,
}

impl RowsColumn {
    /// The column at `index` of every batch in `batches`, where `index` is the position of the
    /// column in each batch.
    ///
    /// Returns `previous` when it has the same array in every batch.
    /// Otherwise takes each batch of `previous` that has the same array.
    /// Arrays are compared by pointer, not by content.
    fn new(batches: &[&RecordBatch], index: usize, previous: Option<&Arc<Self>>) -> Arc<Self> {
        let previous_batches = previous.map_or(&[][..], |previous| previous.batches.as_slice());
        let batches = batches
            .iter()
            .enumerate()
            .map(|(batch_index, batch)| {
                let array = batch.columns().get(index);
                if let Some(previous) = previous_batches.get(batch_index)
                    && previous.has_array(array, batch.num_rows())
                {
                    Arc::clone(previous)
                } else {
                    Arc::new(BatchColumn {
                        array: array.cloned(),
                        num_rows: batch.num_rows(),
                        single_values: OnceLock::new(),
                    })
                }
            })
            .collect_vec();

        if let Some(previous) = previous
            && previous.batches.len() == batches.len()
            && std::iter::zip(&previous.batches, &batches)
                .all(|(previous, batch)| Arc::ptr_eq(previous, batch))
        {
            return Arc::clone(previous);
        }
        Arc::new(Self {
            batches,
            values: OnceLock::new(),
        })
    }

    /// One value for each of the `num_rows` rows of the column `name`, in batch order, with a
    /// new row id.
    ///
    /// The values are all null if no batch has a value in the column.
    /// The values of a single batch are shared.
    fn build_values(
        &self,
        name: &ColumnName,
        num_rows: usize,
    ) -> Result<ColumnValues, Arc<ColumnValuesError>> {
        re_tracing::profile_function!();

        let batch_values: Vec<Option<ArrayRef>> = self
            .batches
            .iter()
            .map(|batch| batch.single_values(name))
            .try_collect()?;

        let datatypes = batch_values
            .iter()
            .flatten()
            .map(|values| values.data_type())
            .unique()
            .collect_vec();
        let values = match datatypes.as_slice() {
            [] => new_null_array(&DataType::Null, num_rows),
            [datatype] => {
                if let [Some(values)] = batch_values.as_slice() {
                    Arc::clone(values)
                } else {
                    let batch_values = std::iter::zip(&self.batches, &batch_values)
                        .map(|(batch, values)| match values {
                            Some(values) => Arc::clone(values),
                            None => new_null_array(datatype, batch.num_rows),
                        })
                        .collect_vec();
                    let batch_values = batch_values.iter().map(|values| &**values).collect_vec();
                    concat_arrays(&batch_values).map_err(ColumnValuesError::from)?
                }
            }
            _ => {
                return Err(Arc::new(ColumnValuesError::MixedDatatypes {
                    column: name.as_str().to_owned(),
                    datatypes: datatypes.iter().join(", "),
                }));
            }
        };
        Ok(ColumnValues {
            row_id: RowId::new(),
            values,
        })
    }
}

/// One column of one [`RecordBatch`] of a query result.
///
/// Keeps the array, so that its values are only pulled out when the column is first read.
/// Pulling them out copies data when the cells are lists that don't hold one value each, one
/// after another.
struct BatchColumn {
    /// `None` when the batch lacks the column.
    array: Option<ArrayRef>,

    /// The number of rows of the batch.
    num_rows: usize,

    /// One value for each row of the batch, or `None` when the batch has no value in the column.
    ///
    /// Built when the column is first read, and kept after that.
    single_values: OnceLock<Result<Option<ArrayRef>, Arc<ColumnValuesError>>>,
}

impl BatchColumn {
    /// Whether this holds `array` and belongs to a batch with `num_rows` rows.
    fn has_array(&self, array: Option<&ArrayRef>, num_rows: usize) -> bool {
        self.num_rows == num_rows
            && match (&self.array, array) {
                (Some(previous), Some(array)) => Arc::ptr_eq(previous, array),
                (None, None) => true,
                (Some(_), None) | (None, Some(_)) => false,
            }
    }

    /// One value for each row of the batch, where `name` is the column.
    ///
    /// Returns `None` if the batch has no value in the column.
    fn single_values(&self, name: &ColumnName) -> Result<Option<ArrayRef>, Arc<ColumnValuesError>> {
        self.single_values
            .get_or_init(|| match &self.array {
                Some(array) => single_values(name, array).map_err(Arc::new),
                None => Ok(None),
            })
            .clone()
    }
}

/// One value for each row of `array`, which is the column `name` in one batch.
///
/// A cell with exactly one value keeps it, and a cell with zero or several values is null.
/// Value `i` has to belong to row `i`, so each cell gives exactly one value.
/// For example, the cells `[[0.5], [], [1.0, 2.0], null]` give `[0.5, null, null, null]`.
/// Joining the lists would give `[0.5, 1.0, 2.0]`, and row 1 would get the value of row 2.
/// Visualizers can read a null value as zero instead of the default value.
/// For example, a null radius draws no point, and a null position draws no point either.
/// Returns `None` for a column of type `Null`, and an error for a dictionary column.
/// A column without lists, and a column of lists with one value each, share the buffers of
/// `array`.
fn single_values(
    name: &ColumnName,
    array: &ArrayRef,
) -> Result<Option<ArrayRef>, ColumnValuesError> {
    if let Some(list) = array.downcast_array_ref::<ListArray>() {
        let value_index: Int32Array = (0..list.len())
            .map(|row| single_value_index(list, row))
            .collect();

        // Lists with one value each, one after another, are shared as is.
        if value_index.null_count() == 0
            && let Some(first) = list.value_offsets().first()
        {
            return Ok(Some(list.values().slice(*first as usize, list.len())));
        }

        return Ok(Some(take_values(name, list.values(), &value_index)?));
    }

    match array.data_type() {
        DataType::Null => Ok(None),

        DataType::Dictionary(_, _) => Err(ColumnValuesError::Dictionary {
            column: name.as_str().to_owned(),
            datatype: array.data_type().clone(),
        }),

        _ => Ok(Some(Arc::clone(array))),
    }
}

/// The value of `values` at each index in `value_index`, and null where the index is null.
///
/// Dense unions and run-end encoded values have no null to give, so a null index is an error
/// for them.
fn take_values(
    name: &ColumnName,
    values: &ArrayRef,
    value_index: &Int32Array,
) -> Result<ArrayRef, ColumnValuesError> {
    if value_index.null_count() > 0
        && matches!(
            values.data_type(),
            DataType::Union(_, UnionMode::Dense) | DataType::RunEndEncoded(_, _)
        )
    {
        return Err(ColumnValuesError::UnsupportedValues {
            column: name.as_str().to_owned(),
            datatype: values.data_type().clone(),
        });
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the index array has nulls, which `re_arrow_util::take_array` asserts against"
    )]
    Ok(arrow::compute::take(values, value_index, None)?)
}

/// The index into `list.values()` of the value at `row`, if that list has exactly one value.
fn single_value_index(list: &ListArray, row: usize) -> Option<i32> {
    let &[start, end] = list.value_offsets().get(row..row + 2)? else {
        return None;
    };
    (list.is_valid(row) && end == start + 1).then_some(start)
}

#[cfg(test)]
mod tests {
    use arrow::array::{Int64Array, StringArray};
    use arrow::datatypes::{Field, Int64Type, Schema};
    use re_log_types::{StoreId, StoreKind};

    use super::*;

    fn batch(columns: Vec<(&str, ArrayRef)>) -> RecordBatch {
        let schema = Schema::new_with_metadata(
            columns
                .iter()
                .map(|(name, array)| Field::new(*name, array.data_type().clone(), true))
                .collect_vec(),
            Default::default(),
        );
        let num_rows = columns.first().map_or(0, |(_, array)| array.len());
        RecordBatch::try_new_with_options(
            Arc::new(schema),
            columns.into_iter().map(|(_, array)| array).collect(),
            &arrow::array::RecordBatchOptions::new().with_row_count(Some(num_rows)),
        )
        .unwrap()
    }

    /// The columns of `batches`, all of them.
    fn rows_columns(batches: &[RecordBatch]) -> RowsColumns {
        rows_columns_from(batches, None)
    }

    fn rows_columns_from(batches: &[RecordBatch], previous: Option<&RowsColumns>) -> RowsColumns {
        let columns = batches
            .first()
            .map(|batch| {
                batch
                    .schema()
                    .fields()
                    .iter()
                    .enumerate()
                    .map(|(index, field)| QueryColumn {
                        name: field.name().as_str().into(),
                        index,
                    })
                    .collect_vec()
            })
            .unwrap_or_default();
        RowsColumns::new(batches, columns, previous)
    }

    /// A rows recording with the chunk of `num_rows` rows.
    fn recording(num_rows: usize) -> EntityDb {
        let mut recording = EntityDb::new(StoreId::random(StoreKind::Recording, "test"));
        recording
            .add_chunk(&Arc::new(rows_chunk(num_rows).unwrap()))
            .unwrap();
        recording
    }

    /// The values of the column `name`.
    fn column(columns: &RowsColumns, name: &str) -> Option<Result<ArrayRef, String>> {
        Some(
            columns
                .column(&ColumnName::from(name))?
                .map(|column| column.values)
                .map_err(|err| err.to_string()),
        )
    }

    /// Every column of two batches gives one value per row of all batches.
    #[test]
    fn columns_have_one_value_per_row() {
        let columns = rows_columns(&[
            batch(vec![
                ("x", Arc::new(Int64Array::from(vec![1, 2]))),
                ("name", Arc::new(StringArray::from(vec!["a", "b"]))),
            ]),
            batch(vec![
                ("x", Arc::new(Int64Array::from(vec![3]))),
                ("name", Arc::new(StringArray::from(vec!["c"]))),
            ]),
        ]);
        assert_eq!(columns.num_rows(), 3);

        let x = column(&columns, "x").unwrap().unwrap();
        assert_eq!(
            x.downcast_array_ref::<Int64Array>().unwrap(),
            &Int64Array::from(vec![1, 2, 3])
        );
        let names = column(&columns, "name").unwrap().unwrap();
        assert_eq!(
            names.downcast_array_ref::<StringArray>().unwrap(),
            &StringArray::from(vec!["a", "b", "c"])
        );
        assert!(column(&columns, "missing").is_none());
    }

    /// A column with a list per row keeps the value of a cell with one value.
    /// A cell with no value or with two values becomes null.
    /// A column where every cell is null gives only nulls, including a column of type `Null`.
    #[test]
    fn list_cells_reduce_to_one_value() {
        let score = arrow::array::ListArray::from_iter_primitive::<Int64Type, _, _>(vec![
            Some(vec![Some(5)]),
            Some(vec![]),
            Some(vec![Some(6), Some(7)]),
        ]);
        let empty = arrow::array::ListArray::from_iter_primitive::<Int64Type, _, _>(vec![
            Some(vec![]),
            None,
            Some(vec![]),
        ]);
        let columns = rows_columns(&[batch(vec![
            ("score", Arc::new(score)),
            ("empty", Arc::new(empty)),
            ("nothing", Arc::new(arrow::array::NullArray::new(3))),
        ])]);

        let score = column(&columns, "score").unwrap().unwrap();
        assert_eq!(
            score.downcast_array_ref::<Int64Array>().unwrap(),
            &Int64Array::from(vec![Some(5), None, None])
        );
        for name in ["empty", "nothing"] {
            let values = column(&columns, name).unwrap().unwrap();
            assert_eq!(values.len(), 3);
            assert_eq!(values.logical_null_count(), 3);
        }
    }

    /// The values of a single batch whose cells hold one value each share the buffers of the
    /// batch, both for a plain column and for a list column.
    #[test]
    fn single_batch_values_are_shared() {
        let plain = Int64Array::from(vec![Some(1), None, Some(3)]);
        let list = arrow::array::ListArray::from_iter_primitive::<Int64Type, _, _>(vec![
            Some(vec![Some(4)]),
            Some(vec![Some(5)]),
            Some(vec![Some(6)]),
        ]);
        let list_values = list.values().clone();
        let columns = rows_columns(&[batch(vec![
            ("plain", Arc::new(plain.clone())),
            ("list", Arc::new(list)),
        ])]);

        let shares_buffer = |values: &ArrayRef, original: &ArrayRef| {
            values.to_data().buffers()[0].as_ptr() == original.to_data().buffers()[0].as_ptr()
        };
        let plain_values = column(&columns, "plain").unwrap().unwrap();
        assert_eq!(
            plain_values.downcast_array_ref::<Int64Array>().unwrap(),
            &plain
        );
        assert!(shares_buffer(&plain_values, &(Arc::new(plain) as ArrayRef)));
        let values = column(&columns, "list").unwrap().unwrap();
        assert!(shares_buffer(&values, &list_values));
    }

    /// Reading a column twice gives the same values, with the same row id.
    #[test]
    fn column_values_are_kept() {
        let columns = rows_columns(&[batch(vec![("x", Arc::new(Int64Array::from(vec![1])))])]);
        let first = columns.column(&"x".into()).unwrap().unwrap();
        let second = columns.column(&"x".into()).unwrap().unwrap();
        assert_eq!(first.row_id, second.row_id);
        assert!(Arc::ptr_eq(&first.values, &second.values));
    }

    /// New columns keep the values of the columns whose arrays did not change.
    #[test]
    fn unchanged_columns_are_kept() {
        let x: ArrayRef = Arc::new(Int64Array::from(vec![1, 2]));
        let columns = rows_columns(&[batch(vec![
            ("x", Arc::clone(&x)),
            ("y", Arc::new(Int64Array::from(vec![3, 4]))),
        ])]);
        let read =
            |columns: &RowsColumns, name: &str| columns.column(&name.into()).unwrap().unwrap();
        let (x_before, y_before) = (read(&columns, "x"), read(&columns, "y"));

        let edited = rows_columns_from(
            &[batch(vec![
                ("x", Arc::clone(&x)),
                ("y", Arc::new(Int64Array::from(vec![3, 5]))),
            ])],
            Some(&columns),
        );
        assert_eq!(read(&edited, "x").row_id, x_before.row_id);
        assert_ne!(read(&edited, "y").row_id, y_before.row_id);

        let appended = rows_columns_from(
            &[
                batch(vec![("x", Arc::clone(&x))]),
                batch(vec![("x", Arc::new(Int64Array::from(vec![6])))]),
            ],
            Some(&edited),
        );
        assert_ne!(read(&appended, "x").row_id, x_before.row_id);
    }

    /// New columns with one more batch keep the values of the earlier batch of a column
    /// that was read, and gives the values of both batches.
    #[test]
    fn appended_batch_keeps_earlier_batch_values() {
        let lists = |cells| -> ArrayRef {
            Arc::new(ListArray::from_iter_primitive::<Int64Type, _, _>(cells))
        };
        let first = batch(vec![(
            "x",
            lists(vec![Some(vec![Some(1)]), Some(vec![Some(2), Some(3)])]),
        )]);
        let columns = rows_columns(std::slice::from_ref(&first));
        column(&columns, "x").unwrap().unwrap();

        let second = batch(vec![("x", lists(vec![Some(vec![Some(4)])]))]);
        let appended = rows_columns_from(&[first, second], Some(&columns));

        let first_batch_values = |columns: &RowsColumns| {
            let batch_column = &columns.columns[&"x".into()].batches[0];
            batch_column.single_values.get().cloned()?.unwrap()
        };
        assert!(Arc::ptr_eq(
            &first_batch_values(&columns).unwrap(),
            &first_batch_values(&appended).unwrap()
        ));
        let x = column(&appended, "x").unwrap().unwrap();
        assert_eq!(
            x.downcast_array_ref::<Int64Array>().unwrap(),
            &Int64Array::from(vec![Some(1), None, Some(4)])
        );
    }

    /// A dictionary column gives an error.
    #[test]
    fn dictionary_columns_are_errors() {
        let strings: arrow::array::Int32DictionaryArray = vec!["a", "b"].into_iter().collect();
        let columns = rows_columns(&[batch(vec![("strings", Arc::new(strings))])]);

        let err = column(&columns, "strings").unwrap().unwrap_err();
        assert!(err.contains("dictionary"), "{err}");
    }

    /// A query result without batches gives no rows, and a rows entity with no instances.
    #[test]
    fn query_result_without_batches_has_no_rows() {
        let columns = RowsColumns::new(
            [],
            [QueryColumn {
                name: "name".into(),
                index: 0,
            }],
            None,
        );
        assert_eq!(columns.num_rows(), 0);
        assert_eq!(column(&columns, "name").unwrap().unwrap().len(), 0);

        assert_eq!(rows_recording_num_rows(&recording(0)), Some(0));
    }
}
