use std::mem;
use std::sync::Arc;

use ahash::HashMap;
use arrow::datatypes::{DataType, SchemaRef};
use arrow::error::ArrowError;
use crossbeam::channel::{Receiver, TryRecvError};
use datafusion::common::{DFSchema, DataFusionError, SchemaError, TableReference};
use datafusion::execution::SendableRecordBatchStream;
use datafusion::execution::SessionState;
use datafusion::functions::expr_fn::concat;
use datafusion::logical_expr::{
    EmptyRelation, Expr, LogicalPlan, LogicalPlanBuilder, binary_expr, col as datafusion_col, lit,
};
use datafusion::prelude::DataFrame;
use datafusion::prelude::{SessionContext, cast, encode};
use datafusion::sql::sqlparser::parser::ParserError;
use futures::{StreamExt as _, TryStreamExt as _};
use re_async::AsyncRuntimeHandle;
use re_log::{error, warn};
use re_log_types::Timestamp;
use re_mutex::Mutex;
use re_quota_channel::send_crossbeam;
use re_sdk_types::blueprint::components::ColumnName;
use re_sorbet::{BatchType, SorbetBatch, SorbetSchema};

use crate::cards_view::CellChangeEvent;
use crate::column_sorting::SortBy;
use crate::filters::filter_expression;
use crate::table_selection::TableSelectionState;

/// Information required to generate a segment link column.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SegmentLinksSpec {
    /// Name of the column to generate.
    pub column_name: ColumnName,

    /// Name of the existing column containing the segment id.
    pub segment_id_column_name: ColumnName,

    /// Origin to use for the links.
    pub origin: re_uri::Origin,

    /// The id of the dataset to use for the links.
    pub dataset_id: re_log_types::EntryId,
}

/// Information required to generate an entry link column.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntryLinksSpec {
    /// Name of the column to generate.
    pub column_name: ColumnName,

    /// Name of the existing column containing the entry id.
    pub entry_id_column_name: ColumnName,

    /// Origin to use for the links.
    pub origin: re_uri::Origin,
}

/// Make sure we escape column names correctly for datafusion.
///
/// Background: even when round-tripping column names from the very schema that datafusion returns,
/// it can happen that column names have the "wrong" case and must be escaped. See this issue:
/// <https://github.com/apache/datafusion/issues/15922>
///
/// This function is named such as to replace the datafusion's `col` function, so we do the right
/// thing even if we forget about it.
fn col(name: &str) -> datafusion::logical_expr::Expr {
    datafusion_col(format!("{name:?}"))
}

/// The subset of `TableBlueprint` that is actually handled by datafusion.
///
/// In general, there are aspects of a table blueprint that are handled by the UI in an immediate
/// mode fashion (e.g. is a column visible?), and other aspects that are handled by datafusion (e.g.
/// sorting). This struct is for the latter.
#[derive(Debug, Clone, Eq, PartialEq, Default)]
pub struct DataFusionQueryData {
    pub sort_by: Option<SortBy>,
    pub segment_links: Option<SegmentLinksSpec>,
    pub entry_links: Option<EntryLinksSpec>,
    pub prefilter: Option<datafusion::prelude::Expr>,

    /// SQL expressions from the table blueprint that select the shown rows.
    pub filters: Vec<String>,
}

/// Result of the async datafusion query process.
#[derive(Debug, Clone)]
pub struct DataFusionQueryResult {
    /// The record batches to display.
    sorbet_batches: WithGeneration<Vec<SorbetBatch>>,

    /// Identifies the query this result comes from.
    query_generation: Generation,

    /// The schemas of the record batches, and the filters and sort that the query left out.
    pub schema: QuerySchema,

    pub finished: bool,
}

/// Identifies one version of a value.
///
/// Two equal generations mean the value did not change between them.
/// Generations come from a counter shared by the whole process, so a generation never repeats,
/// also not across different values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Generation(u64);

impl Generation {
    /// A generation that no earlier value had.
    fn next() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// A value with a [`Generation`] that changes on each mutable access.
#[derive(Debug, Clone)]
struct WithGeneration<T> {
    value: T,
    generation: Generation,
}

impl<T> WithGeneration<T> {
    fn new(value: T) -> Self {
        Self {
            value,
            generation: Generation::next(),
        }
    }

    fn get(&self) -> &T {
        &self.value
    }

    /// Changes the generation, also when the caller does not change the value.
    fn get_mut(&mut self) -> &mut T {
        self.generation = Generation::next();
        &mut self.value
    }

    fn generation(&self) -> Generation {
        self.generation
    }
}

/// Filter errors by the filter's SQL.
pub type FilterErrors = Arc<HashMap<String, String>>;

/// The message of a query or filter error, for showing in the UI.
///
/// Uses the message of the innermost error without the kind of error in front of it, and leaves
/// out lists of every column or candidate function.
pub fn query_error_message(err: &DataFusionError) -> String {
    let message = match err.find_root() {
        DataFusionError::SQL(parser_error, _) => sql_parser_error_message(parser_error),
        DataFusionError::Plan(message)
        | DataFusionError::Execution(message)
        | DataFusionError::NotImplemented(message) => message.clone(),
        DataFusionError::ArrowError(arrow_error, _) => match arrow_error.as_ref() {
            ArrowError::CastError(message)
            | ArrowError::ComputeError(message)
            | ArrowError::InvalidArgumentError(message) => message.clone(),
            arrow_error => arrow_error.to_string(),
        },
        DataFusionError::SchemaError(schema_error, _) => schema_error_message(schema_error),
        root => root.strip_backtrace(),
    };

    // Lists of candidate functions are on lines that start with a tab.
    message
        .lines()
        .filter(|line| !line.starts_with('\t'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A filter is a single line, so a location only needs the column.
fn sql_parser_error_message(err: &ParserError) -> String {
    let message = match err {
        ParserError::TokenizerError(message) | ParserError::ParserError(message) => message.clone(),
        ParserError::RecursionLimitExceeded => return "The filter is nested too deeply".to_owned(),
    };
    message
        .replacen("Expected: ", "Expected ", 1)
        .replace(", found: EOF", ", but the filter ended")
        .replace(", found: ", ", found ")
        .replace(" at Line: 1, Column: ", " at character ")
}

/// `SchemaError::FieldNotFound` lists every column of the table.
fn schema_error_message(err: &SchemaError) -> String {
    match err {
        SchemaError::FieldNotFound {
            field,
            valid_fields,
        } => {
            let name = &field.name;
            let similar = valid_fields
                .iter()
                .find(|column| column.name.eq_ignore_ascii_case(name));
            if let Some(similar) = similar {
                format!(
                    "No column named {name:?}. Column names are case sensitive, did you mean {:?}?",
                    similar.name
                )
            } else {
                format!("No column named {name:?}")
            }
        }
        SchemaError::AmbiguousReference { field } => {
            format!("Column name {:?} is ambiguous", field.name)
        }
        SchemaError::DuplicateQualifiedField { name, .. }
        | SchemaError::DuplicateUnqualifiedField { name } => {
            format!("Duplicate column {name:?}")
        }
    }
}

/// Plan a filter of the filter bar.
///
/// Type checks and constant folding of the filter run here, so a filter that fails them returns
/// an error of its own instead of failing the whole query.
fn plan_filter(
    session_state: &SessionState,
    dataframe: &DataFrame,
    sql: &str,
) -> Result<Expr, DataFusionError> {
    let expr = filter_expression(session_state, dataframe.schema(), sql)?;
    let plan = LogicalPlanBuilder::from(dataframe.logical_plan().clone())
        .filter(expr.clone())?
        .build()?;
    session_state.optimize(&plan)?;
    Ok(expr)
}

/// A filter that a table cannot run.
///
/// Its message is the one the filter bar shows for the filter.
#[derive(Debug, thiserror::Error)]
#[error("{}", query_error_message(.error))]
pub struct InvalidFilter {
    /// Why the filter could not be planned.
    ///
    /// Not a `#[source]`: the message already is this error, formatted for the filter bar.
    pub error: DataFusionError,
}

/// Check that `sql` is a filter that a table with `schema` can run.
pub fn check_filter(schema: SchemaRef, sql: &str) -> Result<(), InvalidFilter> {
    let plan = || -> Result<Expr, DataFusionError> {
        let mut session_state = SessionContext::new().state();
        set_filter_time_zone(&mut session_state);
        let plan = LogicalPlan::EmptyRelation(EmptyRelation {
            produce_one_row: false,
            schema: Arc::new(DFSchema::try_from(schema)?),
        });
        plan_filter(
            &session_state,
            &DataFrame::new(session_state.clone(), plan),
            sql,
        )
    };
    plan()
        .map(|_| ())
        .map_err(|err| InvalidFilter { error: err })
}

/// Relative timestamp filters, such as "today", use the session time zone. With a time zone,
/// `TIMESTAMPTZ` literals in filters compare as instants against columns of any time zone.
fn set_filter_time_zone(session_state: &mut SessionState) {
    let time_zone = jiff::tz::TimeZone::system()
        .iana_name()
        .unwrap_or("UTC")
        .to_owned();
    session_state.config_mut().options_mut().execution.time_zone = Some(time_zone);
}

impl DataFusionQueryResult {
    fn new(schema: QuerySchema, sorbet_batches: Vec<SorbetBatch>) -> Self {
        Self {
            sorbet_batches: WithGeneration::new(sorbet_batches),
            query_generation: Generation::next(),
            schema,
            finished: false,
        }
    }

    /// The record batches to display.
    pub fn sorbet_batches(&self) -> &[SorbetBatch] {
        self.sorbet_batches.get()
    }

    /// The [`Generation`] of [`Self::sorbet_batches`].
    ///
    /// Changes on a new query and on cell edits.
    pub fn generation(&self) -> Generation {
        self.sorbet_batches.generation()
    }

    /// Changes on a new query, but not on new batches or cell edits.
    ///
    /// While it stays the same, a row index keeps pointing at the same row.
    pub fn query_generation(&self) -> Generation {
        self.query_generation
    }

    fn push_batch(&mut self, batch: SorbetBatch) {
        self.sorbet_batches.get_mut().push(batch);
    }

    /// Resolve a global row index to `(batch_index, row_offset_within_batch)`.
    fn find_row_indices(&self, global_row: u64) -> Option<(usize, usize)> {
        let mut remaining = global_row as usize;
        for (batch_idx, batch) in self.sorbet_batches.get().iter().enumerate() {
            let num_rows = batch.num_rows();
            if remaining < num_rows {
                return Some((batch_idx, remaining));
            }
            remaining -= num_rows;
        }
        None
    }

    /// Resolve a global row index to a batch reference and the row offset within that batch.
    pub fn find_row_batch(&self, global_row: u64) -> Option<(&SorbetBatch, usize)> {
        let (idx, offset) = self.find_row_indices(global_row)?;
        Some((&self.sorbet_batches.get()[idx], offset))
    }

    /// Mutable variant of [`Self::find_row_batch`].
    ///
    /// Changes [`Self::generation`] when the row exists.
    fn find_row_batch_mut(&mut self, global_row: u64) -> Option<(&mut SorbetBatch, usize)> {
        let (idx, offset) = self.find_row_indices(global_row)?;
        Some((&mut self.sorbet_batches.get_mut()[idx], offset))
    }
}

/// Query state and the context required to execute the corresponding datafusion query.
#[derive(Clone)]
struct DataFusionQuery {
    session_ctx: Arc<SessionContext>,
    table_ref: TableReference,

    query_data: DataFusionQueryData,
}

/// The stream of a query, with what the query left out.
struct QueryBatchStream {
    stream: SendableRecordBatchStream,

    /// The error of each filter that the query left out, by the filter's SQL.
    filter_errors: FilterErrors,

    /// The sort column, if the table has no column with that name.
    missing_sort_column: Option<ColumnName>,
}

impl DataFusionQuery {
    fn new(
        session_ctx: Arc<SessionContext>,
        table_ref: TableReference,
        query_data: DataFusionQueryData,
    ) -> Self {
        Self {
            session_ctx,
            table_ref,
            query_data,
        }
    }

    async fn batch_stream(self) -> Result<QueryBatchStream, DataFusionError> {
        let Self {
            session_ctx,
            table_ref,
            query_data,
        } = self;

        let (mut session_state, plan) = session_ctx.table(table_ref).await?.into_parts();
        set_filter_time_zone(&mut session_state);
        let mut dataframe = DataFrame::new(session_state.clone(), plan);

        let DataFusionQueryData {
            sort_by,
            segment_links,
            entry_links,
            prefilter,
            filters,
        } = query_data;

        //
        // Segment links
        //

        // Important: the needs to happen first, in case we sort/filter/etc. based on that
        // particular column.
        if let Some(segment_links) = segment_links {
            //TODO(ab): we should get this from `re_uri::DatasetDataUri` instead of hardcoding
            let uri = format!(
                "{}/dataset/{}/data?segment_id=",
                segment_links.origin, segment_links.dataset_id
            );

            dataframe = dataframe.with_column(
                &segment_links.column_name,
                concat(vec![lit(uri), col(&segment_links.segment_id_column_name)]),
            )?;
        }

        //
        // Entry links
        //

        if let Some(entry_links) = entry_links {
            let uri = format!("{}/entry/", entry_links.origin);

            let column = concat(vec![
                lit(uri),
                encode(
                    cast(col(&entry_links.entry_id_column_name), DataType::Binary),
                    lit("hex"),
                ),
            ]);
            dataframe = dataframe.with_column(&entry_links.column_name, column)?;
        }

        //
        // Prefilter
        //

        if let Some(prefilter) = prefilter {
            dataframe = dataframe.filter(prefilter)?;
        }

        //
        // Filters
        //

        let mut filter_errors = HashMap::default();
        let filter_exprs = filters
            .iter()
            .filter_map(
                |filter| match plan_filter(&session_state, &dataframe, filter) {
                    Ok(expr) => Some(expr),
                    Err(err) => {
                        filter_errors.insert(filter.clone(), query_error_message(&err));
                        None
                    }
                },
            )
            .collect();
        let filter_expr =
            balanced_binary_exprs(filter_exprs, datafusion::logical_expr::Operator::And);
        if let Some(filter_expr) = filter_expr {
            dataframe = dataframe.filter(filter_expr)?;
        }

        //
        // Sort
        //

        let mut missing_sort_column = None;
        if let Some(sort_by) = sort_by {
            if dataframe
                .schema()
                .has_column_with_unqualified_name(&sort_by.column_name)
            {
                let ascending = sort_by.direction.is_ascending();
                dataframe =
                    dataframe.sort(vec![col(&sort_by.column_name).sort(ascending, ascending)])?;
            } else {
                missing_sort_column = Some(sort_by.column_name.clone());
            }
        }

        //
        // Execute the query
        //

        let stream = dataframe.execute_stream().await?;

        Ok(QueryBatchStream {
            stream,
            filter_errors: Arc::new(filter_errors),
            missing_sort_column,
        })
    }

    /// Execute the query to produce the data to display.
    ///
    /// Note: the future returned by this function must be `'static`, so it takes `self`. Use
    /// `clone()` as required.
    fn execute_streaming(self, runtime: &AsyncRuntimeHandle) -> Receiver<QueryEvent> {
        let (tx, rx) = re_quota_channel::create_crossbeam_channel(1000);
        runtime.spawn_future(async move {
            match self.batch_stream().await {
                Err(err) => {
                    send_crossbeam(
                        &tx,
                        QueryEvent::Error(DataFusionQueryError {
                            error: err,
                            original_schema: None,
                            filter_errors: FilterErrors::default(),
                        }),
                    )
                    .ok();
                }
                Ok(QueryBatchStream {
                    stream,
                    filter_errors,
                    missing_sort_column,
                }) => {
                    let schema = stream.schema();

                    let mut sorbet_stream = stream.and_then(|s| {
                        std::future::ready(
                            SorbetBatch::try_from_record_batch(&s, BatchType::Dataframe)
                                .map_err(|err| DataFusionError::External(err.into())),
                        )
                    });

                    let mut sent_schemas = false;
                    let mut sent_error = false;

                    while let Some(frame) = sorbet_stream.next().await {
                        match frame {
                            Ok(batch) => {
                                let event = if sent_schemas {
                                    QueryEvent::Batch(batch)
                                } else {
                                    sent_schemas = true;
                                    QueryEvent::Schema {
                                        schema: QuerySchema {
                                            original_schema: Arc::clone(&schema),
                                            sorbet_schema: batch.sorbet_schema().clone(),
                                            filter_errors: Arc::clone(&filter_errors),
                                            missing_sort_column: missing_sort_column.clone(),
                                        },
                                        first_batch: Some(batch),
                                    }
                                };
                                if send_crossbeam(&tx, event).is_err() {
                                    return; // Receiver dropped, stop streaming
                                }
                            }
                            Err(err) => {
                                sent_error = true;
                                send_crossbeam(
                                    &tx,
                                    QueryEvent::Error(DataFusionQueryError {
                                        error: err,
                                        original_schema: Some(Arc::clone(&schema)),
                                        filter_errors: Arc::clone(&filter_errors),
                                    }),
                                )
                                .ok();
                            }
                        }
                    }

                    // We got no results, try to derive the sorbet schema from the raw arrow schema
                    if !sent_schemas && !sent_error {
                        let sorbet_schema = SorbetSchema::try_from_raw_arrow_schema(schema.clone());
                        match sorbet_schema {
                            Ok(sorbet_schema) => {
                                send_crossbeam(
                                    &tx,
                                    QueryEvent::Schema {
                                        schema: QuerySchema {
                                            original_schema: schema,
                                            sorbet_schema,
                                            filter_errors,
                                            missing_sort_column,
                                        },
                                        first_batch: None,
                                    },
                                )
                                .ok();
                            }
                            Err(err) => {
                                send_crossbeam(
                                    &tx,
                                    QueryEvent::Error(DataFusionQueryError {
                                        error: DataFusionError::External(err.into()),
                                        original_schema: Some(schema),
                                        filter_errors,
                                    }),
                                )
                                .ok();
                            }
                        }
                    }
                }
            }
        });
        rx
    }
}

/// A query that failed.
#[derive(Debug)]
pub struct DataFusionQueryError {
    pub error: DataFusionError,

    /// The arrow schema of the query, if the query failed after planning.
    pub original_schema: Option<SchemaRef>,

    /// The error of each filter that the query left out, by the filter's SQL.
    pub filter_errors: FilterErrors,
}

/// The schema of a query, sent together with its first batch.
#[derive(Debug, Clone)]
pub struct QuerySchema {
    /// The schema of the record batches.
    pub original_schema: SchemaRef,

    /// The migrated schema of the record batches (useful when the list of batches is empty).
    pub sorbet_schema: re_sorbet::SorbetSchema,

    /// The error of each filter that the query left out, by the filter's SQL.
    pub filter_errors: FilterErrors,

    /// The sort column, if the table has no column with that name.
    ///
    /// The query leaves out a sort on a missing column.
    pub missing_sort_column: Option<ColumnName>,
}

/// A event produced during the streaming execution of a datafusion query.
///
/// It's guaranteed that the first event is either [`QueryEvent::Schema`] or [`QueryEvent::Error`].
#[derive(Debug)]
pub enum QueryEvent {
    /// The schema of the query, with its first batch of rows if the query has any.
    ///
    /// The first batch travels with the schema so a receiver that polls between events never
    /// sees a query with rows as an empty table.
    Schema {
        schema: QuerySchema,
        first_batch: Option<SorbetBatch>,
    },

    /// A batch of rows after the first one.
    Batch(SorbetBatch),

    Error(DataFusionQueryError),
}

impl PartialEq for DataFusionQuery {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            session_ctx,
            table_ref,
            query_data,
        } = self;

        Arc::ptr_eq(session_ctx, &other.session_ctx)
            && table_ref == &other.table_ref
            && query_data == &other.query_data
    }
}

/// Helper struct to manage the datafusion async query and the resulting `SorbetBatch`.
#[derive(Clone)]
pub struct DataFusionAdapter {
    id: egui::Id,

    /// The query used to produce the dataframe.
    query: DataFusionQuery,

    // Used to have something to display while the new dataframe is being queried.
    pub last_query_results: Option<Result<DataFusionQueryResult, Arc<DataFusionQueryError>>>,

    // TODO(ab, lucasmerlin): this `Mutex` is only needed because of the `Clone` bound in egui
    // so we should clean that up if the bound is lifted.
    pub rx: Arc<Mutex<Receiver<QueryEvent>>>,

    pub results: Option<Result<DataFusionQueryResult, Arc<DataFusionQueryError>>>,

    pub queried_at: Timestamp,
}

impl DataFusionAdapter {
    pub fn clear_state(egui_ctx: &egui::Context, id: egui::Id) {
        egui_ctx.data_mut(|data| {
            data.remove::<Self>(id);
        });
    }

    /// Retrieve the state from egui's memory or create a new one if it doesn't exist.
    pub fn get(
        runtime: &AsyncRuntimeHandle,
        ui: &egui::Ui,
        session_ctx: &Arc<SessionContext>,
        table_ref: TableReference,
        id: egui::Id,
        initial_query_data: DataFusionQueryData,
    ) -> Self {
        let adapter = ui.data(|data| data.get_temp::<Self>(id));

        let mut adapter = adapter.unwrap_or_else(|| {
            let query =
                DataFusionQuery::new(Arc::clone(session_ctx), table_ref, initial_query_data);

            let rx = query.clone().execute_streaming(runtime);

            let table_state = Self {
                id,
                rx: Arc::new(Mutex::new(rx)),
                results: None,
                query,
                last_query_results: None,
                queried_at: Timestamp::now(),
            };

            ui.data_mut(|data| {
                data.insert_temp(id, table_state.clone());
            });

            table_state
        });

        {
            let rx = adapter.rx.lock();
            let mut changed = false;
            loop {
                match rx.try_recv() {
                    Ok(QueryEvent::Schema {
                        schema,
                        first_batch,
                    }) => {
                        if first_batch.is_some() {
                            adapter.last_query_results = None;
                        }
                        adapter.results = Some(Ok(DataFusionQueryResult::new(
                            schema,
                            first_batch.into_iter().collect(),
                        )));
                        changed = true;
                    }
                    Ok(QueryEvent::Batch(batch)) => match &mut adapter.results {
                        Some(Ok(data)) => {
                            data.push_batch(batch);
                            changed = true;

                            // We received some data, so stop showing any previous results.
                            adapter.last_query_results = None;
                        }
                        Some(Err(err)) => {
                            warn!("Received data after receiving an error: {}", err.error);
                        }
                        None => {
                            error!("Received data before receiving schema");
                        }
                    },
                    Ok(QueryEvent::Error(err)) => {
                        adapter.results = Some(Err(Arc::new(err)));
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => {
                        break;
                    }
                    Err(TryRecvError::Disconnected) => {
                        if let Some(Ok(data)) = &mut adapter.results {
                            data.finished = true;
                            changed = true;
                        }
                        break;
                    }
                }
            }

            if changed {
                ui.data_mut(|data| {
                    data.insert_temp(adapter.id, adapter.clone());
                });
            }
        }

        adapter
    }

    pub fn query_data(&self) -> &DataFusionQueryData {
        &self.query.query_data
    }

    /// Update the query and save the state to egui's memory.
    ///
    /// If the query has changed (e.g. because the ui mutated it), it is executed to produce a new
    /// dataframe.
    pub fn update_query(
        mut self,
        runtime: &AsyncRuntimeHandle,
        ui: &egui::Ui,
        new_query_data: DataFusionQueryData,
    ) {
        // retrigger a new datafusion query if required.
        if self.query.query_data != new_query_data {
            self.query.query_data = new_query_data;

            self.last_query_results = mem::take(&mut self.results);

            if let Some(Ok(results)) = &mut self.last_query_results {
                results.finished = true;
            }

            let rx = self.query.clone().execute_streaming(runtime);

            self.rx = Arc::new(Mutex::new(rx));

            TableSelectionState::clear(ui.ctx(), self.id);
        }

        ui.data_mut(|data| {
            data.insert_temp(self.id, self);
        });
    }

    /// Apply cell changes to the in-memory query results.
    ///
    /// Note that this only manipulates in-memory state.
    /// Sending this to wherever we got the data from has to happen separately.
    ///
    /// Each edited column must already exist in the Sorbet schema.
    /// Does nothing otherwise.
    pub fn apply_cell_changes(&mut self, ui: &egui::Ui, changes: &[CellChangeEvent]) {
        let Some(Ok(results)) = &mut self.results else {
            return;
        };

        update_columns(results, changes);

        ui.data_mut(|data| {
            data.insert_temp(self.id, self.clone());
        });
    }
}

/// Converts an edited value to a single cell of a column with the given datatype.
///
/// The edited value is the data of one cell as the component UI sees it,
/// so for list columns it is the list's values.
pub fn cell_from_edited_value(
    datatype: &DataType,
    edited: &arrow::array::ArrayRef,
) -> Result<arrow::array::ArrayRef, ArrowError> {
    match datatype {
        DataType::List(field) => {
            let values = arrow::compute::cast(edited, field.data_type())?;
            let offsets = arrow::buffer::OffsetBuffer::from_lengths([values.len()]);
            Ok(Arc::new(arrow::array::ListArray::try_new(
                Arc::clone(field),
                offsets,
                values,
                None,
            )?))
        }
        DataType::LargeList(field) => {
            let values = arrow::compute::cast(edited, field.data_type())?;
            let offsets = arrow::buffer::OffsetBuffer::from_lengths([values.len()]);
            Ok(Arc::new(arrow::array::LargeListArray::try_new(
                Arc::clone(field),
                offsets,
                values,
                None,
            )?))
        }
        datatype => {
            if edited.len() != 1 {
                return Err(ArrowError::InvalidArgumentError(format!(
                    "Expected one edited value for a {datatype} column, got {}",
                    edited.len()
                )));
            }
            arrow::compute::cast(edited, datatype)
        }
    }
}

/// Update existing columns with the given changes.
///
/// Since Arrow arrays are immutable, we must rebuild the entire column even for single-cell changes.
fn update_columns(results: &mut DataFusionQueryResult, changes: &[CellChangeEvent]) {
    for change in changes {
        let Some(col_idx) = results
            .schema
            .original_schema
            .fields()
            .iter()
            .position(|field| field.name() == change.physical_column.as_str())
        else {
            re_log::warn_once!(
                "Edited column {:?} is missing from the original schema",
                change.physical_column
            );
            continue;
        };
        let Some((batch, row_offset)) = results.find_row_batch_mut(change.row) else {
            continue;
        };

        let old_col = batch.column(col_idx);
        let new_col =
            cell_from_edited_value(old_col.data_type(), &change.new_value).and_then(|cell| {
                re_arrow_util::concat_arrays(&[
                    &old_col.slice(0, row_offset),
                    &cell,
                    &old_col.slice(row_offset + 1, old_col.len() - row_offset - 1),
                ])
            });
        let new_col = match new_col {
            Ok(new_col) => new_col,
            Err(err) => {
                re_log::warn_once!(
                    "Failed to apply edit to column {:?}: {err}",
                    change.physical_column
                );
                continue;
            }
        };

        if let Some(new_batch) = batch.with_replaced_column(col_idx, new_col) {
            *batch = new_batch;
        }
    }
}

/// Creates a _balanced_ chain of binary expressions.
fn balanced_binary_exprs(
    mut exprs: Vec<datafusion::logical_expr::Expr>,
    op: datafusion::logical_expr::Operator,
) -> Option<datafusion::logical_expr::Expr> {
    while exprs.len() > 1 {
        let mut exprs_next = Vec::with_capacity(exprs.len() / 2 + 1);
        let mut exprs_prev = exprs.into_iter();

        while let Some(left) = exprs_prev.next() {
            if let Some(right) = exprs_prev.next() {
                exprs_next.push(binary_expr(left, op, right));
            } else {
                exprs_next.push(left);
            }
        }

        exprs = exprs_next;
    }

    exprs.into_iter().next()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Int64Array, RecordBatch};
    use datafusion::prelude::SessionContext;
    use re_async::AsyncRuntimeHandle;
    use re_log_types::EntryId;

    use super::{
        DataFusionQuery, DataFusionQueryData, EntryLinksSpec, QueryBatchStream, QueryEvent,
        SegmentLinksSpec, check_filter,
    };
    use crate::column_sorting::SortBy;

    /// The query leaves out filters that fail to plan and returns their error by SQL.
    /// SQL that doesn't parse returns the parser message, and an unknown column returns a short
    /// message that names a column differing only in case.
    #[tokio::test]
    async fn invalid_filters_return_errors() {
        let session_ctx = Arc::new(SessionContext::new());
        let batch = RecordBatch::try_from_iter([
            ("a", Arc::new(Int64Array::from(vec![1, 2, 3])) as _),
            ("B", Arc::new(Int64Array::from(vec![1, 2, 3])) as _),
        ])
        .unwrap();
        session_ctx.register_batch("table", batch).unwrap();

        let valid = r#""a" > 1"#;
        let unknown_column = r#""missing" > 1"#;
        let wrong_case = "b > 1";
        let syntax_error = r#""a" >"#;

        let query = DataFusionQuery::new(
            session_ctx,
            "table".into(),
            DataFusionQueryData {
                filters: vec![
                    valid.to_owned(),
                    unknown_column.to_owned(),
                    wrong_case.to_owned(),
                    syntax_error.to_owned(),
                ],
                ..Default::default()
            },
        );
        let QueryBatchStream { filter_errors, .. } = query.batch_stream().await.unwrap();

        assert_eq!(filter_errors.len(), 3, "{filter_errors:?}");
        assert_eq!(
            filter_errors[unknown_column],
            r#"No column named "missing""#
        );
        assert_eq!(
            filter_errors[wrong_case],
            r#"No column named "b". Column names are case sensitive, did you mean "B"?"#
        );
        assert!(
            !filter_errors[syntax_error].contains("ParserError"),
            "{filter_errors:?}"
        );
    }

    /// Checking a filter against a schema alone gives the same result and message as running it
    /// in a query on a table with that schema.
    #[tokio::test]
    async fn check_filter_matches_the_query() {
        let session_ctx = Arc::new(SessionContext::new());
        let batch = RecordBatch::try_from_iter([
            ("a", Arc::new(Int64Array::from(vec![1, 2, 3])) as _),
            ("B", Arc::new(Int64Array::from(vec![1, 2, 3])) as _),
        ])
        .unwrap();
        let schema = batch.schema();
        session_ctx.register_batch("table", batch).unwrap();

        let filters = [
            r#""a" > 1"#,
            r#""missing" > 1"#,
            "b > 1",
            r#""a" >"#,
            r#""a" + 1"#,
            r#""a" > 'hello'"#,
            "sum(\"a\") > 1",
        ];
        let query = DataFusionQuery::new(
            session_ctx,
            "table".into(),
            DataFusionQueryData {
                filters: filters.map(str::to_owned).to_vec(),
                ..Default::default()
            },
        );
        let QueryBatchStream { filter_errors, .. } = query.batch_stream().await.unwrap();

        for filter in filters {
            assert_eq!(
                check_filter(Arc::clone(&schema), filter)
                    .err()
                    .map(|err| err.to_string())
                    .as_ref(),
                filter_errors.get(filter),
                "{filter}"
            );
        }
    }

    /// Filters that parse but fail type checks, constant folding or use aggregate functions are
    /// left out with an error of their own, and the query with the other filters still runs.
    #[tokio::test]
    async fn filters_that_fail_planning_return_errors() {
        let session_ctx = Arc::new(SessionContext::new());
        let batch =
            RecordBatch::try_from_iter([("a", Arc::new(Int64Array::from(vec![1, 2, 3])) as _)])
                .unwrap();
        session_ctx.register_batch("table", batch).unwrap();

        let errors = [
            (
                r#""a" + 1"#,
                "The filter produces Int64 values instead of true or false",
            ),
            (
                r#""a" > 'hello'"#,
                "Cannot cast string 'hello' to value of Int64 type",
            ),
            (
                r#""a" LIKE '%x%'"#,
                "There isn't a common type to coerce Int64 and Utf8 in LIKE expression",
            ),
            (
                r#"sum("a") > 1"#,
                "A filter can't use functions that combine rows, such as sum or count",
            ),
            (
                r#"abs("a", 1)"#,
                "Function 'abs' expects 1 arguments but received 2. No function matches the given name and argument types 'abs(Int64, Int64)'. You might need to add explicit type casts.",
            ),
            (r#"(("a" > 1)"#, "Expected ), but the filter ended"),
        ];

        let mut filters = vec![r#""a" > 1"#.to_owned()];
        filters.extend(errors.iter().map(|(filter, _)| (*filter).to_owned()));
        let query = DataFusionQuery::new(
            session_ctx,
            "table".into(),
            DataFusionQueryData {
                filters,
                ..Default::default()
            },
        );
        let QueryBatchStream {
            stream,
            filter_errors,
            ..
        } = query.batch_stream().await.unwrap();

        for (filter, error) in errors {
            assert_eq!(filter_errors.get(filter).map(String::as_str), Some(error));
        }
        let batches: Vec<RecordBatch> = futures::TryStreamExt::try_collect(stream).await.unwrap();
        let num_rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
        assert_eq!(num_rows, 2);
    }

    /// The query leaves out a sort on a column the table doesn't have and returns that column.
    /// A sort on a column the table has returns no column.
    #[tokio::test]
    async fn missing_sort_column_is_returned() {
        let session_ctx = Arc::new(SessionContext::new());
        let batch =
            RecordBatch::try_from_iter([("a", Arc::new(Int64Array::from(vec![3, 1, 2])) as _)])
                .unwrap();
        session_ctx.register_batch("table", batch).unwrap();

        let query = DataFusionQuery::new(
            Arc::clone(&session_ctx),
            "table".into(),
            DataFusionQueryData {
                sort_by: Some(SortBy::ascending("missing".into())),
                ..Default::default()
            },
        );
        let QueryBatchStream {
            stream,
            missing_sort_column,
            ..
        } = query.batch_stream().await.unwrap();
        assert_eq!(missing_sort_column, Some("missing".into()));
        let batches: Vec<RecordBatch> = futures::TryStreamExt::try_collect(stream).await.unwrap();
        let num_rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
        assert_eq!(num_rows, 3);

        let query = DataFusionQuery::new(
            session_ctx,
            "table".into(),
            DataFusionQueryData {
                sort_by: Some(SortBy::ascending("a".into())),
                ..Default::default()
            },
        );
        let QueryBatchStream {
            missing_sort_column,
            ..
        } = query.batch_stream().await.unwrap();
        assert_eq!(missing_sort_column, None);
    }

    /// A query with rows sends its schema and first batch as one event, and a query without rows
    /// sends its schema alone. A receiver that polls between events must never see a query with
    /// rows as an empty table.
    #[tokio::test(flavor = "multi_thread")]
    async fn first_event_carries_the_first_batch() {
        let session_ctx = Arc::new(SessionContext::new());
        let batch =
            RecordBatch::try_from_iter([("a", Arc::new(Int64Array::from(vec![1, 2, 3])) as _)])
                .unwrap();
        session_ctx.register_batch("table", batch).unwrap();
        let runtime = AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen().unwrap();

        let events = |filters: Vec<String>| {
            let query = DataFusionQuery::new(
                Arc::clone(&session_ctx),
                "table".into(),
                DataFusionQueryData {
                    filters,
                    ..Default::default()
                },
            );
            let rx = query.execute_streaming(&runtime);
            // The producer runs on this runtime, which may have a single worker.
            tokio::task::block_in_place(|| rx.iter().collect::<Vec<_>>())
        };

        let with_rows = events(vec![]);
        let [
            QueryEvent::Schema {
                first_batch: Some(first_batch),
                ..
            },
        ] = with_rows.as_slice()
        else {
            panic!("expected one schema event carrying the first batch, got {with_rows:?}");
        };
        assert_eq!(first_batch.num_rows(), 3);

        let without_rows = events(vec![r#""a" > 100"#.to_owned()]);
        assert!(
            matches!(
                without_rows.as_slice(),
                [QueryEvent::Schema {
                    first_batch: None,
                    ..
                }]
            ),
            "expected one schema event without a batch, got {without_rows:?}"
        );
    }

    /// The generated segment and entry link columns hold Rerun URIs, which the table shows as
    /// links.
    #[tokio::test]
    async fn link_columns_are_redap_uris() {
        use std::str::FromStr as _;

        use re_arrow_util::ArrowArrayDowncastRef as _;

        let session_ctx = Arc::new(SessionContext::new());
        let batch = RecordBatch::try_from_iter([
            (
                "segment_id",
                Arc::new(arrow::array::StringArray::from(vec!["a", "b"])) as _,
            ),
            (
                "entry_id",
                Arc::new(
                    arrow::array::FixedSizeBinaryArray::try_from_iter(
                        [EntryId::new(), EntryId::new()]
                            .into_iter()
                            .map(|id| id.id.as_bytes()),
                    )
                    .unwrap(),
                ) as _,
            ),
        ])
        .unwrap();
        session_ctx.register_batch("table", batch).unwrap();

        let origin: re_uri::Origin = "rerun+http://127.0.0.1:9876".parse().unwrap();
        let query = DataFusionQuery::new(
            session_ctx,
            "table".into(),
            DataFusionQueryData {
                segment_links: Some(SegmentLinksSpec {
                    column_name: "segment_link".into(),
                    segment_id_column_name: "segment_id".into(),
                    origin: origin.clone(),
                    dataset_id: EntryId::new(),
                }),
                entry_links: Some(EntryLinksSpec {
                    column_name: "entry_link".into(),
                    entry_id_column_name: "entry_id".into(),
                    origin,
                }),
                ..Default::default()
            },
        );
        let QueryBatchStream { stream, .. } = query.batch_stream().await.unwrap();
        let batches: Vec<RecordBatch> = futures::TryStreamExt::try_collect(stream).await.unwrap();

        for batch in &batches {
            for column in ["segment_link", "entry_link"] {
                let values = batch
                    .column_by_name(column)
                    .unwrap()
                    .downcast_array_ref::<arrow::array::StringArray>()
                    .unwrap();
                for value in values.iter().flatten() {
                    assert!(
                        re_uri::RedapUri::from_str(value).is_ok(),
                        "{column}: {value}"
                    );
                }
            }
        }
    }

    #[test]
    fn query_inputs_change_query_fingerprint() {
        let baseline = DataFusionQueryData::default();

        let mut changed = baseline.clone();
        changed.sort_by = Some(SortBy::ascending("sort".into()));
        assert_ne!(baseline, changed);

        let mut changed = baseline.clone();
        changed.prefilter = Some(datafusion::prelude::col("prefilter"));
        assert_ne!(baseline, changed);

        let mut changed = baseline.clone();
        changed
            .filters
            .push(r#""filter" ILIKE '%value%'"#.to_owned());
        assert_ne!(baseline, changed);

        let origin: re_uri::Origin = "rerun+http://127.0.0.1:9876".parse().unwrap();
        let mut changed = baseline.clone();
        changed.segment_links = Some(SegmentLinksSpec {
            column_name: "segment_link".into(),
            segment_id_column_name: "segment_id".into(),
            origin: origin.clone(),
            dataset_id: EntryId::new(),
        });
        assert_ne!(baseline, changed);

        let mut changed = baseline.clone();
        changed.entry_links = Some(EntryLinksSpec {
            column_name: "entry_link".into(),
            entry_id_column_name: "entry_id".into(),
            origin,
        });
        assert_ne!(baseline, changed);
    }
}
