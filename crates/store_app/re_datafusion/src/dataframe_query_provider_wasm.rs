use std::collections::BTreeMap;
use std::fmt::Debug;
use std::pin::Pin;
use std::sync::{Arc, atomic::AtomicBool};
use std::task::{Context, Poll, ready};

use crate::DataframeClientAPI;
use crate::dataframe_query_common::{
    ChunkSegments, IndexValuesMap, PlanSummary, group_chunk_infos_by_segment_id,
    schema_with_array_datatypes, segment_belongs_to_partition,
};
use arrow::array::{Array, RecordBatch, RecordBatchOptions, StringArray};
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use datafusion::common::plan_err;
use datafusion::config::ConfigOptions;
use datafusion::error::DataFusionError;
use re_redap_client::{ApiError, ApiResult};

use crate::IntoDfError as _;
use datafusion::execution::{RecordBatchStream, SendableRecordBatchStream, TaskContext};
use datafusion::physical_expr::Partitioning;
use datafusion::physical_plan::metrics::MetricsSet;

use crate::analytics::build_metrics_set_for_explain;
use datafusion::physical_plan::{DisplayAs, DisplayFormatType, ExecutionPlan, PlanProperties};
use futures_util::future::BoxFuture;
use futures_util::{Stream, StreamExt as _};
use re_dataframe::external::re_chunk_store::ChunkStore;
use re_dataframe::utils::align_record_batch_to_schema;
use re_dataframe::{
    ChunkStoreHandle, Index, QueryCache, QueryEngine, QueryExpression, QueryHandle, StorageEngine,
};
use re_log_types::{StoreId, StoreKind};
use re_protos::cloud::v1alpha1::FetchChunksRequest;
use re_protos::cloud::v1alpha1::ext::ScanSegmentTableDataframe;
use re_types_core::SegmentId;
use tonic::IntoRequest as _;

#[derive(Debug)]
pub(crate) struct SegmentStreamExec<T: DataframeClientAPI> {
    props: Arc<PlanProperties>,

    /// Describes the chunks per segment, derived from `chunk_info_batches`.
    /// We keep both around so that we only have to process once, but we may
    /// reuse multiple times in theory. We may also need to recompute if the
    /// user asks for a different target partition. These are generally not
    /// too large.
    chunk_info: Arc<BTreeMap<SegmentId, Vec<RecordBatch>>>,
    query_expression: QueryExpression,
    projected_schema: Arc<Schema>,
    target_partitions: usize,
    client: T,

    /// Pending query analytics — always present; the OTLP send on drop is
    /// gated internally by whether the per-process telemetry stack is active.
    pending_analytics: crate::PendingQueryAnalytics,

    /// Plan-time summary used by `DisplayAs::Verbose`.
    plan_summary: PlanSummary,

    /// Subscribers captured at plan-construction time (from `query_metrics()`).
    captured_collectors: Vec<crate::MetricsCollector>,

    /// Latched true the first time a snapshot is sent.
    snapshot_sent: Arc<AtomicBool>,
}

enum SegmentState {
    Idle,
    Fetching(BoxFuture<'static, ApiResult<(SegmentId, ChunkStoreHandle)>>),
    Reading {
        segment_id: SegmentId,
        query: Box<QueryHandle<StorageEngine>>,
    },
}

pub struct DataframeSegmentStream<T: DataframeClientAPI> {
    projected_schema: SchemaRef,
    client: T,

    /// The chunks to fetch for each segment.
    chunk_info: Arc<BTreeMap<SegmentId, Vec<RecordBatch>>>,
    state: SegmentState,
    query_expression: QueryExpression,
    remaining_segment_ids: Vec<SegmentId>,

    /// Pending query analytics — kept alive so the event fires on drop.
    pending_analytics: crate::PendingQueryAnalytics,

    /// Subscribers captured by the parent plan.
    captured_collectors: Vec<crate::MetricsCollector>,

    /// Shared latch — see `SegmentStreamExec::snapshot_sent`.
    snapshot_sent: Arc<AtomicBool>,
}

impl<T: DataframeClientAPI> DataframeSegmentStream<T> {
    async fn fetch_segment(
        mut client: T,
        chunk_info: Arc<BTreeMap<SegmentId, Vec<RecordBatch>>>,
        segment_id: SegmentId,
        pending_analytics: crate::PendingQueryAnalytics,
    ) -> ApiResult<(SegmentId, ChunkStoreHandle)> {
        let origin = client.origin().clone();
        let request_batches = chunk_info
            .get(&segment_id)
            .map(Vec::as_slice)
            .unwrap_or_default();

        let mut chunk_segments = ChunkSegments::default();
        let mut chunk_infos = Vec::with_capacity(request_batches.len());
        for batch in request_batches {
            let rows_to_fetch = chunk_segments.add_batch(batch).map_err(|err| {
                ApiError::internal_with_source(&origin, None, err, "reading the chunks to fetch")
            })?;
            if rows_to_fetch.num_rows() > 0 {
                chunk_infos.push((&rows_to_fetch).into());
            }
        }

        let fetch_chunks_request = FetchChunksRequest { chunk_infos };

        let mut req = fetch_chunks_request.into_request();
        req.set_timeout(re_redap_client::FETCH_CHUNKS_DEADLINE);
        let response = client
            .fetch_chunks(req)
            .await
            .map_err(|err| ApiError::tonic(&origin, err, "fetch_chunks"))?;

        let response_stream = re_redap_client::ApiResponseStream::from_tonic_response(
            origin.clone(),
            response,
            "/FetchChunks",
        );

        // Then we need to fully decode these chunks, i.e. both the transport layer (Protobuf)
        // and the app layer (Arrow).
        let decode_us = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut chunk_stream = re_redap_client::fetch_chunks_response_to_chunks(
            response_stream,
            re_redap_client::FetchedPayloads::Shared,
            Some(Arc::clone(&decode_us)),
        );

        // Note: using segment id as the store id, shouldn't really
        // matter since this is just a temporary store.
        let application_id = re_log_types::ApplicationId::new_or_unknown(segment_id.as_str());
        let store_id = StoreId::random(StoreKind::Recording, application_id);
        let store = ChunkStore::new_handle(store_id, Default::default());

        while let Some(chunks) = chunk_stream.next().await {
            let chunks = chunks?;

            let _span =
                tracing::trace_span!("fetch_chunks::batch_insert", num_chunks = chunks.len())
                    .entered();

            for (chunk, _segment_id) in chunk_segments.attribute(chunks) {
                store
                    .write()
                    .insert_chunk(&Arc::new(chunk))
                    .map_err(|err| {
                        ApiError::internal_with_source(
                            &origin,
                            None,
                            err,
                            "inserting chunk into in-memory store",
                        )
                    })?;
            }
        }

        pending_analytics.metrics().decode_time_us.fetch_add(
            decode_us.load(std::sync::atomic::Ordering::Relaxed),
            std::sync::atomic::Ordering::Relaxed,
        );

        Ok((segment_id, store))
    }
}

impl<T: DataframeClientAPI> DataframeSegmentStream<T> {
    /// Emit a `QuerySnapshot` to `query_metrics()` subscribers if this is the
    /// first time we've reached end-of-stream for this plan. Idempotent.
    fn maybe_emit_snapshot(&self) {
        if self.captured_collectors.is_empty() {
            return;
        }
        if self
            .snapshot_sent
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .is_err()
        {
            return;
        }
        let snapshot = crate::metrics_capture::build_query_snapshot(
            self.pending_analytics.metrics(),
            self.pending_analytics.total_duration(),
            self.pending_analytics.time_to_first_chunk(),
            self.pending_analytics.error_kind(),
            self.pending_analytics.direct_terminal_reason(),
        );
        crate::metrics_capture::push_snapshot(&self.captured_collectors, &snapshot);
    }
}

impl<T: DataframeClientAPI> Drop for DataframeSegmentStream<T> {
    fn drop(&mut self) {
        // Cover the cancelled-mid-flight case — `poll_next` may have returned
        // `None` first, in which case the CAS no-ops.
        self.maybe_emit_snapshot();
    }
}

impl<T: DataframeClientAPI> Stream for DataframeSegmentStream<T> {
    type Item = Result<RecordBatch, DataFusionError>;

    #[tracing::instrument(level = "info", skip_all)]
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        loop {
            match &mut this.state {
                SegmentState::Idle => {
                    let Some(segment_id) = this.remaining_segment_ids.pop() else {
                        this.maybe_emit_snapshot();
                        return Poll::Ready(None);
                    };
                    this.state = SegmentState::Fetching(Box::pin(Self::fetch_segment(
                        this.client.clone(),
                        Arc::clone(&this.chunk_info),
                        segment_id,
                        this.pending_analytics.clone(),
                    )));
                }

                SegmentState::Fetching(fetch) => {
                    let result = ready!(fetch.as_mut().poll(cx));
                    this.state = SegmentState::Idle;
                    let (segment_id, store) = result.map_err(|err| err.into_df_error())?;
                    let engine = QueryEngine::new(store.clone(), QueryCache::new_handle(store));
                    let query = engine.query(this.query_expression.clone());
                    if query.num_rows() > 0 {
                        this.state = SegmentState::Reading {
                            segment_id,
                            query: Box::new(query),
                        };
                    }
                }

                SegmentState::Reading { segment_id, query } => {
                    let Some(rb) = create_next_row(
                        this.client.origin(),
                        query,
                        segment_id,
                        &this.projected_schema,
                    )
                    .map_err(|err| err.into_df_error())?
                    else {
                        this.state = SegmentState::Idle;
                        continue;
                    };
                    // Payload delivered to the consumer — post-query,
                    // post-client-filter. Mirrors the native path.
                    let metrics = this.pending_analytics.metrics();
                    metrics
                        .delivered_rows
                        .fetch_add(rb.num_rows() as u64, std::sync::atomic::Ordering::Relaxed);
                    metrics.delivered_bytes.fetch_add(
                        rb.get_array_memory_size() as u64,
                        std::sync::atomic::Ordering::Relaxed,
                    );
                    return Poll::Ready(Some(Ok(rb)));
                }
            }
        }
    }
}

impl<T: DataframeClientAPI> RecordBatchStream for DataframeSegmentStream<T> {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.projected_schema)
    }
}

#[tracing::instrument(level = "info", skip_all)]
fn prepend_string_column_schema(schema: &Schema, column_name: &str) -> Schema {
    let mut fields = vec![Field::new(column_name, DataType::Utf8, false)];
    fields.extend(schema.fields().iter().map(|f| (**f).clone()));
    Schema::new_with_metadata(fields, schema.metadata.clone())
}

impl<T: DataframeClientAPI> SegmentStreamExec<T> {
    #[tracing::instrument(level = "info", skip_all)]
    pub fn try_new(
        table_schema: &SchemaRef,
        sort_index: Option<Index>,
        projection: Option<&Vec<usize>>,
        num_partitions: usize,
        chunk_info_batches: Option<RecordBatch>,
        // The wasm provider has no IO loop and no time-ordered emission, so nothing reads this.
        _starts_eligible: bool,
        query_expression: QueryExpression,
        _index_values: IndexValuesMap,
        client: T,
        _limit: Option<usize>,
        pending_analytics: crate::PendingQueryAnalytics,
        captured_collectors: Vec<crate::MetricsCollector>,
    ) -> datafusion::common::Result<Self> {
        let projected_schema = match projection {
            Some(p) => Arc::new(table_schema.project(p)?),
            None => Arc::clone(table_schema),
        };

        // Same claims as the native provider, including the projection guard:
        // claiming an ordering the output can't honor is silently wrong for
        // downstream sorted-mode operators.
        let props = crate::dataframe_query_common::segment_stream_plan_properties(
            &projected_schema,
            sort_index,
            num_partitions,
        )
        .into();

        let chunk_info = group_chunk_infos_by_segment_id(chunk_info_batches.as_slice())?;
        drop(chunk_info_batches);

        let plan_summary = PlanSummary::from_query_info(&pending_analytics.metrics().query_info);

        let snapshot_sent = Arc::new(AtomicBool::new(false));

        Ok(Self {
            props,
            chunk_info,
            query_expression,
            projected_schema,
            target_partitions: num_partitions,
            client,
            pending_analytics,
            plan_summary,
            captured_collectors,
            snapshot_sent,
        })
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn create_next_row(
    origin: &re_uri::Origin,
    query_handle: &mut QueryHandle<StorageEngine>,
    segment_id: &SegmentId,
    target_schema: &Arc<Schema>,
) -> ApiResult<Option<RecordBatch>> {
    let query_schema = Arc::clone(query_handle.schema());
    let num_fields = query_schema.fields.len();

    let Some(next_row) = query_handle.next_row() else {
        return Ok(None);
    };

    if next_row.is_empty() {
        // Should not happen
        return Ok(None);
    }
    if num_fields != next_row.len() {
        return Err(ApiError::internal(
            origin,
            "Unexpected number of columns returned from query",
        ));
    }

    let num_rows = next_row[0].len();
    let sid_array =
        Arc::new(StringArray::from(vec![segment_id.to_string(); num_rows])) as Arc<dyn Array>;

    let mut arrays = Vec::with_capacity(num_fields + 1);
    arrays.push(sid_array);
    arrays.extend(next_row);

    let batch_schema = Arc::new(schema_with_array_datatypes(
        &prepend_string_column_schema(
            &query_schema,
            ScanSegmentTableDataframe::COLUMN_RERUN_SEGMENT_ID_NAME,
        ),
        &arrays,
    ));

    let batch = RecordBatch::try_new_with_options(
        batch_schema,
        arrays,
        &RecordBatchOptions::default().with_row_count(Some(num_rows)),
    )
    .map_err(|err| {
        ApiError::deserialization_with_source(
            origin,
            None,
            err,
            "building output record batch from chunk-store rows",
        )
    })?;

    let output_batch = align_record_batch_to_schema(&batch, target_schema).map_err(|err| {
        ApiError::deserialization_with_source(origin, None, err, "DataFusion schema mismatch error")
    })?;

    Ok(Some(output_batch))
}

impl<T: DataframeClientAPI> ExecutionPlan for SegmentStreamExec<T> {
    fn name(&self) -> &'static str {
        "SegmentStreamExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.props
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        vec![]
    }

    fn with_new_children(
        self: Arc<Self>,
        children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> datafusion::common::Result<Arc<dyn ExecutionPlan>> {
        if children.is_empty() {
            Ok(self)
        } else {
            plan_err!("SegmentStreamExec does not support children")
        }
    }

    fn repartitioned(
        &self,
        target_partitions: usize,
        _config: &ConfigOptions,
    ) -> datafusion::common::Result<Option<Arc<dyn ExecutionPlan>>> {
        if target_partitions == self.target_partitions {
            return Ok(None);
        }

        let mut plan = Self {
            props: self.props.clone(),
            chunk_info: self.chunk_info.clone(),
            query_expression: self.query_expression.clone(),
            projected_schema: self.projected_schema.clone(),
            target_partitions,
            client: self.client.clone(),
            pending_analytics: self.pending_analytics.clone(),
            plan_summary: self.plan_summary.clone(),
            captured_collectors: self.captured_collectors.clone(),
            snapshot_sent: Arc::clone(&self.snapshot_sent),
        };

        let partitioning = match &plan.props.as_ref().partitioning {
            Partitioning::RoundRobinBatch(_) => Partitioning::RoundRobinBatch(target_partitions),
            Partitioning::UnknownPartitioning(_) => {
                Partitioning::UnknownPartitioning(target_partitions)
            }
            Partitioning::Hash(expr, _) => Partitioning::Hash(expr.clone(), target_partitions),
        };
        plan.props = self
            .props
            .as_ref()
            .clone()
            .with_partitioning(partitioning)
            .into();

        Ok(Some(Arc::new(plan) as Arc<dyn ExecutionPlan>))
    }

    #[tracing::instrument(level = "info", skip_all)]
    fn execute(
        &self,
        partition: usize,
        _context: Arc<TaskContext>,
    ) -> datafusion::common::Result<SendableRecordBatchStream> {
        let mut remaining_segment_ids = self
            .chunk_info
            .keys()
            .filter(|segment_id| {
                segment_belongs_to_partition(segment_id, partition, self.target_partitions)
            })
            .cloned()
            .collect::<Vec<_>>();
        remaining_segment_ids.sort();
        remaining_segment_ids.reverse();

        let client = self.client.clone();

        let query_expression = self.query_expression.clone();

        let stream = DataframeSegmentStream {
            projected_schema: self.projected_schema.clone(),
            client,
            chunk_info: Arc::clone(&self.chunk_info),
            remaining_segment_ids,
            state: SegmentState::Idle,
            query_expression,
            pending_analytics: self.pending_analytics.clone(),
            captured_collectors: self.captured_collectors.clone(),
            snapshot_sent: Arc::clone(&self.snapshot_sent),
        };

        Ok(Box::pin(stream))
    }

    fn metrics(&self) -> Option<MetricsSet> {
        Some(build_metrics_set_for_explain(
            self.pending_analytics.metrics(),
            self.target_partitions,
            self.pending_analytics.time_to_first_chunk(),
        ))
    }
}

impl<T: DataframeClientAPI> DisplayAs for SegmentStreamExec<T> {
    fn fmt_as(&self, t: DisplayFormatType, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SegmentStreamExec: num_partitions={:?}",
            self.target_partitions,
        )?;
        match t {
            DisplayFormatType::Default | DisplayFormatType::TreeRender => Ok(()),
            DisplayFormatType::Verbose => {
                let s = &self.plan_summary;
                write!(
                    f,
                    ", query_type={}, chunks={}, segments={}, bytes={}, \
                     filters_pushed_down={}, filters_applied_client_side={}, \
                     entity_path_narrowing={}",
                    s.query_type.as_str(),
                    s.query_chunks,
                    s.query_segments,
                    re_format::format_bytes(s.query_bytes as f64),
                    s.filters_pushed_down,
                    s.filters_applied_client_side,
                    s.entity_path_narrowing_applied,
                )
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::pipeline::{
        FetchBehavior, MockFetchClient, chunk_info_batch, scalar_chunk, segment_id_only_schema,
        test_pending_analytics,
    };

    #[derive(Default)]
    struct FetchWake(AtomicBool);

    impl std::task::Wake for FetchWake {
        fn wake(self: Arc<Self>) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    #[tokio::test]
    async fn pending_segment_fetch_resumes_without_refetching() {
        let (release, gate) = futures::channel::oneshot::channel();
        let segment = "segment-a";
        let chunk = scalar_chunk(segment, 0, "frame", Some(1), 42);
        let client = MockFetchClient::new([FetchBehavior::Gated {
            gate,
            chunks: vec![(chunk, segment.to_owned())],
        }]);
        let plan = SegmentStreamExec::try_new(
            &segment_id_only_schema(),
            None,
            None,
            1,
            Some(chunk_info_batch(
                segment,
                Some("frame"),
                &[Some(1)],
                &[false],
                &[Some(128)],
            )),
            false,
            QueryExpression {
                filtered_index: Some(re_dataframe::TimelineName::try_new("frame").unwrap()),
                ..Default::default()
            },
            None,
            client.clone(),
            None,
            test_pending_analytics(),
            Vec::new(),
        )
        .unwrap();
        let mut stream = plan.execute(0, Arc::new(TaskContext::default())).unwrap();

        assert!(futures::poll!(stream.next()).is_pending());
        assert_eq!(client.call_count(), 1);
        let wake = Arc::new(FetchWake::default());
        let waker = Arc::clone(&wake).into();
        assert!(
            stream
                .as_mut()
                .poll_next(&mut Context::from_waker(&waker))
                .is_pending()
        );
        assert!(!wake.0.load(std::sync::atomic::Ordering::Relaxed));
        release.send(()).unwrap();
        assert!(wake.0.load(std::sync::atomic::Ordering::Relaxed));

        let row = stream.next().await.unwrap().unwrap();
        assert_eq!(row.num_rows(), 1);
        assert_eq!(
            row.column(0)
                .as_any()
                .downcast_ref::<StringArray>()
                .unwrap()
                .value(0),
            segment
        );
        assert!(stream.next().await.is_none());
        assert_eq!(client.call_count(), 1);
    }
}
