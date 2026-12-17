mod cpu_worker;
pub(crate) mod fetch_plan;
mod io_loop;
pub(crate) mod segment_store;
#[cfg(test)]
mod test_utils;

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};

use crate::analytics::{QueryErrorKind, build_metrics_set_for_explain};
use crate::chunk_fetcher::{batch_byte_size, batch_byte_size_uncompressed};
use crate::dataframe_query_common::{
    DataframeClientAPI, IndexValuesMap, PlanSummary, group_chunk_infos_by_segment_id,
    segment_belongs_to_partition, segment_stream_plan_properties,
};
use crate::pipeline::DataframePipeline;
use crate::pipeline_budget::{PipelineBudget, SegmentAdmissionPolicy, SegmentAdmissionProfile};
use arrow::array::RecordBatch;
use arrow::datatypes::{Schema, SchemaRef};
use cpu_worker::{CpuWorkerMsg, chunk_store_cpu_worker_thread};
use datafusion::common::{exec_datafusion_err, exec_err, plan_err};
use datafusion::config::ConfigOptions;
use datafusion::error::DataFusionError;
use datafusion::execution::{RecordBatchStream, SendableRecordBatchStream, TaskContext};
use datafusion::physical_expr::Partitioning;
use datafusion::physical_plan::metrics::MetricsSet;
use datafusion::physical_plan::{DisplayAs, DisplayFormatType, ExecutionPlan, PlanProperties};
use futures::FutureExt as _;
use futures_util::Stream;
use io_loop::chunk_stream_io_loop;
use itertools::Itertools as _;
use re_dataframe::{Index, QueryExpression};
use re_protos::cloud::v1alpha1::ext::ChunkCandidatesDataframe;
use re_types_core::SegmentId;

use re_redap_client::{ApiError, ApiResult};

use crate::{IntoDfError as _, ObjectStoreAuthenticator};
use re_sorbet::{ColumnDescriptor, ColumnSelector};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::task::JoinHandle;
use tracing::Instrument as _;

/// This parameter sets the back pressure that either the streaming provider
/// can place on the CPU worker thread or the CPU worker thread can place on
/// the IO stream.
const CPU_THREAD_IO_CHANNEL_SIZE: usize = 32;

/// Helper to attach parent trace context if available.
/// Returns a guard that must be kept alive for the duration of the traced scope.
/// We can use this to ensure all phases of table provider's execution pipeline are
/// parented by a single trace.
#[cfg(not(target_arch = "wasm32"))]
#[inline]
#[must_use]
pub(crate) fn attach_trace_context(
    trace_headers: Option<&crate::TraceHeaders>,
) -> Option<re_perf_telemetry::external::opentelemetry::ContextGuard> {
    trace_headers?.attach()
}

#[derive(Debug)]
pub(crate) struct SegmentStreamExec<T: DataframeClientAPI> {
    props: Arc<PlanProperties>,
    index_values: IndexValuesMap,

    /// Describes the chunks per partition, derived from `chunk_info_batches`.
    /// We keep both around so that we only have to process once, but we may
    /// reuse multiple times in theory. We may also need to recompute if the
    /// user asks for a different target partition. These are generally not
    /// too large.
    chunk_info: Arc<BTreeMap<SegmentId, Vec<RecordBatch>>>,

    /// Whether the reader has a temporal index and `chunk_info`'s `chunk_timeline_start` values
    /// are trustworthy for emission ordering on it. Plumbed through to the IO loop, which builds no per-segment manifest and falls
    /// back to non-temporal fetch ordering/priorities when this is `false`, relying instead on
    /// the completion-based [`CpuWorkerMsg::SegmentChunkCount`] path.
    starts_eligible: bool,

    query_expression: QueryExpression,
    projected_schema: Arc<Schema>,
    target_partitions: usize,
    client: T,

    /// Optional row limit pushed down from the scan. When set, background
    /// threads will stop fetching/processing data once this many rows have
    /// been produced.
    limit_rows: Option<usize>,

    /// Request trace-headers.
    /// Passing trace headers between phases of execution pipeline helps keep
    /// the entire operation under a single trace.
    trace_headers: Option<crate::TraceHeaders>,

    /// Server-assigned response trace-id for this scan.
    /// This may or may not match request `trace_headers`.
    server_trace_id: Option<re_redap_client::TraceId>,

    /// Pending query analytics — always present; the OTLP send on drop is
    /// gated internally by whether the per-process telemetry stack is active.
    ///
    /// Also owns the shared [`crate::metrics_capture::QueryMetrics`] (fetch counters + embedded
    /// plan-time `QueryInfo`): each IO task flushes its `TaskFetchStats`
    /// there, the snapshot path reads the atomics in `build_query_snapshot`,
    /// and `ExecutionPlan::metrics()` builds an ad-hoc `MetricsSet` from them
    /// on demand for `EXPLAIN ANALYZE`.
    pending_analytics: crate::PendingQueryAnalytics,

    /// Subscribers (from `query_metrics()`) captured at plan-construction
    /// time. Each receives a [`crate::QuerySnapshot`] when the last
    /// per-partition stream completes — see [`DataframeSegmentStreamInner::maybe_emit_snapshot`].
    captured_collectors: Vec<crate::MetricsCollector>,

    /// Counts down to zero as per-partition streams complete; on the
    /// zero-transition the metrics snapshot is built and pushed to
    /// `captured_collectors`. Wrapped in an `Arc` so all streams + the plan
    /// share the same counter.
    partitions_remaining: Arc<AtomicUsize>,

    /// Latched true the first time the snapshot is sent so cancellation /
    /// late drop doesn't produce a duplicate.
    snapshot_sent: Arc<AtomicBool>,

    /// Shared byte budget for end-to-end pipeline backpressure.
    /// Created once and shared across all partitions so the total memory
    /// usage is bounded by a single global budget.
    pipeline_budget: Arc<PipelineBudget>,

    /// Plan-time summary used by `DisplayAs::Verbose` so that `EXPLAIN` (without
    /// `ANALYZE`) also exposes the most useful planning-phase decisions.
    plan_summary: PlanSummary,

    /// Authentication for object store direct fetch requests.
    object_store_auth: Arc<dyn ObjectStoreAuthenticator>,

    /// IO runtime for all network operations, passed from the table provider.
    ///
    /// `execute` and the streams it returns may be polled on a runtime without an IO reactor
    /// (or outside any runtime), so they must spawn back into the right one.
    io_handle: Handle,

    /// Read from the environment once per query, in [`Self::try_new`].
    pipeline: DataframePipeline,
}

pub struct DataframeSegmentStreamInner<T: DataframeClientAPI> {
    projected_schema: SchemaRef,
    client: T,
    chunk_infos: Vec<RecordBatch>,

    /// See [`SegmentStreamExec::starts_eligible`].
    starts_eligible: bool,

    chunk_tx: Option<Sender<ApiResult<CpuWorkerMsg>>>,
    store_output_channel: Receiver<RecordBatch>,
    io_join_handle: Option<JoinHandle<ApiResult<()>>>,
    cpu_join_handle: Option<JoinHandle<ApiResult<()>>>,

    /// Request trace-headers.
    /// Passing trace headers between phases of execution pipeline helps keep
    /// the entire operation under a single trace.
    trace_headers: Option<crate::TraceHeaders>,

    /// Server-assigned response trace-id for this scan.
    /// This may or may not match request `trace_headers`.
    server_trace_id: Option<re_redap_client::TraceId>,

    /// Pending query analytics — keeps alive until stream completes. Owns the
    /// shared [`crate::metrics_capture::QueryMetrics`] handle used by the snapshot path (same one as
    /// the parent plan, by construction).
    pending_analytics: crate::PendingQueryAnalytics,

    /// Subscribers cloned from the parent `SegmentStreamExec`. On
    /// end-of-stream the last partition to finish builds a
    /// [`crate::QuerySnapshot`] and pushes it to each.
    captured_collectors: Vec<crate::MetricsCollector>,

    /// Shared partition countdown — see `SegmentStreamExec::partitions_remaining`.
    partitions_remaining: Arc<AtomicUsize>,

    /// Shared latch — see `SegmentStreamExec::snapshot_sent`.
    snapshot_sent: Arc<AtomicBool>,

    /// Set when `poll_next` observes clean end-of-stream and routes this
    /// partition through [`emit_snapshot_if_last_partition`]. Tells `Drop`
    /// that this stream has already been accounted for, so the drop fallback
    /// only fires on a genuinely early drop (LIMIT short-circuit, plan
    /// cancellation). Without it, the first partition to finish cleanly
    /// would emit the snapshot from its own `Drop` (triggered by the
    /// RR-4607 `inner = None` workaround) while other partitions are still
    /// fetching — under-counting their fetches and making the
    /// `partitions_remaining` countdown moot.
    completed: bool,

    /// Shared byte budget for end-to-end pipeline backpressure.
    pipeline_budget: Arc<PipelineBudget>,

    /// Authentication for direct chunk fetch requests.
    object_store_auth: Arc<dyn ObjectStoreAuthenticator>,

    /// See `SegmentStreamExec::io_handle`.
    io_handle: Handle,
}

// TODO(RR-4607): This is a temporary fix to minimize the impact of leaking memory
// per issue <https://github.com/rerun-io/dataplatform/issues/1494>.
// The work around is to check for when the stream has exhausted and
// to set the `inner` to None, thereby clearing the memory since
// we are not properly getting a `drop` call from the upstream
// FFI interface. When the upstream issue resolves, change
// `DataframeSegmentStreamInner` back into `DataframeSegmentStream`
// and delete this wrapper struct.
pub struct DataframeSegmentStream<T: DataframeClientAPI> {
    inner: Option<DataframeSegmentStreamInner<T>>,
}

impl<T: DataframeClientAPI> Stream for DataframeSegmentStream<T> {
    type Item = Result<RecordBatch, DataFusionError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this_outer = self.get_mut();
        let Some(this) = this_outer.inner.as_mut() else {
            return Poll::Ready(None);
        };

        #[cfg(not(target_arch = "wasm32"))]
        let _trace_guard = attach_trace_context(this.trace_headers.as_ref());

        // If we have any errors on the worker threads, we want to ensure we pass them up
        // through the stream. Any `ApiError` that didn't already carry a trace-id
        // picks up the scan's server trace-id on the way out.
        if let Some(join_handle) = this.cpu_join_handle.take_if(|h| h.is_finished())
            && let Some(cpu_join_result) = join_handle.now_or_never()
        {
            match cpu_join_result {
                Err(err) => {
                    this.pending_analytics.record_error(QueryErrorKind::Decode);
                    return Poll::Ready(Some(exec_err!("{err}")));
                }
                Ok(Err(err)) => {
                    this.pending_analytics.record_error(QueryErrorKind::Decode);
                    return Poll::Ready(Some(Err(err
                        .with_trace_id(this.server_trace_id)
                        .into_df_error())));
                }
                Ok(Ok(())) => {}
            }
        }

        // Also check the IO task — if it failed (e.g. gRPC 500 from FetchChunks),
        // the error would otherwise be silently lost because the CPU task sees a
        // closed channel and exits with Ok(()).
        if let Some(join_handle) = this.io_join_handle.take_if(|h| h.is_finished())
            && let Some(io_join_result) = join_handle.now_or_never()
        {
            match io_join_result {
                Err(err) => {
                    this.pending_analytics.record_error(QueryErrorKind::Other);
                    return Poll::Ready(Some(exec_err!("{err}")));
                }
                Ok(Err(err)) => {
                    // The IO task's own error-recording will have already set a
                    // more specific kind (direct_fetch / grpc_fetch) via OnceLock,
                    // so this call is a no-op fallback if that hasn't happened.
                    this.pending_analytics.record_error(QueryErrorKind::Other);
                    return Poll::Ready(Some(Err(err
                        .with_trace_id(this.server_trace_id)
                        .into_df_error())));
                }
                Ok(Ok(())) => {}
            }
        }

        // If this is the first call, we are uninitialized so create the io worker.
        // We check both `io_join_handle` (not yet spawned) and `chunk_tx` (not yet taken)
        // because the IO check above can consume `io_join_handle` after it finishes.
        if this.io_join_handle.is_none()
            && let Some(chunk_tx) = this.chunk_tx.take()
        {
            let io_handle = this.io_handle.clone();

            let client = this.client.clone();
            let chunk_infos = this.chunk_infos.clone();
            let starts_eligible = this.starts_eligible;
            let pending_analytics = this.pending_analytics.clone();
            let pipeline_budget = Arc::clone(&this.pipeline_budget);
            let object_store_auth = Arc::clone(&this.object_store_auth);

            // Parent the IO pipeline under the original caller's trace via the
            // `attach_trace_context` guard above, not under whichever DataFusion
            // driver thread happens to poll us first.
            let io_span = tracing::info_span!("chunk_io_pipeline");

            this.io_join_handle = Some(
                io_handle.spawn(
                    async move {
                        chunk_stream_io_loop(
                            client,
                            chunk_infos,
                            starts_eligible,
                            chunk_tx,
                            pending_analytics,
                            pipeline_budget,
                            object_store_auth.as_ref(),
                        )
                        .await
                    }
                    .instrument(io_span),
                ),
            );
        }

        let result = this
            .store_output_channel
            .poll_recv(cx)
            .map(|result| Ok(result).transpose());

        if let Poll::Ready(Some(Ok(batch))) = &result {
            // This could be the first time we return data that will actually be
            // shown to the user — as close to the perceived latency as we'll get.
            // `record_first_chunk` is OnceLock-backed; subsequent calls are no-ops.
            this.pending_analytics.record_first_chunk();

            // Payload actually delivered to the consumer — post-decode,
            // post-query, post-client-filter. Two relaxed adds per batch
            // (batches are coarse), summed across partitions via the shared
            // atomics, so the snapshot reports whole-query delivered totals.
            let metrics = this.pending_analytics.metrics();
            metrics
                .delivered_rows
                .fetch_add(batch.num_rows() as u64, Ordering::Relaxed);
            metrics
                .delivered_bytes
                .fetch_add(batch.get_array_memory_size() as u64, Ordering::Relaxed);
        }

        if matches!(&result, Poll::Ready(None)) {
            // Eagerly produce a `QuerySnapshot` for `metrics_capture`
            // subscribers when this is the last per-partition stream to
            // finish — long before the FFI capsule on the Python side gets
            // garbage-collected and triggers `PendingInner::Drop`.
            this.completed = true;
            this.maybe_emit_snapshot();
            this_outer.inner = None;
        }

        result
    }
}

impl<T: DataframeClientAPI> RecordBatchStream for DataframeSegmentStream<T> {
    fn schema(&self) -> SchemaRef {
        self.inner
            .as_ref()
            .map(|inner| inner.projected_schema.clone())
            .unwrap_or_else(|| Schema::empty().into())
    }
}

/// Build a [`crate::QuerySnapshot`] from the canonical sources and push it to
/// each subscriber. Caller is responsible for the CAS on `snapshot_sent` —
/// this function is the pure "actually build + send" step.
fn build_and_push_snapshot(
    captured_collectors: &[crate::MetricsCollector],
    pending_analytics: &crate::PendingQueryAnalytics,
) {
    let snapshot = crate::metrics_capture::build_query_snapshot(
        pending_analytics.metrics(),
        pending_analytics.total_duration(),
        pending_analytics.time_to_first_chunk(),
        pending_analytics.error_kind(),
        pending_analytics.direct_terminal_reason(),
    );
    crate::metrics_capture::push_snapshot(captured_collectors, &snapshot);
}

/// Decrement `partitions_remaining` and, on the transition to zero, latch
/// `snapshot_sent` and emit a snapshot to each subscriber. Idempotent —
/// the CAS on `snapshot_sent` guarantees at most one emission across all
/// callers (`poll_next` end-of-stream, the empty-partition branch in
/// `execute`, and concurrent cancellations).
pub fn emit_snapshot_if_last_partition(
    captured_collectors: &[crate::MetricsCollector],
    partitions_remaining: &AtomicUsize,
    snapshot_sent: &AtomicBool,
    pending_analytics: &crate::PendingQueryAnalytics,
) {
    if captured_collectors.is_empty() {
        // Fast path: no `query_metrics()` scope was active when this plan was
        // built, so no snapshot will ever be emitted. The counter only exists
        // to detect the zero-transition for that emission, so skip the RMW —
        // it would just bounce the cache line across partitions for nothing.
        return;
    }

    let prev = partitions_remaining.fetch_sub(1, Ordering::AcqRel);
    if prev != 1 {
        return; // not the last partition yet
    }

    if snapshot_sent
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    build_and_push_snapshot(captured_collectors, pending_analytics);
}

/// Bookkeeping for a partition whose `execute` fails before it builds a
/// stream. No stream means neither end-of-stream nor `Drop` will run for
/// it: without recording the failure the query is remembered as
/// successful, and without the countdown the remaining partitions can
/// never reach zero.
pub fn fail_partition_setup(
    err: DataFusionError,
    captured_collectors: &[crate::MetricsCollector],
    partitions_remaining: &AtomicUsize,
    snapshot_sent: &AtomicBool,
    pending_analytics: &crate::PendingQueryAnalytics,
) -> DataFusionError {
    pending_analytics.record_error(QueryErrorKind::Other);
    emit_snapshot_if_last_partition(
        captured_collectors,
        partitions_remaining,
        snapshot_sent,
        pending_analytics,
    );
    err
}

/// Cancellation/short-circuit fallback: if no other path has emitted yet,
/// latch `snapshot_sent` and emit with whatever state has been recorded.
/// Does NOT touch `partitions_remaining` (the normal end-of-stream path
/// is responsible for that).
pub fn emit_snapshot_drop_fallback(
    captured_collectors: &[crate::MetricsCollector],
    snapshot_sent: &AtomicBool,
    pending_analytics: &crate::PendingQueryAnalytics,
) {
    if captured_collectors.is_empty() {
        return;
    }
    if snapshot_sent
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    build_and_push_snapshot(captured_collectors, pending_analytics);
}

impl<T: DataframeClientAPI> DataframeSegmentStreamInner<T> {
    /// See [`emit_snapshot_if_last_partition`].
    fn maybe_emit_snapshot(&self) {
        emit_snapshot_if_last_partition(
            &self.captured_collectors,
            &self.partitions_remaining,
            &self.snapshot_sent,
            &self.pending_analytics,
        );
    }
}

impl<T: DataframeClientAPI> Drop for DataframeSegmentStreamInner<T> {
    fn drop(&mut self) {
        if self.completed {
            // Clean end-of-stream: this partition already went through
            // `emit_snapshot_if_last_partition` in `poll_next`; emission is
            // the countdown's job so the snapshot carries every partition's
            // counters, not just the first finisher's.
            return;
        }
        // Dropped mid-stream (LIMIT short-circuit / cancellation) — emit
        // eagerly with whatever has been recorded so far.
        emit_snapshot_drop_fallback(
            &self.captured_collectors,
            &self.snapshot_sent,
            &self.pending_analytics,
        );
    }
}

/// Sum the queried uncompressed sizes of a segment's chunks.
///
/// Returns `None` when the metadata is unusable for admission sizing. The
/// caller only records that as `IncompleteMetadata`, so each rejection also
/// logs *why* at debug level — the distinction between "the column isn't there
/// at all" and "the column is there but carries nulls or zeros" is what tells
/// you whether to look at the manifest schema or at the stored sizes.
fn queried_uncompressed_segment_size(batches: &[RecordBatch]) -> Option<u64> {
    // The column is declared nullable, but a null is exactly as unusable here as a missing
    // column, so read it as required and let quiver's error say which of the two happened.
    let column = ChunkCandidatesDataframe::COLUMN_CHUNK_BYTE_SIZE_UNCOMPRESSED.required();
    let column_name = column.name;

    let mut segment_size = 0u64;
    for batch in batches {
        let sizes = match column.extract(batch) {
            Ok(sizes) => sizes,
            Err(err) => {
                re_log::debug!("adaptive segment admission: {err}");
                return None;
            }
        };
        for size in &sizes {
            if size == 0 {
                re_log::debug!("adaptive segment admission: {column_name} contains a zero size");
                return None;
            }
            let Some(next) = segment_size.checked_add(size) else {
                re_log::debug!(
                    "adaptive segment admission: {column_name} sum overflows u64 at {segment_size}"
                );
                return None;
            };
            segment_size = next;
        }
    }
    if segment_size == 0 {
        re_log::debug!("adaptive segment admission: no {column_name} rows for this segment");
        return None;
    }
    Some(segment_size)
}

fn segment_admission_profile(
    chunk_info: &BTreeMap<SegmentId, Vec<RecordBatch>>,
    index_values: &IndexValuesMap,
) -> SegmentAdmissionProfile {
    let selected_segments = chunk_info.iter().filter(|(segment_id, _)| {
        index_values
            .as_ref()
            .is_none_or(|values| values.contains_key(*segment_id))
    });
    let (segment_count, segment_sizes) = selected_segments.fold(
        (0usize, Some(Vec::new())),
        |(count, sizes), (_, batches)| {
            let sizes = sizes.and_then(|mut sizes| {
                sizes.push(queried_uncompressed_segment_size(batches)?);
                Some(sizes)
            });
            (count + 1, sizes)
        },
    );
    SegmentAdmissionProfile::new(segment_count, segment_sizes)
}

impl<T: DataframeClientAPI> SegmentStreamExec<T> {
    #[tracing::instrument(level = "info", skip_all)]
    pub fn try_new(
        table_schema: &SchemaRef,
        sort_index: Option<Index>,
        projection: Option<&Vec<usize>>,
        num_partitions: usize,
        chunk_info_batches: Option<RecordBatch>,
        starts_eligible: bool,
        mut query_expression: QueryExpression,
        index_values: IndexValuesMap,
        client: T,
        limit_rows: Option<usize>,
        trace_headers: Option<crate::TraceHeaders>,
        server_trace_id: Option<re_redap_client::TraceId>,
        pending_analytics: crate::PendingQueryAnalytics,
        captured_collectors: Vec<crate::MetricsCollector>,
        object_store_auth: Arc<dyn ObjectStoreAuthenticator>,
        io_handle: Handle,
    ) -> datafusion::common::Result<Self> {
        let projected_schema = match projection {
            Some(p) => Arc::new(table_schema.project(p)?),
            None => Arc::clone(table_schema),
        };

        if projection.is_some_and(|projection| !projection.is_empty()) {
            let selection = projected_schema
                .fields()
                .iter()
                .map(|field| {
                    ColumnDescriptor::try_from_arrow_field(None, field).map(ColumnSelector::from)
                })
                .try_collect()
                .map_err(|err| exec_datafusion_err!("{err}"))?;

            query_expression.selection = Some(selection);
        }

        let pipeline = DataframePipeline::from_env()?;

        // The output ordering of this table provider should always be rerun
        // segment ID and then time index. If the output does not have rerun
        // segment ID included, we cannot specify any output ordering.
        let props: Arc<PlanProperties> =
            segment_stream_plan_properties(&projected_schema, sort_index, num_partitions).into();

        // Compute total uncompressed size for adaptive budget before consuming the batches.
        let total_uncompressed: usize = chunk_info_batches
            .iter()
            .map(|b| batch_byte_size_uncompressed(b).unwrap_or_else(|| batch_byte_size(b)))
            .sum::<u64>() as usize;

        let chunk_info = group_chunk_infos_by_segment_id(chunk_info_batches.as_slice())?;
        drop(chunk_info_batches);

        let resolved_pipeline_budget =
            PipelineBudget::resolve_size(total_uncompressed, num_partitions);
        let admission_profile = segment_admission_profile(&chunk_info, &index_values);
        let admission_policy =
            SegmentAdmissionPolicy::from_env(&admission_profile, resolved_pipeline_budget.bytes());

        // The analytics' `QueryMetrics` carries the plan-time `QueryInfo`
        // (set by the caller in `dataframe_query_common::scan`) plus
        // zero-initialized fetch atomics that the IO loop will populate.
        let plan_summary = PlanSummary::from_query_info(&pending_analytics.metrics().query_info);

        // `captured_collectors` was sourced from the `DataframeQueryTableProvider`
        // (which itself read the Python `query_metrics()` ContextVar at the
        // `dataset_view.rs::reader()` boundary). It is empty when no scope
        // was active.
        let partitions_remaining = Arc::new(AtomicUsize::new(num_partitions));
        let snapshot_sent = Arc::new(AtomicBool::new(false));
        let pipeline_budget = Arc::new(PipelineBudget::new_with_metrics(
            resolved_pipeline_budget,
            admission_policy,
            Arc::clone(pending_analytics.metrics()),
        ));

        Ok(Self {
            props,
            chunk_info,
            starts_eligible,
            query_expression,
            index_values,
            projected_schema,
            target_partitions: num_partitions,
            client,
            limit_rows,
            trace_headers,
            server_trace_id,
            pending_analytics,
            pipeline_budget,
            plan_summary,
            captured_collectors,
            partitions_remaining,
            snapshot_sent,
            object_store_auth,
            io_handle,
            pipeline,
        })
    }

    /// See [`fail_partition_setup`].
    fn fail_partition_setup(&self, err: DataFusionError) -> DataFusionError {
        fail_partition_setup(
            err,
            &self.captured_collectors,
            &self.partitions_remaining,
            &self.snapshot_sent,
            &self.pending_analytics,
        )
    }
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

    fn execute(
        &self,
        partition: usize,
        _context: Arc<TaskContext>,
    ) -> datafusion::common::Result<SendableRecordBatchStream> {
        re_tracing::profile_function!();

        // Attach the remote parent context so any spans created below
        // (`cpu_worker`, and `chunk_io_pipeline` later in `poll_next`) inherit
        // the caller's trace.
        //
        // We deliberately do NOT open an `execute` tracing span here: `execute`
        // returns synchronously after spawning the workers (~µs), so an
        // `execute` span would be a misleading tiny leaf with the heavy
        // long-running children (`cpu_worker`, `chunk_io_pipeline`) hidden
        // beneath it. Parent those workers directly under the caller's trace
        // instead.
        #[cfg(not(target_arch = "wasm32"))]
        let _trace_guard = attach_trace_context(self.trace_headers.as_ref());

        let chunk_infos: Vec<_> = {
            re_tracing::profile_scope!("concat_chunk_infos_per_segment");
            self.chunk_info
                .iter()
                .filter(|(segment_id, _)| {
                    segment_belongs_to_partition(segment_id, partition, self.target_partitions)
                })
                // Drop segments not referenced by `index_values` before
                // they reach the IO loop. Otherwise the IO loop would
                // fetch + `PipelineBudget::commit` their chunks, then the
                // CPU worker would drop them on an `index_values` miss
                // without releasing — leaking the reservation for the
                // rest of the query.
                .filter(|(segment_id, _)| {
                    self.index_values
                        .as_ref()
                        .is_none_or(|iv| iv.contains_key(*segment_id))
                })
                // we end up with 1 batch per (rerun) segment. Order is important and must be preserved.
                // See SegmentStreamExec::try_new for details on ordering.
                // The one-batch-per-segment collapse is also load-bearing for the fetch planner,
                // whose within-segment start-column sort is per-batch (see `fetch_plan`'s module docs).
                .map(|(_, batches)| re_arrow_util::concat_polymorphic_batches(batches))
                .try_collect()
                .map_err(|err| {
                    self.fail_partition_setup(
                        ApiError::deserialization_with_source(
                            self.client.origin(),
                            None,
                            err,
                            "concatenating chunk-info batches per segment",
                        )
                        .into_df_error(),
                    )
                })?
        };

        // if no chunks match this datafusion partition, return an empty stream
        if chunk_infos.is_empty() {
            // The partition still counts toward `partitions_remaining` —
            // decrement it (and possibly emit the snapshot) here, since the
            // empty stream's `poll_next` never gets the chance.
            emit_snapshot_if_last_partition(
                &self.captured_collectors,
                &self.partitions_remaining,
                &self.snapshot_sent,
                &self.pending_analytics,
            );
            let stream: DataframeSegmentStream<T> = DataframeSegmentStream { inner: None };
            return Ok(Box::pin(stream));
        }

        if let DataframePipeline::V2 {
            fetch,
            emitter_kind,
        } = self.pipeline
        {
            return crate::pipeline::execute_partition(crate::pipeline::V2PartitionCtx {
                chunk_infos,
                query_expression: self.query_expression.clone(),
                index_values: self.index_values.clone(),
                projected_schema: self.projected_schema.clone(),
                limit_rows: self.limit_rows,
                starts_eligible: self.starts_eligible,
                client: self.client.clone(),
                object_store_auth: Arc::clone(&self.object_store_auth),
                io_handle: self.io_handle.clone(),
                config: fetch,
                emitter_kind,
                trace_headers: self.trace_headers.clone(),
                server_trace_id: self.server_trace_id,
                pending_analytics: self.pending_analytics.clone(),
                captured_collectors: self.captured_collectors.clone(),
                partitions_remaining: Arc::clone(&self.partitions_remaining),
                snapshot_sent: Arc::clone(&self.snapshot_sent),
            });
        }

        let pipeline_budget = Arc::clone(&self.pipeline_budget);
        let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel(CPU_THREAD_IO_CHANNEL_SIZE);
        let client = self.client.clone();

        let (batches_tx, batches_rx) = tokio::sync::mpsc::channel(CPU_THREAD_IO_CHANNEL_SIZE);
        let query_expression = self.query_expression.clone();
        let projected_schema = self.projected_schema.clone();
        let limit_rows = self.limit_rows;
        let cpu_join_handle = Some(
            CpuRuntime::try_get()
                .map_err(|err| self.fail_partition_setup(err))?
                .handle()
                .spawn(
                    chunk_store_cpu_worker_thread(
                        client.origin().clone(),
                        chunk_rx,
                        batches_tx,
                        query_expression,
                        projected_schema,
                        self.index_values.clone(),
                        limit_rows,
                        Arc::clone(&pipeline_budget),
                    )
                    .instrument(tracing::info_span!("cpu_worker")),
                ),
        );

        let object_store_auth = self.object_store_auth.clone();

        let stream = DataframeSegmentStreamInner {
            projected_schema: self.projected_schema.clone(),
            store_output_channel: batches_rx,
            client,
            chunk_infos,
            starts_eligible: self.starts_eligible,
            chunk_tx: Some(chunk_tx),
            io_join_handle: None,
            cpu_join_handle,
            trace_headers: self.trace_headers.clone(),
            server_trace_id: self.server_trace_id,
            pending_analytics: self.pending_analytics.clone(),
            pipeline_budget,
            captured_collectors: self.captured_collectors.clone(),
            partitions_remaining: Arc::clone(&self.partitions_remaining),
            snapshot_sent: Arc::clone(&self.snapshot_sent),
            completed: false,
            object_store_auth,
            io_handle: self.io_handle.clone(),
        };
        let stream = DataframeSegmentStream {
            inner: Some(stream),
        };

        Ok(Box::pin(stream))
    }

    fn metrics(&self) -> Option<MetricsSet> {
        // Build the `MetricsSet` on demand from our flat `QueryMetrics` —
        // see `build_metrics_set_for_explain` for why we don't hold a
        // `MetricsSet` as the source of truth.
        Some(build_metrics_set_for_explain(
            self.pending_analytics.metrics(),
            self.target_partitions,
            self.pending_analytics.time_to_first_chunk(),
        ))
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
            starts_eligible: self.starts_eligible,
            query_expression: self.query_expression.clone(),
            index_values: self.index_values.clone(),
            projected_schema: self.projected_schema.clone(),
            target_partitions,
            client: self.client.clone(),
            limit_rows: self.limit_rows,
            trace_headers: self.trace_headers.clone(),
            server_trace_id: self.server_trace_id,
            // Cloning the analytics handle shares the same `QueryMetrics`
            // atomics across the original and repartitioned plans, so any
            // in-flight writes are still observed by the original
            // `PendingInner::drop` snapshot path.
            pending_analytics: self.pending_analytics.clone(),
            pipeline_budget: Arc::clone(&self.pipeline_budget),
            plan_summary: self.plan_summary.clone(),
            captured_collectors: self.captured_collectors.clone(),
            // Reset the partition counter for the repartitioned plan — it
            // owns its own per-partition stream lifetimes.
            partitions_remaining: Arc::new(AtomicUsize::new(target_partitions)),
            // Repartitioning yields a fresh plan; the snapshot latch is
            // shared so the original plan's `Drop`-path emission still
            // dedupes against the new one.
            snapshot_sent: Arc::clone(&self.snapshot_sent),
            object_store_auth: Arc::clone(&self.object_store_auth),
            io_handle: self.io_handle.clone(),
            pipeline: self.pipeline,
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
                    re_format::format_bytes(s.query_bytes as _),
                    s.filters_pushed_down,
                    s.filters_applied_client_side,
                    s.entity_path_narrowing_applied,
                )
            }
        }
    }
}

/// Number of worker threads for the shared CPU runtime ([`CpuRuntime::try_get`]).
///
/// Sized to the machine's available parallelism, overridable via the
/// `RERUN_SDK_NUM_CPUS` environment variable. This is a process-level resource
/// decision, deliberately decoupled from any single query's `target_partitions` —
/// that governs how many `cpu_worker` tasks are spawned, and they simply queue
/// onto this fixed-size pool.
fn shared_cpu_runtime_threads() -> usize {
    crate::rerun_sdk_num_cpus().unwrap_or_else(crate::available_cpus)
}

/// A multi-threaded Tokio runtime dedicated to CPU-bound tasks.
///
/// The shared instance is held in a `static` inside [`CpuRuntime::try_get`] and
/// is never dropped, so its worker threads persist for the lifetime of the
/// process.
#[derive(Debug)]
pub struct CpuRuntime {
    runtime: tokio::runtime::Runtime,
}

impl CpuRuntime {
    /// Create a new multi-threaded Tokio runtime for CPU-bound tasks.
    // Deliberately not `pub`, because CpuRuntime should be a singleton
    #[tracing::instrument(level = "trace", skip_all)]
    fn try_new(num_threads: usize) -> Result<Self, DataFusionError> {
        let runtime = tokio::runtime::Builder::new_multi_thread() // relint: allow(tokio_runtime): CPU-bound query work requires one isolated process-wide executor
            .worker_threads(num_threads)
            .thread_name("datafusion_cpu_worker")
            .build()?;
        Ok(Self { runtime })
    }

    /// Return the process-wide, long-lived CPU runtime shared by every
    /// [`SegmentStreamExec`], creating it on first use.
    ///
    /// This is where every `cpu_worker` task runs the CPU-bound half of the
    /// streaming pipeline: chunk-store inserts, horizon-driven emits, and GC.
    /// (Chunk *decode* happens on the IO side, in the fetch tasks.) Keeping
    /// that work off the ambient IO runtime stops heavy CPU bursts from
    /// starving IO polling, and sharing a single instance across queries
    /// bounds the total number of CPU worker threads to the pool size
    /// regardless of how many queries or scan leaves run concurrently — the
    /// canonical "one dedicated CPU executor per process" design (DataFusion's
    /// `thread_pools` example, derived from `InfluxDB IOx`).
    ///
    /// On failure the construction error is returned rather than cached: the cell
    /// is left empty so a later call can retry. (`DataFusionError` isn't `Clone`,
    /// so a cached error couldn't be handed back anyway, and
    /// `OnceLock::get_or_try_init` — which has exactly these semantics — is still
    /// unstable, so we hand-roll the double-checked lock.)
    pub fn try_get() -> Result<Arc<Self>, DataFusionError> {
        // Fast path: already initialized — a lock-free read.
        static SHARED: OnceLock<Arc<CpuRuntime>> = OnceLock::new();
        if let Some(runtime) = SHARED.get() {
            return Ok(Arc::clone(runtime));
        }

        // Cold path: serialize construction so a raced (or retried-after-error)
        // call never builds a spare runtime only to immediately drop it —
        // dropping a Tokio runtime from within another runtime's worker thread
        // panics.
        static INIT: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
        let _guard = INIT.lock();
        if let Some(runtime) = SHARED.get() {
            return Ok(Arc::clone(runtime));
        }
        // We hold `INIT` and just re-checked, so `get_or_init` is guaranteed to
        // run the closure and install this runtime.
        let runtime = Self::try_new(shared_cpu_runtime_threads())?;
        Ok(Arc::clone(SHARED.get_or_init(|| Arc::new(runtime))))
    }

    /// Return a handle suitable for spawning CPU-bound tasks.
    pub fn handle(&self) -> &Handle {
        self.runtime.handle()
    }
}

#[cfg(test)]
mod segment_admission_profile_tests {
    use arrow::array::{ArrayRef, UInt64Array};

    use super::*;

    fn batch(sizes: Vec<Option<u64>>, column_name: &str) -> RecordBatch {
        RecordBatch::try_from_iter(vec![(
            column_name,
            Arc::new(UInt64Array::from(sizes)) as ArrayRef,
        )])
        .unwrap()
    }

    #[test]
    fn queried_uncompressed_segment_size_requires_complete_positive_metadata() {
        let column = ChunkCandidatesDataframe::COLUMN_CHUNK_BYTE_SIZE_UNCOMPRESSED_NAME;
        assert_eq!(
            queried_uncompressed_segment_size(&[
                batch(vec![Some(10), Some(20)], column),
                batch(vec![Some(30)], column),
            ]),
            Some(60)
        );
        assert_eq!(
            queried_uncompressed_segment_size(&[batch(vec![Some(10), None], column)]),
            None
        );
        assert_eq!(
            queried_uncompressed_segment_size(&[batch(vec![Some(0)], column)]),
            None
        );
        assert_eq!(
            queried_uncompressed_segment_size(&[batch(vec![Some(10)], "other")]),
            None
        );
    }

    #[test]
    fn segment_admission_profile_uses_only_index_selected_segments() {
        let column = ChunkCandidatesDataframe::COLUMN_CHUNK_BYTE_SIZE_UNCOMPRESSED_NAME;
        let selected_id: SegmentId = "selected".into();
        let excluded_id: SegmentId = "excluded".into();
        let chunk_info = BTreeMap::from([
            (selected_id.clone(), vec![batch(vec![Some(10)], column)]),
            (excluded_id, vec![batch(vec![None], column)]),
        ]);
        let index_values: IndexValuesMap = Some(Arc::new(BTreeMap::from([(
            selected_id,
            Default::default(),
        )])));

        assert_eq!(
            segment_admission_profile(&chunk_info, &index_values),
            SegmentAdmissionProfile::new(1, Some(vec![10]))
        );
    }
}

#[cfg(test)]
mod plan_properties_tests {
    use std::time::{Instant, SystemTime};

    use arrow::datatypes::{DataType, Field};
    use re_protos::cloud::v1alpha1::ext::ScanSegmentTableDataframe;
    use re_protos::cloud::v1alpha1::{
        FetchChunksRequest, FetchChunksResponse, FindChunksRequest, FindChunksResponse,
        GetDatasetSchemaRequest, GetDatasetSchemaResponse, QueryDatasetRequest,
        QueryDatasetResponse,
    };
    use tonic::{Request, Response, Status};

    use super::*;
    use crate::NoOpObjectStoreAuthenticator;
    use crate::analytics::{QueryInfo, QueryType, begin_query};

    /// `try_new` never touches the client — it only builds the plan node.
    #[derive(Clone, Debug)]
    struct UnusedClient {
        origin: re_uri::Origin,
    }

    impl Default for UnusedClient {
        fn default() -> Self {
            Self {
                origin: re_uri::Origin::test(),
            }
        }
    }

    #[async_trait::async_trait]
    impl DataframeClientAPI for UnusedClient {
        fn origin(&self) -> &re_uri::Origin {
            &self.origin
        }

        async fn get_dataset_schema(
            &mut self,
            _request: Request<GetDatasetSchemaRequest>,
        ) -> tonic::Result<Response<GetDatasetSchemaResponse>> {
            Err(Status::unimplemented("unused by test"))
        }

        async fn query_dataset(
            &mut self,
            _request: Request<QueryDatasetRequest>,
        ) -> tonic::Result<Response<tonic::codec::Streaming<QueryDatasetResponse>>> {
            Err(Status::unimplemented("unused by test"))
        }

        async fn find_chunks(
            &mut self,
            _request: Request<FindChunksRequest>,
        ) -> tonic::Result<Response<tonic::codec::Streaming<FindChunksResponse>>> {
            Err(Status::unimplemented("unused by test"))
        }

        async fn fetch_chunks(
            &mut self,
            _request: Request<FetchChunksRequest>,
        ) -> tonic::Result<Response<tonic::codec::Streaming<FetchChunksResponse>>> {
            Err(Status::unimplemented("unused by test"))
        }
    }

    /// Target partition count for the scan under test.
    const TEST_PARTITIONS: usize = 4;

    fn query_info() -> QueryInfo {
        QueryInfo {
            dataset_id: re_log_types::EntryId::new(),
            query_chunks: 0,
            query_segments: 0,
            query_layers: 0,
            query_columns: 0,
            query_entities: 0,
            query_bytes: 0,
            query_chunks_per_segment_min: 0,
            query_chunks_per_segment_max: 0,
            query_chunks_per_segment_mean: 0.0,
            query_type: QueryType::Range,
            target_partitions: TEST_PARTITIONS,
            primary_index_name: None,
            time_to_first_chunk_info: None,
            trace_id: None,
            filters_pushed_down: 0,
            filters_applied_client_side: 0,
            entity_path_narrowing_applied: false,
            filters_total: 0,
            filters_signatures: String::new(),
            filters_signatures_exact: String::new(),
            filters_signatures_inexact: String::new(),
            filters_signatures_unsupported: String::new(),
        }
    }

    /// A scan with no projection must claim *both* the ordering and the hash
    /// partitioning.
    ///
    /// The claims used to be gated differently: the ordering was made whenever
    /// the schema carried `rerun_segment_id`, but the Hash claim was gated on
    /// `projection.contains(&0)`, which is `false` for `projection: None`. So an
    /// unprojected scan — `SELECT *`, the shape most window and join plans see
    /// — declared an ordering while reporting `UnknownPartitioning`: an
    /// inconsistent pair, and a missed optimization. Both now derive from the
    /// same by-name lookup against the projected schema, so they cannot
    /// disagree.
    #[tokio::test]
    async fn unprojected_scan_claims_both_ordering_and_hash_partitioning() {
        let segment_id = ScanSegmentTableDataframe::COLUMN_RERUN_SEGMENT_ID_NAME;
        let table_schema: SchemaRef = Arc::new(Schema::new_with_metadata(
            vec![
                Field::new(segment_id, DataType::Utf8, false),
                Field::new("log_time", DataType::Int64, true),
            ],
            Default::default(),
        ));

        let exec = SegmentStreamExec::try_new(
            &table_schema,
            Some(Index::from("log_time")),
            None, // no projection: the case that used to lose the Hash claim
            TEST_PARTITIONS,
            None,
            false,
            QueryExpression::default(),
            None,
            UnusedClient::default(),
            None,
            None,
            None,
            begin_query(None, query_info(), Instant::now(), SystemTime::now()),
            vec![],
            Arc::new(NoOpObjectStoreAuthenticator::default()),
            Handle::current(),
        )
        .unwrap();

        let props = exec.properties();

        let ordering = props
            .eq_properties
            .oeq_class()
            .iter()
            .next()
            .expect("an unprojected scan should declare an output ordering");
        // Physical `Column` displays as `name@index`.
        let ordering: Vec<String> = ordering
            .iter()
            .map(|sort_expr| sort_expr.expr.to_string())
            .collect();
        assert_eq!(
            ordering,
            vec![format!("{segment_id}@0"), "log_time@1".to_owned()]
        );

        let Partitioning::Hash(exprs, num_partitions) = props.partitioning.clone() else {
            panic!(
                "expected hash partitioning, got {:?}",
                props.partitioning.clone()
            );
        };
        assert_eq!(num_partitions, TEST_PARTITIONS);
        assert_eq!(exprs.len(), 1);
        assert_eq!(exprs[0].to_string(), format!("{segment_id}@0"));
    }
}
