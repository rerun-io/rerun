pub(crate) mod fetch_plan;
pub(crate) mod segment_store;
#[cfg(test)]
mod test_utils;

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use crate::analytics::{QueryErrorKind, build_metrics_set_for_explain};
use crate::dataframe_query_common::{
    DataframeClientAPI, IndexValuesMap, PlanSummary, group_chunk_infos_by_segment_id,
    segment_belongs_to_partition, segment_stream_plan_properties,
};
use crate::pipeline::PipelineConfig;
use arrow::array::RecordBatch;
use arrow::datatypes::{Schema, SchemaRef};
use datafusion::common::{exec_datafusion_err, plan_err};
use datafusion::config::ConfigOptions;
use datafusion::error::DataFusionError;
use datafusion::execution::{SendableRecordBatchStream, TaskContext};
use datafusion::physical_expr::Partitioning;
use datafusion::physical_plan::metrics::MetricsSet;
use datafusion::physical_plan::{DisplayAs, DisplayFormatType, ExecutionPlan, PlanProperties};
use itertools::Itertools as _;
use re_dataframe::{Index, QueryExpression};
use re_types_core::SegmentId;

use re_redap_client::ApiError;

use crate::{IntoDfError as _, ObjectStoreAuthenticator};
use re_sorbet::{ColumnDescriptor, ColumnSelector};
use tokio::runtime::Handle;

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
    /// are trustworthy for emission ordering on it. When `false`, the fetch plan neither orders
    /// nor emits any segment by them: every segment buffers until complete.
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
    /// per-partition stream completes — see [`emit_snapshot_if_last_partition`].
    captured_collectors: Vec<crate::MetricsCollector>,

    /// Counts down to zero as per-partition streams complete; on the
    /// zero-transition the metrics snapshot is built and pushed to
    /// `captured_collectors`. Wrapped in an `Arc` so all streams + the plan
    /// share the same counter.
    partitions_remaining: Arc<AtomicUsize>,

    /// Latched true the first time the snapshot is sent so cancellation /
    /// late drop doesn't produce a duplicate.
    snapshot_sent: Arc<AtomicBool>,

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
    pipeline_config: PipelineConfig,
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

        crate::runtime_limits::warn_removed_v1_env_vars();
        let pipeline_config = PipelineConfig::from_env()?;

        // The output ordering of this table provider should always be rerun
        // segment ID and then time index. If the output does not have rerun
        // segment ID included, we cannot specify any output ordering.
        let props: Arc<PlanProperties> =
            segment_stream_plan_properties(&projected_schema, sort_index, num_partitions).into();

        let chunk_info = group_chunk_infos_by_segment_id(chunk_info_batches.as_slice())?;
        drop(chunk_info_batches);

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
            plan_summary,
            captured_collectors,
            partitions_remaining,
            snapshot_sent,
            object_store_auth,
            io_handle,
            pipeline_config,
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

        // Attach the remote parent context so the pipeline's spans inherit the
        // caller's trace.
        //
        // We deliberately do NOT open an `execute` tracing span here: `execute`
        // returns synchronously after spawning the pipeline (~µs), so an
        // `execute` span would be a misleading tiny leaf with the heavy
        // long-running work hidden beneath it.
        #[cfg(not(target_arch = "wasm32"))]
        let _trace_guard = attach_trace_context(self.trace_headers.as_ref());

        let chunk_infos: Vec<_> = {
            re_tracing::profile_scope!("concat_chunk_infos_per_segment");
            self.chunk_info
                .iter()
                .filter(|(segment_id, _)| {
                    segment_belongs_to_partition(segment_id, partition, self.target_partitions)
                })
                // Drop segments not referenced by `index_values`: they cannot
                // produce output, and keeping them would hide an empty
                // partition from the check below.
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
            return Ok(crate::pipeline::empty_partition_stream(
                self.projected_schema.clone(),
            ));
        }

        crate::pipeline::execute_partition(crate::pipeline::V2PartitionCtx {
            chunk_infos,
            query_expression: self.query_expression.clone(),
            index_values: self.index_values.clone(),
            projected_schema: self.projected_schema.clone(),
            limit_rows: self.limit_rows,
            starts_eligible: self.starts_eligible,
            client: self.client.clone(),
            object_store_auth: Arc::clone(&self.object_store_auth),
            io_handle: self.io_handle.clone(),
            config: self.pipeline_config,
            trace_headers: self.trace_headers.clone(),
            server_trace_id: self.server_trace_id,
            pending_analytics: self.pending_analytics.clone(),
            captured_collectors: self.captured_collectors.clone(),
            partitions_remaining: Arc::clone(&self.partitions_remaining),
            snapshot_sent: Arc::clone(&self.snapshot_sent),
        })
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
            pipeline_config: self.pipeline_config,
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
/// that governs how many partition pipelines are spawned, and they simply queue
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
    /// This is where every partition's driver runs the CPU-bound half of the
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
