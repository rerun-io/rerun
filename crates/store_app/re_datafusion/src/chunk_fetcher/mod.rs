//! Chunk fetching strategies: direct URL (HTTP Range) and gRPC.
mod auth;
mod scatter;

pub use auth::{NoOpObjectStoreAuthenticator, ObjectStoreAuthenticator};

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{error::Error as _, fmt::Write as _};

use arrow::array::{Array as _, RecordBatch};
use bytes::Bytes;
use futures::StreamExt as _;
use itertools::Itertools as _;
use tonic::IntoRequest as _;
use tracing::Instrument as _;

use re_dataframe::external::re_chunk::Chunk;
use re_protos::cloud::v1alpha1::FetchChunksRequest;
use re_protos::cloud::v1alpha1::ext::ChunkCandidatesDataframe;
use re_protos::{
    cloud::v1alpha1::ext::{
        ChunkKey, ETag, RrdChunkLocation, SOURCE_CHANGED_MESSAGE, url_strip_query,
    },
    common::v1alpha1::ext::SegmentId,
};
use re_redap_client::ApiResult;
use re_span::Span;

use crate::analytics::{DirectFetchFailureReason, PendingQueryAnalytics, TaskFetchStats};
use crate::chunk_fetcher::scatter::RangeLayout;
use crate::dataframe_query_common::{ChunkSegments, ChunksWithSegment, DataframeClientAPI};

// --- Telemetry ---

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod metrics {
    use std::sync::OnceLock;

    use opentelemetry::{KeyValue, metrics::Counter};

    struct ChunkFetchMetrics {
        /// Counts direct fetch outcomes: result = `success` | `failure`
        direct_result: Counter<u64>,

        /// Counts bytes fetched, method = `direct` | `grpc`
        bytes_fetched: Counter<u64>,

        /// Counts gRPC fetches for chunks without direct URLs
        grpc_no_direct_urls: Counter<u64>,
    }

    fn get() -> &'static ChunkFetchMetrics {
        static INSTANCE: OnceLock<ChunkFetchMetrics> = OnceLock::new();
        INSTANCE.get_or_init(|| {
            let meter = opentelemetry::global::meter("chunk_fetch");
            ChunkFetchMetrics {
                direct_result: meter
                    .u64_counter("chunk_fetch.direct.result")
                    .with_description("Direct fetch outcomes")
                    .build(),
                bytes_fetched: meter
                    .u64_counter("chunk_fetch.bytes")
                    .with_description("Bytes fetched for chunk data")
                    .with_unit("B")
                    .build(),
                grpc_no_direct_urls: meter
                    .u64_counter("chunk_fetch.grpc_no_direct_urls")
                    .with_description("gRPC fetches for chunks without direct URLs")
                    .build(),
            }
        })
    }

    /// Record when some number of bytes has been successfully fetched directly from object storage.
    pub fn record_direct_success(bytes: u64) {
        let m = get();
        m.direct_result
            .add(1, &[KeyValue::new("result", "success")]);
        m.bytes_fetched
            .add(bytes, &[KeyValue::new("method", "direct")]);
    }

    /// Record a direct fetch failure after retries were exhausted.
    pub fn record_direct_failure(reason: crate::analytics::DirectFetchFailureReason) {
        let m = get();
        m.direct_result.add(
            1,
            &[
                KeyValue::new("result", "failure"),
                KeyValue::new("reason", reason.as_str()),
            ],
        );
    }

    /// Record a gRPC fetch when no direct URLs were available in the batch.
    pub fn record_grpc_no_direct_urls(bytes: u64) {
        let m = get();
        m.grpc_no_direct_urls.add(1, &[]);
        m.bytes_fetched
            .add(bytes, &[KeyValue::new("method", "grpc")]);
    }
}

pub type SortedChunksWithSegment = (SegmentId, Vec<Chunk>);

/// Maximum size of a single merged HTTP Range request (16 MiB, matching server).
const MAX_MERGED_RANGE_SIZE: u64 = 16 * 1024 * 1024;

/// Number of times to retry direct fetch on transient errors before returning a hard error.
const DIRECT_FETCH_MAX_RETRIES: usize = 10;

/// Connect timeout for direct-URL (S3) fetches. Bounds DNS + TCP + TLS
/// setup so a hung connect cannot indefinitely hold one of the scarce
/// process-global direct-fetch permits. Mirrors the gRPC client's 10s.
const DIRECT_FETCH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Idle read timeout for direct-URL fetches: the max gap between received
/// bytes. Idle-based (not a total-request cap) so a large-but-progressing
/// merged range is never falsely cancelled, while a stalled body still
/// releases its permit.
const DIRECT_FETCH_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How long an unused connection stays in the pool before it is closed.
const DIRECT_FETCH_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Process-wide HTTP client for direct-URL (presigned object-store) chunk
/// fetches, so the connection pool stays warm across queries and partitions
/// instead of paying a cold handshake per partition.
///
/// Cloning is a cheap `Arc` bump that shares the same pool.
pub static DIRECT_FETCH_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    re_tls::install_default_crypto_provider();
    reqwest::Client::builder()
        .connect_timeout(DIRECT_FETCH_CONNECT_TIMEOUT)
        .read_timeout(DIRECT_FETCH_READ_TIMEOUT)
        .pool_idle_timeout(DIRECT_FETCH_POOL_IDLE_TIMEOUT)
        .http1_only()
        .build()
        .expect("static reqwest client config is valid")
});

/// Maximum number of `Error::source` levels to unwind when building an error
/// message. A safety bound against a pathological self-referential source chain.
const MAX_ERROR_SOURCE_DEPTH: usize = 10;

// --- Range merging types ---

/// Where a single chunk lives within a merged range response.
struct ChunkInMergedRange {
    /// Index of this chunk in the original `RecordBatch` (used to preserve ordering).
    original_row_index: usize,

    /// Byte span of this chunk within the merged response body.
    span_in_merged: Span<u64>,
}

/// A single HTTP Range request that may cover multiple adjacent chunks.
struct MergedRangeRequest {
    /// The prepared authenticated HTTP request.
    request: reqwest::Request,

    /// Absolute byte span within the file.
    file_range: Span<u64>,

    /// Individual chunks to extract from the merged response.
    chunks: Vec<ChunkInMergedRange>,

    /// Segment ID the chunks in this merged range belong to.
    segment_id: Option<SegmentId>,

    /// `ETag` the manifest registered for the source object, when known.
    expected_etag: Option<ETag>,

    /// Wall-clock registration time of the parent segment, when known.
    registration_time: Option<jiff::Timestamp>,
}

/// Discriminant on [`DirectFetchError`].
///
/// Errors of the `Generic` kind are still classified by matching on their message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectFetchErrorKind {
    Generic,
    SourceChanged,

    /// The object store rejected the request because of the client's request rate.
    Throttled,
}

impl DirectFetchErrorKind {
    /// S3 answers with 503 (`SlowDown`) when a client exceeds its request rate.
    fn from_status(status: reqwest::StatusCode) -> Self {
        match status {
            reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE => {
                Self::Throttled
            }
            _ => Self::Generic,
        }
    }
}

/// Error from a direct URL fetch attempt. Retried up to [`DIRECT_FETCH_MAX_RETRIES`] times.
#[derive(Debug)]
pub struct DirectFetchError {
    msg: String,
    retryable: bool,
    pub kind: DirectFetchErrorKind,
}

impl DirectFetchError {
    fn new(msg: String, retryable: bool) -> Self {
        Self {
            msg,
            retryable,
            kind: DirectFetchErrorKind::Generic,
        }
    }

    /// The URL's query string is stripped, since it may carry presigned credentials.
    fn with_url(msg: String, source_url: &str, retryable: bool) -> Self {
        Self::new(
            re_error::format_with_details(msg, format!("URL: {}", url_strip_query(source_url))),
            retryable,
        )
    }

    /// The error to report once every retry failed with `self`.
    ///
    /// Keeps the kind, so that e.g. throttling is still reported as throttling.
    fn after_retries(self, req_idx: usize) -> Self {
        Self {
            msg: format!(
                "request [{req_idx}] failed after {DIRECT_FETCH_MAX_RETRIES} attempts: {}",
                self.msg
            ),
            retryable: false,
            kind: self.kind,
        }
    }

    /// The source object backing this fetch has changed since the dataset was
    /// registered. Non-retryable: re-trying produces the same drift.
    fn source_changed(segment_id: Option<&SegmentId>) -> Self {
        let msg = if let Some(id) = segment_id {
            format!("{SOURCE_CHANGED_MESSAGE}: {id}")
        } else {
            SOURCE_CHANGED_MESSAGE.to_owned()
        };
        Self {
            msg,
            retryable: false,
            kind: DirectFetchErrorKind::SourceChanged,
        }
    }
}

impl std::fmt::Display for DirectFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for DirectFetchError {}

/// Returns `true` if the batch contains at least one non-null direct URL.
pub fn batch_has_any_direct_urls(batch: &RecordBatch) -> bool {
    batch
        .column_by_name(ChunkCandidatesDataframe::COLUMN_RERUN_LAYER_DIRECT_URL_NAME)
        .is_some_and(|col| col.null_count() < col.len())
}

/// Split a batch into (direct-URL rows, non-URL rows).
///
/// Either half is `None` if it would have zero rows.
pub fn split_batch_by_direct_url(
    batch: &RecordBatch,
) -> (Option<RecordBatch>, Option<RecordBatch>) {
    re_tracing::profile_function!();
    use arrow::compute::{filter_record_batch, is_not_null, not};

    let Some(url_col) =
        batch.column_by_name(ChunkCandidatesDataframe::COLUMN_RERUN_LAYER_DIRECT_URL_NAME)
    else {
        return (None, Some(batch.clone()));
    };

    let has_url = is_not_null(url_col).expect("is_not_null on direct_url column");
    let no_url = not(&has_url).expect("boolean not");

    let direct_batch = if has_url.true_count() > 0 {
        Some(filter_record_batch(batch, &has_url).expect("filter_record_batch for direct URL rows"))
    } else {
        None
    };

    let grpc_batch = if no_url.true_count() > 0 {
        Some(filter_record_batch(batch, &no_url).expect("filter_record_batch for gRPC rows"))
    } else {
        None
    };

    (direct_batch, grpc_batch)
}

/// Sum of `chunk_byte_len` values in a batch (best-effort, returns 0 on missing column).
///
/// Read as optional so that a stray null costs us that one row, rather than the whole batch:
/// this only feeds byte accounting, and silently reporting 0 bytes would be worse than
/// undercounting by a row.
pub fn batch_byte_size(batch: &RecordBatch) -> u64 {
    ChunkCandidatesDataframe::COLUMN_CHUNK_BYTE_LEN
        .optional()
        .extract(batch)
        .map_or(0, |column| column.iter().flatten().sum())
}

/// Sum of `chunk_byte_size_uncompressed` values in a batch, if the column is present.
///
/// Returns `None` when the server did not supply uncompressed sizes (older server or
/// the column was not projected).
pub fn batch_byte_size_uncompressed(batch: &RecordBatch) -> Option<u64> {
    let column = ChunkCandidatesDataframe::COLUMN_CHUNK_BYTE_SIZE_UNCOMPRESSED
        .optional()
        .extract(batch)
        .ok()?;
    Some(column.iter().flatten().sum())
}

/// Fetch a batch of chunks via direct URLs.
///
/// Individual requests are retried up to [`DIRECT_FETCH_MAX_RETRIES`] times on transient errors.
///
/// `stats` is the caller's per-task accumulator; `pending` is used only for
/// recording the one-shot terminal failure reason on the shared state.
#[tracing::instrument(level = "info", skip_all, fields(num_chunks, byte_size))]
pub async fn fetch_batch_direct(
    origin: &re_uri::Origin,
    batch: &RecordBatch,
    http_client: &reqwest::Client,
    request_counter: &AtomicU64,
    stats: &mut TaskFetchStats,
    pending: &PendingQueryAnalytics,
    object_store_auth: &dyn ObjectStoreAuthenticator,
) -> ApiResult<Vec<ChunksWithSegment>> {
    #[cfg(not(target_arch = "wasm32"))]
    let byte_size = batch_byte_size(batch);

    let span = tracing::Span::current();
    span.record("num_chunks", batch.num_rows());
    #[cfg(not(target_arch = "wasm32"))]
    span.record("byte_size", byte_size);

    match fetch_batch_via_direct_urls(
        http_client,
        batch,
        request_counter,
        stats,
        object_store_auth,
    )
    .await
    {
        Ok(chunks) => {
            #[cfg(not(target_arch = "wasm32"))]
            metrics::record_direct_success(byte_size);
            Ok(chunks)
        }
        Err(err) => {
            let reason = DirectFetchFailureReason::classify(&err);
            pending.record_direct_terminal_failure(reason);
            #[cfg(not(target_arch = "wasm32"))]
            metrics::record_direct_failure(reason);
            let kind = if reason == DirectFetchFailureReason::Throttled {
                re_redap_client::ApiErrorKind::ResourcesExhausted
            } else {
                re_redap_client::ApiErrorKind::Connection
            };
            Err(re_redap_client::ApiError::with_kind_and_source(
                origin,
                kind,
                None,
                err,
                "fetching chunks via direct URLs",
            ))
        }
    }
}

impl DirectFetchFailureReason {
    /// Classify a `DirectFetchError`.
    ///
    /// Source-changed and throttling errors are matched on the typed [`DirectFetchErrorKind`]
    /// discriminant; everything else still falls through to message
    /// pattern-matching for now.
    fn classify(err: &DirectFetchError) -> Self {
        match err.kind {
            DirectFetchErrorKind::Generic => {}
            DirectFetchErrorKind::SourceChanged => return Self::SourceChanged,
            DirectFetchErrorKind::Throttled => return Self::Throttled,
        }
        // Lowercase before substring matching: reqwest/hyper capitalize their
        // transport errors (e.g. `client error (Connect)`), so a case-sensitive
        // match would misfile connection failures as `Other`.
        let msg = err.msg.to_lowercase();
        if msg.contains("timed out") || msg.contains("timeout") {
            Self::Timeout
        } else if msg.contains("status 4") {
            Self::Http4xx
        } else if msg.contains("status 5") {
            Self::Http5xx
        } else if msg.contains("connection") || msg.contains("dns") || msg.contains("connect") {
            Self::Connection
        } else if msg.contains("decode")
            || msg.contains("from_rrd_bytes")
            || msg.contains("from_record_batch")
        {
            Self::Decode
        } else {
            Self::Other
        }
    }
}

/// Fetch a group of batches using the gRPC `FetchChunks` proxy.
pub async fn fetch_batch_group_via_grpc<T: DataframeClientAPI>(
    batch_group: &[RecordBatch],
    client: &T,
    request_counter: &AtomicU64,
    stats: &mut TaskFetchStats,
) -> ApiResult<Vec<ChunksWithSegment>> {
    let mut all_chunks = Vec::new();

    // Decode runs inside `spawn_blocking` in `re_redap_client`, so we hand it a
    // shared accumulator and fold the total into `stats` once the group is done.
    let decode_us = std::sync::Arc::new(AtomicU64::new(0));

    let origin = client.origin().clone();
    let mut client = client.clone();
    for batch in batch_group {
        let mut chunk_segments = ChunkSegments::default();
        let batch = chunk_segments.add_batch(batch).map_err(|err| {
            re_redap_client::ApiError::internal_with_source(
                &origin,
                None,
                err,
                "reading the chunks to fetch",
            )
        })?;

        request_counter.fetch_add(1, Ordering::Relaxed);
        let chunk_info: re_protos::common::v1alpha1::DataframePart = batch.clone().into();

        let fetch_chunks_request = FetchChunksRequest {
            chunk_infos: vec![chunk_info],
        };

        let mut req = fetch_chunks_request.into_request();
        req.set_timeout(re_redap_client::FETCH_CHUNKS_DEADLINE);
        let response = client
            .fetch_chunks(req)
            .instrument(tracing::trace_span!("batched_fetch_chunks"))
            .await
            .map_err(|err| {
                re_redap_client::ApiError::tonic(&origin, err, "FetchChunks request failed")
            })?;

        let response_stream = re_redap_client::ApiResponseStream::from_tonic_response(
            origin.clone(),
            response,
            "/FetchChunks",
        );

        let chunk_stream = re_redap_client::fetch_chunks_response_to_chunks(
            response_stream,
            re_redap_client::FetchedPayloads::Shared,
            Some(std::sync::Arc::clone(&decode_us)),
        );

        let batch_chunks: Vec<ApiResult<Vec<Chunk>>> = chunk_stream.collect().await;
        for chunk_result in batch_chunks {
            all_chunks.push(chunk_segments.attribute(chunk_result?));
        }
        stats.record_grpc_bytes(batch_byte_size(&batch));
    }

    stats.record_decode(Duration::from_micros(decode_us.load(Ordering::Relaxed)));

    Ok(all_chunks)
}

fn classify_http_status(status: reqwest::StatusCode) -> DirectFetchError {
    DirectFetchError {
        msg: format!("HTTP request returned status {status}"),
        retryable: status_retryable(status),
        kind: DirectFetchErrorKind::from_status(status),
    }
}

fn status_retryable(status: reqwest::StatusCode) -> bool {
    !matches!(
        status,
        reqwest::StatusCode::BAD_REQUEST
            | reqwest::StatusCode::UNAUTHORIZED
            | reqwest::StatusCode::FORBIDDEN
            | reqwest::StatusCode::METHOD_NOT_ALLOWED
    )
}

impl From<reqwest::Error> for DirectFetchError {
    fn from(err: reqwest::Error) -> Self {
        let status = err.status();
        let retryable = status.is_none_or(status_retryable);

        // Strip the query string before the URL enters any error message:
        // presigned URLs carry credentials (`X-Amz-Security-Token`, signature)
        // that must not leak into logs.
        let redacted_url = err.url().map(|u| url_strip_query(u.as_str()).to_owned());
        let err = err.without_url();

        let mut msg = match status {
            Some(status) => {
                format!("HTTP request failed with status {status}: {err}")
            }
            None => format!("HTTP request failed: {err}"),
        };

        // Walk the full source chain, not just the first level: reqwest's
        // immediate source is often an opaque wrapper (e.g. `client error
        // (Connect)`) whose own source carries the actionable OS cause
        // (`connection refused`, `operation timed out`, `no route to host`).
        // Bounded so a pathological self-referential source chain can't spin
        // forever while formatting an error.
        let mut source = err.source();
        for _ in 0..MAX_ERROR_SOURCE_DEPTH {
            let Some(cause) = source else { break };
            // If there is an error on the chain just return what we've seen so far
            if let Err(err) = write!(msg, " ({cause})") {
                re_log::debug!("Failed to append error source to message: {err}");
                break;
            }
            source = cause.source();
        }

        if let Some(url) = redacted_url {
            msg = re_error::format_with_details(msg, format!("URL: {url}"));
        }

        Self {
            msg,
            retryable,
            kind: status.map_or(
                DirectFetchErrorKind::Generic,
                DirectFetchErrorKind::from_status,
            ),
        }
    }
}

// --- Range merging helpers (ported from rrd_mapper.rs) ---

/// Returns the optimal gap size for merging adjacent byte ranges.
/// Uses 25% of average chunk size — merging across a gap "wastes" at most 25% extra bandwidth.
fn calculate_optimal_gap_size(ranges: &[Span<u64>]) -> u64 {
    if ranges.len() < 2 {
        return 0;
    }
    let avg_chunk_size: f64 =
        ranges.iter().map(|span| span.len as f64).sum::<f64>() / ranges.len() as f64;
    (avg_chunk_size * 0.25) as u64
}

/// Merge adjacent byte ranges for a single URL into fewer, larger HTTP Range requests.
///
/// Ranges are merged when the gap between them is <= `max_gap_size` and the resulting
/// merged range does not exceed [`MAX_MERGED_RANGE_SIZE`].
fn merge_ranges_for_url(
    http_client: &reqwest::Client,
    url: &str,
    mut chunks: Vec<(usize, Span<u64>)>, // (original_row_index, byte span in file)
    max_gap_size: u64,
    segment_id: Option<SegmentId>,
    expected_etag: Option<ETag>,
    registration_time: Option<jiff::Timestamp>,
) -> Result<Vec<MergedRangeRequest>, DirectFetchError> {
    if chunks.is_empty() {
        return Ok(vec![]);
    }

    // Sort by offset
    chunks.sort_by_key(|&(_, span)| span.start);
    // Deduplicate ranges with same offset, keeping the first one
    chunks.dedup_by_key(|(_, span)| span.start);

    let mut merged_ranges = Vec::new();
    let (first_row, first_span) = chunks[0];
    let mut current_span = first_span;
    let mut chunk_infos = vec![ChunkInMergedRange {
        original_row_index: first_row,
        span_in_merged: Span::from_start_len(0, first_span.len),
    }];

    for (row_idx, span) in chunks.into_iter().skip(1) {
        // Every chunk is a self-contained message, so two chunks can never share bytes.
        let Some(gap_size) = span.start.checked_sub(current_span.end()) else {
            let segment = segment_id.as_ref().map_or("unknown", |id| id.as_str());
            return Err(DirectFetchError::with_url(
                format!(
                    "manifest chunks overlap: a chunk at {span:?} starts before the previous one ends at byte {} (segment {segment})",
                    current_span.end(),
                ),
                url,
                false,
            ));
        };

        // What the merged range would become (chunks are sorted, so the start stays)
        let candidate = current_span.union(span);

        let should_merge = gap_size <= max_gap_size && candidate.len <= MAX_MERGED_RANGE_SIZE;

        if should_merge {
            chunk_infos.push(ChunkInMergedRange {
                original_row_index: row_idx,
                span_in_merged: Span::from_start_len(span.start - current_span.start, span.len),
            });
            current_span = candidate;
        } else {
            merged_ranges.push(MergedRangeRequest {
                request: build_range_request(
                    http_client,
                    url,
                    current_span,
                    expected_etag.as_ref(),
                )?,
                file_range: current_span,
                chunks: chunk_infos,
                segment_id: segment_id.clone(),
                expected_etag: expected_etag.clone(),
                registration_time,
            });

            current_span = span;
            chunk_infos = vec![ChunkInMergedRange {
                original_row_index: row_idx,
                span_in_merged: Span::from_start_len(0, span.len),
            }];
        }
    }

    // Don't forget the last range
    merged_ranges.push(MergedRangeRequest {
        request: build_range_request(http_client, url, current_span, expected_etag.as_ref())?,
        file_range: current_span,
        chunks: chunk_infos,
        segment_id,
        expected_etag,
        registration_time,
    });

    Ok(merged_ranges)
}

fn build_range_request(
    http_client: &reqwest::Client,
    url: &str,
    file_range: Span<u64>,
    expected_etag: Option<&ETag>,
) -> Result<reqwest::Request, DirectFetchError> {
    // `Range` headers are inclusive, so an empty span has no end to ask for.
    let Some(range_end) = file_range.end().checked_sub(1) else {
        return Err(DirectFetchError::new(
            "refusing to fetch an empty byte range".to_owned(),
            false,
        ));
    };
    let range_start = file_range.start;

    let mut request = http_client
        .get(url)
        .header("Range", format!("bytes={range_start}-{range_end}"));

    // If-Match header to detect manifest drift at the source.
    if let Some(etag) = expected_etag.and_then(ETag::as_if_match) {
        request = request.header(reqwest::header::IF_MATCH, etag);
    }

    request
        .build()
        .map_err(|err| DirectFetchError::new(format!("Request builder error: {err}"), false))
}

/// Calculate adaptive concurrency based on range sizes and total data volume.
///
/// Small ranges are latency-bound (high concurrency helps), large ranges are
/// bandwidth-bound (fewer concurrent requests avoids contention).
fn calculate_adaptive_concurrency(ranges: &[Span<u64>]) -> usize {
    if ranges.is_empty() {
        return 1;
    }
    let total_range_size: usize = ranges.iter().map(|span| span.len as usize).sum();
    let avg_range_size = total_range_size / ranges.len();

    // Factor 1: range size determines base concurrency
    let base_concurrency = if avg_range_size <= 128 * 1024 {
        130
    } else if avg_range_size <= 2 * 1024 * 1024 {
        90
    } else {
        30
    };

    // Factor 2: memory pressure limiter based on total data
    let memory_limit = if total_range_size <= 50 * 1024 * 1024 {
        base_concurrency
    } else if total_range_size <= 200 * 1024 * 1024 {
        25
    } else {
        8
    };

    base_concurrency.min(memory_limit)
}

/// Decode a single chunk from raw RRD bytes (protobuf-encoded `ArrowMsg`).
///
/// An uncompressed chunk keeps `bytes` alive, so it should be the chunk's own buffer rather than
/// a slice of something larger (see [`re_protos::common::v1alpha1::ext::record_batch_from_ipc_bytes`]).
#[tracing::instrument(level = "debug", skip_all)]
fn decode_chunk_from_bytes(bytes: Bytes) -> Result<Chunk, DirectFetchError> {
    re_tracing::profile_function!();
    use re_log_encoding::Decodable as _;
    let raw_msg = Option::<re_protos::log_msg::v1alpha1::log_msg::Msg>::from_rrd_bytes(bytes)
        .map_err(|err| DirectFetchError::new(format!("Msg::from_rrd_bytes failed: {err}"), false))?
        .ok_or_else(|| DirectFetchError::new("empty msg".to_owned(), false))?;
    let re_protos::log_msg::v1alpha1::log_msg::Msg::ArrowMsg(arrow_msg) = raw_msg else {
        return Err(DirectFetchError::new("invalid msg type".to_owned(), false));
    };

    use re_log_encoding::ToApplication as _;
    let app_msg = arrow_msg.to_application(()).map_err(|err| {
        DirectFetchError::new(format!("ArrowMsg::to_application() failed: {err}"), false)
    })?;

    Chunk::from_arrow_msg(&app_msg).map_err(|err| {
        DirectFetchError::new(format!("Chunk::from_record_batch failed: {err}"), false)
    })
}

/// Fetches chunks for a single request batch using direct URLs and HTTP Range requests.
///
/// Adjacent byte ranges targeting the same URL are merged into larger HTTP Range requests
/// to reduce round-trips. Concurrency is adapted based on range sizes and total data volume.
/// The bytes at those offsets are protobuf-encoded `ArrowMsg` payloads
/// (the 16-byte `MessageHeader` has already been excluded from the manifest offsets).
#[tracing::instrument(
    level = "info",
    skip_all,
    fields(num_chunks, num_merged_requests, concurrency)
)]
async fn fetch_batch_via_direct_urls(
    http_client: &reqwest::Client,
    batch: &RecordBatch,
    request_counter: &AtomicU64,
    stats: &mut TaskFetchStats,
    object_store_auth: &dyn ObjectStoreAuthenticator,
) -> Result<Vec<ChunksWithSegment>, DirectFetchError> {
    let column = |err: quiver::Error| DirectFetchError::new(err.to_string(), false);

    let mut chunk_segments = ChunkSegments::default();
    let batch = &chunk_segments
        .add_batch(batch)
        .map_err(|err| DirectFetchError::new(err.to_string(), false))?;

    // The fetchable URL comes from `direct_url` (presigned `https://`),
    // populated by the server. `chunk_key` carries the canonical source URL
    // (e.g. `s3://`) plus per-source-object metadata (etag, registration_time)
    // used here purely for drift detection — never as the transport URL.
    let chunk_keys = ChunkCandidatesDataframe::COLUMN_CHUNK_KEY
        .extract(batch)
        .map_err(column)?;
    let direct_urls = ChunkCandidatesDataframe::COLUMN_RERUN_LAYER_DIRECT_URL
        .extract(batch)
        .map_err(column)?;
    // Segment IDs are required on QueryDatasetResponse, but treat them as
    // optional here: we use them purely for diagnostic logging on the decode
    // failure path, and a missing column should never break the fetch path.
    let segment_ids = ChunkCandidatesDataframe::COLUMN_CHUNK_SEGMENT_ID
        .extract(batch)
        .ok();

    let num_rows = batch.num_rows();

    // Step 1: Group chunks by URL and collect all ranges for gap/concurrency calculations.
    // ETag and registration_time are per-source-object (per URL), so all rows
    // sharing a URL share both, and we stash them once on first sight.
    struct UrlGroup {
        ranges: Vec<(usize, Span<u64>)>,
        segment_id: Option<SegmentId>,
        expected_etag: Option<ETag>,
        registration_time: Option<jiff::Timestamp>,
    }
    let mut url_groups: BTreeMap<String, UrlGroup> = BTreeMap::new();
    let mut all_ranges: Vec<Span<u64>> = Vec::with_capacity(num_rows);

    // `chunk_key` is non-nullable, so `extract` has already rejected any nulls there.
    for (i, (chunk_key, direct_url)) in std::iter::zip(&chunk_keys, &direct_urls).enumerate() {
        let Some(direct_url) = direct_url else {
            return Err(DirectFetchError::new(
                format!("null direct_url at row {i}"),
                false,
            ));
        };
        let chunk_key = ChunkKey::try_from(chunk_key).map_err(|err| {
            DirectFetchError::new(
                format!("failed to decode chunk_key at row {i}: {err}"),
                false,
            )
        })?;
        let rrd_location =
            RrdChunkLocation::try_from(chunk_key.location.as_slice()).map_err(|err| {
                DirectFetchError::new(
                    format!("failed to decode RrdChunkLocation at row {i}: {err}"),
                    false,
                )
            })?;

        let url = direct_url.to_owned();

        url_groups
            .entry(url)
            .or_insert_with(|| UrlGroup {
                ranges: Vec::new(),
                segment_id: segment_ids.as_ref().map(|col| col.value_owned(i)),
                expected_etag: chunk_key.etag,
                registration_time: chunk_key.registration_time,
            })
            .ranges
            .push((i, rrd_location.byte_span));
        all_ranges.push(rrd_location.byte_span);
    }

    // Step 2: Merge adjacent ranges per URL.
    let max_gap_size = calculate_optimal_gap_size(&all_ranges);
    let mut merged_requests: Vec<MergedRangeRequest> = url_groups
        .into_iter()
        .map(|(url, group)| {
            merge_ranges_for_url(
                http_client,
                &url,
                group.ranges,
                max_gap_size,
                group.segment_id,
                group.expected_etag,
                group.registration_time,
            )
        })
        .flatten_ok()
        .try_collect()?;

    // Step 3: Calculate adaptive concurrency from original (un-merged) ranges.
    let concurrency = calculate_adaptive_concurrency(&all_ranges);

    let span = tracing::Span::current();
    span.record("num_chunks", num_rows);
    span.record("num_merged_requests", merged_requests.len());
    span.record("concurrency", concurrency);

    stats.record_direct_ranges(all_ranges.len() as u64, merged_requests.len() as u64);

    re_log::debug!(
        "Range merging: {num_rows} chunks → {} merged requests, concurrency={concurrency}",
        merged_requests.len()
    );

    // Step 4: Inject auth into the HTTP requests
    object_store_auth
        .authenticate_requests(&mut merged_requests.iter_mut().map(|req| &mut req.request))
        .map_err(|err| {
            DirectFetchError::new(format!("could not authenticate requests: {err}"), false)
        })?;

    // Step 5: Fetch merged ranges concurrently and extract individual chunks.
    //
    // Each inner future owns its own `TaskFetchStats` so nothing touches a
    // shared cache line across threads during the retry-heavy hot path. The
    // per-future buffers are merged into the outer task's accumulator below.
    let fetches = merged_requests
        .into_iter()
        .enumerate()
        .map(|(req_idx, request)| {
            async move {
                request_counter.fetch_add(1, Ordering::Relaxed);
                let mut local_stats = TaskFetchStats::default();
                let useful_bytes = request
                    .chunks
                    .iter()
                    .map(|chunk| chunk.span_in_merged.len)
                    .sum();
                re_log::debug!(
                    "Merged fetch [{req_idx}]: {file_range:?} ({} chunks)",
                    request.chunks.len(),
                    file_range = request.file_range,
                );

                // Backoff matching gRPC retry settings: base 100ms, max 3s, full jitter (`[0, base)`).
                let mut backoff_gen = re_backoff::BackoffGenerator::new(
                    Duration::from_millis(100),
                    Duration::from_secs(3),
                )
                .expect("base is less than max");

                let mut last_err: Option<DirectFetchError> = None;
                for attempt in 1..=DIRECT_FETCH_MAX_RETRIES {
                    if last_err.is_some() {
                        let backoff = backoff_gen.gen_next();
                        let jittered = backoff.jittered();
                        re_log::debug!(
                            "Direct fetch [{req_idx}] retry attempt {attempt}/{DIRECT_FETCH_MAX_RETRIES} after {jittered:?}"
                        );
                        if attempt == 2 {
                            // Count this merged request as "needed a retry" on the first retry only.
                            local_stats.record_direct_request_was_retried();
                        }
                        local_stats.record_direct_retry(jittered, attempt as u64);
                        backoff.sleep().await;
                    }

                    let fetch_result = fetch_merged_range(http_client, &request).await;
                    if let Err(err) = &fetch_result
                        && err.kind == DirectFetchErrorKind::Throttled
                    {
                        local_stats.record_direct_throttled();
                    }

                    match fetch_result {
                        Ok((results, decode_elapsed)) => {
                            if attempt > 1 {
                                re_log::debug!(
                                    "Direct fetch [{req_idx}] succeeded on attempt {attempt}"
                                );
                            }
                            local_stats.record_direct_bytes(useful_bytes);
                            local_stats.record_decode(decode_elapsed);
                            return (Ok(results), local_stats);
                        }
                        Err(err) if err.retryable => {
                            re_log::debug!(
                                "Direct fetch [{req_idx}] failure (attempt {attempt}/{DIRECT_FETCH_MAX_RETRIES}): {err}"
                            );
                            last_err = Some(err);
                        }
                        Err(err) => {
                            re_log::error!(
                                "Non-retryable direct fetch failure on attempt {attempt}: {err}"
                            );
                            return (Err(err), local_stats);
                        }
                    }
                }

                let err = last_err.expect("at least one attempt was made");
                (Err(err.after_retries(req_idx)), local_stats)
            }
            .instrument(tracing::info_span!(
                "direct_fetch_request",
                req = req_idx,
                bytes = tracing::field::Empty
            ))
        });

    // Fold every inner buffer into the outer task's accumulator before we bail
    // on the first error — we want stats from successful fetches preserved.
    let mut all_chunks: Vec<DecodedChunk> = Vec::new();
    let mut first_err: Option<DirectFetchError> = None;
    async {
        let mut stream = futures::stream::iter(fetches).buffer_unordered(concurrency);
        while let Some((result, local_stats)) = stream.next().await {
            stats.merge_from(local_stats);
            match result {
                Ok(chunks) => all_chunks.extend(chunks),
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
    }
    .instrument(tracing::info_span!("direct_fetch_all"))
    .await;
    if let Some(err) = first_err {
        return Err(err);
    }

    // Step 6: Reassemble in original row order.
    let ordered = chunk_segments.attribute_in_row_order(all_chunks);

    Ok(vec![ordered])
}

/// A decoded chunk, with the index of its row in the request batch.
type DecodedChunk = (usize, Chunk);

/// Returns the decoded chunks plus the CPU time spent decoding them (the
/// network permit has already been released, so this is pure decode cost).
async fn fetch_merged_range(
    http_client: &reqwest::Client,
    request: &MergedRangeRequest,
) -> Result<(Vec<DecodedChunk>, Duration), DirectFetchError> {
    let MergedRangeRequest {
        request,
        file_range,
        chunks,
        segment_id,
        expected_etag,
        registration_time,
    } = request;
    let request = request
        .try_clone()
        .expect("Request should always be cloneable");
    let file_range = *file_range;
    let segment_id = segment_id.as_ref();
    let expected_etag = expected_etag.as_ref();
    let registration_time = *registration_time;

    let layout =
        RangeLayout::new(chunks.iter().map(|chunk| &chunk.span_in_merged)).map_err(|err| {
            DirectFetchError::with_url(
                format!("invalid merged range: {err}"),
                request.url().as_str(),
                false,
            )
        })?;
    re_log::debug_assert_eq!(layout.total_len() as u64, file_range.len);

    // The direct-fetch concurrency permit lives inside `fetch_merged_range_bytes`
    // and is released when it returns — decoding below runs uncapped.
    let FetchedRange {
        chunk_bytes,
        returned_etag,
        last_modified,
        source_url,
    } = fetch_merged_range_bytes(http_client, request, file_range.start, layout, segment_id)
        .await?;

    tracing::Span::current().record("bytes", file_range.len);
    re_log::debug_assert_eq!(chunk_bytes.len(), chunks.len());

    // Time the decode/decompress work — the network transfer already
    // completed above, so this isolates CPU-bound decode cost.
    let decode_start = Instant::now();
    let decoded: Vec<DecodedChunk> = std::iter::zip(chunks, chunk_bytes)
        .map(|(info, bytes)| {
            re_log::debug_assert_eq!(info.span_in_merged.len, bytes.len() as u64);
            match decode_chunk_from_bytes(bytes) {
                Ok(chunk) => Ok((info.original_row_index, chunk)),
                Err(err) => {
                    let logged_url = url_strip_query(source_url.as_str());
                    let drifted = match (expected_etag, returned_etag.as_ref()) {
                        (Some(want), Some(got)) => !want.matches(got),
                        _ => false,
                    };
                    re_log::error!(
                        segment_id = segment_id.map(|s| s.as_str()).unwrap_or("unknown"),
                        url = logged_url,
                        range_start = file_range.start,
                        range_len = file_range.len,
                        chunk_offset = info.span_in_merged.start,
                        chunk_length = info.span_in_merged.len,
                        expected_etag = ?expected_etag,
                        actual_etag = ?returned_etag,
                        object_last_modified = ?last_modified,
                        registration_time = ?registration_time,
                        drifted,
                        %err,
                        "failed decoding bytes from direct fetch",
                    );
                    Err(if drifted {
                        DirectFetchError::source_changed(segment_id)
                    } else {
                        err
                    })
                }
            }
        })
        .try_collect()?;
    Ok((decoded, decode_start.elapsed()))
}

/// The undecoded bytes and metadata of a fetched merged range.
struct FetchedRange {
    /// One buffer per chunk, in [`MergedRangeRequest::chunks`] order.
    chunk_bytes: Vec<Bytes>,

    /// `ETag` returned by the source, captured for decode-failure attribution
    /// (RR-4549): compared against `expected_etag` if a chunk fails to decode.
    returned_etag: Option<ETag>,

    /// `Last-Modified` returned by the source, logged alongside on decode failure.
    last_modified: Option<String>,

    /// The URL the range was fetched from.
    source_url: reqwest::Url,
}

/// Fetch a merged byte range over HTTP, without decoding it.
///
/// Acquires the process-wide direct-fetch concurrency permit and holds it for
/// the network transfer only: the permit drops when this function returns, so
/// the caller's decoding runs uncapped.
async fn fetch_merged_range_bytes(
    http_client: &reqwest::Client,
    request: reqwest::Request,
    range_start: u64,
    layout: RangeLayout,
    segment_id: Option<&SegmentId>,
) -> Result<FetchedRange, DirectFetchError> {
    let _permit = crate::pipeline_budget::direct_fetch_semaphore()
        .acquire()
        .await
        .expect("direct-fetch semaphore is never closed");

    let response = http_client.execute(request).await?;

    if response.status() == reqwest::StatusCode::PRECONDITION_FAILED {
        return Err(DirectFetchError::source_changed(segment_id));
    }

    if !response.status().is_success() {
        return Err(classify_http_status(response.status()));
    }

    let returned_etag: Option<ETag> = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(ETag::new);
    let last_modified = response
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let source_url = response.url().clone();

    // A server that ignores `Range` answers `200` with the whole object, which lines up with
    // the requested bytes only when the range starts at the beginning of the object.
    // Asking again gets the same answer, and skipping to the range could mean downloading
    // most of a large object, so this is a non-retryable error.
    if response.status() == reqwest::StatusCode::OK && range_start != 0 {
        return Err(DirectFetchError::with_url(
            format!(
                "server ignored the Range header: got 200 OK for a range starting at byte {range_start}"
            ),
            source_url.as_str(),
            false,
        ));
    }

    // A body of the wrong length means the server did not honor the range: a short one is
    // worth retrying, a long one will not get better.
    let body_error = |err: &dyn std::error::Error, retryable: bool| {
        DirectFetchError::with_url(
            format!("failed to read body: {err}"),
            source_url.as_str(),
            retryable,
        )
    };

    if let Some(content_length) = response.content_length() {
        layout
            .check_content_length(content_length)
            .map_err(|err| body_error(&err, false))?;
    }

    let chunk_bytes = {
        let mut sink = layout.sink();
        let mut stream = response.bytes_stream();
        while let Some(frame) = stream.next().await {
            let src = frame.map_err(|err| body_error(&err, true))?;
            sink.write(&src).map_err(|err| body_error(&err, false))?;
        }
        sink.finish().map_err(|err| body_error(&err, true))?
    };

    Ok(FetchedRange {
        chunk_bytes,
        returned_etag,
        last_modified,
        source_url,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use re_protos::cloud::v1alpha1::{
        FetchChunksResponse, FindChunksRequest, FindChunksResponse, GetDatasetSchemaRequest,
        GetDatasetSchemaResponse, QueryDatasetRequest, QueryDatasetResponse,
    };
    use tonic::codec::DecodeBuf;
    use tonic::{Request, Response, Status};

    use super::*;

    #[derive(Clone, Debug)]
    struct TestFetchClient {
        origin: re_uri::Origin,
        calls: Arc<AtomicU64>,
        fail_on_call: u64,
    }

    impl Default for TestFetchClient {
        fn default() -> Self {
            Self {
                origin: re_uri::Origin::test(),
                calls: Arc::default(),
                fail_on_call: 0,
            }
        }
    }

    #[derive(Debug)]
    struct EmptyDecoder;

    impl tonic::codec::Decoder for EmptyDecoder {
        type Item = FetchChunksResponse;
        type Error = Status;

        fn decode(&mut self, _src: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Self::Error> {
            Ok(None)
        }
    }

    #[async_trait::async_trait]
    impl DataframeClientAPI for TestFetchClient {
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
            let call = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
            if call == self.fail_on_call {
                return Err(Status::unavailable("injected fetch failure"));
            }
            let streaming = Request::new(tonic::codec::Streaming::new_request(
                EmptyDecoder,
                String::new(),
                None,
                None,
            ))
            .into_inner();
            Ok(Response::new(streaming))
        }
    }

    #[tokio::test]
    async fn grpc_request_metrics_count_calls_before_an_error() {
        let batch = RecordBatch::new_empty(ChunkCandidatesDataframe::min_schema().into());
        let batches = [batch.clone(), batch];
        let client = TestFetchClient {
            fail_on_call: 1,
            ..Default::default()
        };
        let calls = Arc::clone(&client.calls);
        let request_counter = AtomicU64::new(0);
        let mut stats = TaskFetchStats::default();

        let result =
            fetch_batch_group_via_grpc(&batches, &client, &request_counter, &mut stats).await;

        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(request_counter.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn grpc_request_metrics_count_every_successful_call() {
        let batch = RecordBatch::new_empty(ChunkCandidatesDataframe::min_schema().into());
        let batches = [batch.clone(), batch];
        let client = TestFetchClient::default();
        let calls = Arc::clone(&client.calls);
        let request_counter = AtomicU64::new(0);
        let mut stats = TaskFetchStats::default();

        let result =
            fetch_batch_group_via_grpc(&batches, &client, &request_counter, &mut stats).await;

        assert!(result.is_ok());
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(request_counter.load(Ordering::Relaxed), 2);
    }

    fn reason(msg: &str) -> DirectFetchFailureReason {
        DirectFetchFailureReason::classify(&DirectFetchError::new(msg.to_owned(), false))
    }

    #[test]
    fn classifies_hyper_connect_as_connection() {
        // reqwest/hyper capitalize the transport error kind — the exact shape
        // seen in the field. Must classify as `Connection`, not `Other`.
        assert_eq!(
            reason(
                "HTTP request failed: error sending request for url (https://x) \
                 (client error (Connect))"
            ),
            DirectFetchFailureReason::Connection,
        );
        // Deeper OS cause now appended by the source-chain walk.
        assert_eq!(
            reason("HTTP request failed: … (tcp connect error: Connection refused (os error 111))"),
            DirectFetchFailureReason::Connection,
        );
    }

    #[test]
    fn classifies_timeout_regardless_of_case() {
        assert_eq!(
            reason("operation Timeout"),
            DirectFetchFailureReason::Timeout
        );
        assert_eq!(
            reason("request timed out"),
            DirectFetchFailureReason::Timeout
        );
    }

    #[test]
    fn classifies_http_status() {
        assert_eq!(
            reason("HTTP request returned status 404 Not Found"),
            DirectFetchFailureReason::Http4xx,
        );
        assert_eq!(
            reason("HTTP request returned status 500 Internal Server Error"),
            DirectFetchFailureReason::Http5xx,
        );
    }

    /// S3 throttles with 503, so that must not count as a server error.
    #[test]
    fn classifies_throttling() {
        let reason = |status| DirectFetchFailureReason::classify(&classify_http_status(status));
        assert_eq!(
            reason(reqwest::StatusCode::TOO_MANY_REQUESTS),
            DirectFetchFailureReason::Throttled
        );
        assert_eq!(
            reason(reqwest::StatusCode::SERVICE_UNAVAILABLE),
            DirectFetchFailureReason::Throttled
        );
        assert_eq!(
            reason(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
            DirectFetchFailureReason::Http5xx
        );
    }

    /// Throttling is retried, so it is only ever reported after the retries ran out.
    #[test]
    fn throttling_survives_running_out_of_retries() {
        let err = classify_http_status(reqwest::StatusCode::SERVICE_UNAVAILABLE).after_retries(0);
        assert_eq!(
            DirectFetchFailureReason::classify(&err),
            DirectFetchFailureReason::Throttled
        );
        assert!(!err.retryable);
    }

    /// Serves `response` to a single connection, written in a few pieces so the body
    /// arrives as more than one frame when the client reads it promptly.
    async fn serve_once(response: Vec<u8>) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    return;
                }
                request.extend_from_slice(&buf[..n]);
            }
            for piece in response.chunks(response.len().div_ceil(3).max(1)) {
                socket.write_all(piece).await.unwrap();
                socket.flush().await.unwrap();
                tokio::task::yield_now().await;
            }
            socket.shutdown().await.ok();
        });
        format!("http://{addr}/segment.rrd")
    }

    fn http_response(status: &str, body: &[u8]) -> Vec<u8> {
        let mut response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        response
    }

    fn get(url: &str) -> reqwest::Request {
        reqwest::Client::new().get(url).build().unwrap()
    }

    fn layout(spans: &[(u64, u64)]) -> RangeLayout {
        let spans: Vec<_> = spans
            .iter()
            .map(|&(start, len)| Span::from_start_len(start, len))
            .collect();
        RangeLayout::new(spans.iter()).unwrap()
    }

    /// A `Transfer-Encoding: chunked` response, which has no `Content-Length` to check up front.
    fn chunked_http_response(status: &str, body: &[u8]) -> Vec<u8> {
        let mut response = format!(
            "HTTP/1.1 {status}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        response.extend_from_slice(b"\r\n0\r\n\r\n");
        response
    }

    async fn fetch(
        url: &str,
        range_start: u64,
        spans: &[(u64, u64)],
    ) -> Result<FetchedRange, DirectFetchError> {
        fetch_merged_range_bytes(
            &reqwest::Client::new(),
            get(url),
            range_start,
            layout(spans),
            None,
        )
        .await
    }

    #[tokio::test]
    async fn merged_range_body_is_split_per_chunk_without_gaps() {
        let url = serve_once(http_response("206 Partial Content", b"abc__defg")).await;

        let fetched = fetch(&url, 100, &[(0, 3), (5, 4)]).await.unwrap();

        assert_eq!(fetched.chunk_bytes, [&b"abc"[..], &b"defg"[..]]);
    }

    #[tokio::test]
    async fn short_merged_range_body_is_retryable() {
        let url = serve_once(http_response("206 Partial Content", b"abc__de")).await;

        let err = fetch(&url, 100, &[(0, 3), (5, 4)]).await.err().unwrap();

        assert!(err.retryable, "{err:?}");
        assert!(err.msg.contains("body ended after 7 of 9 bytes"), "{err:?}");
    }

    /// A range at the start of the object lines up with a `200` body, but only if the
    /// object is no longer than the range.
    #[tokio::test]
    async fn ok_response_for_a_range_at_the_start_of_the_object() {
        let url = serve_once(http_response("200 OK", b"abc__defg")).await;
        let fetched = fetch(&url, 0, &[(0, 3), (5, 4)]).await.unwrap();
        assert_eq!(fetched.chunk_bytes, [&b"abc"[..], &b"defg"[..]]);

        let url = serve_once(http_response("200 OK", b"abc__defg_rest_of_object")).await;
        let err = fetch(&url, 0, &[(0, 3), (5, 4)]).await.err().unwrap();
        assert!(!err.retryable, "{err:?}");
        assert!(
            err.msg.contains("longer than the 9 requested bytes"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn ok_response_for_a_range_past_the_start_is_not_retryable() {
        let url = serve_once(http_response("200 OK", b"whole object")).await;

        let err = fetch(&url, 100, &[(0, 3)]).await.err().unwrap();

        assert!(!err.retryable, "{err:?}");
        assert!(err.msg.contains("ignored the Range header"), "{err:?}");
    }

    #[tokio::test]
    async fn chunked_body_longer_than_the_range_is_not_retryable() {
        let url = serve_once(chunked_http_response("206 Partial Content", b"abc__defg_")).await;

        let err = fetch(&url, 100, &[(0, 3), (5, 4)]).await.err().unwrap();

        assert!(!err.retryable, "{err:?}");
        assert!(
            err.msg.contains("longer than the 9 requested bytes"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn precondition_failed_is_source_changed() {
        let url = serve_once(http_response("412 Precondition Failed", b"")).await;

        let err = fetch(&url, 100, &[(0, 3)]).await.err().unwrap();

        assert_eq!(err.kind, DirectFetchErrorKind::SourceChanged);
    }

    fn merge(spans: &[(u64, u64)], max_gap_size: u64) -> Result<Vec<Span<u64>>, DirectFetchError> {
        let chunks = spans
            .iter()
            .enumerate()
            .map(|(row, &(start, len))| (row, Span::from_start_len(start, len)))
            .collect();
        let merged = merge_ranges_for_url(
            &reqwest::Client::new(),
            "http://127.0.0.1:9/segment.rrd?X-Sig=secret",
            chunks,
            max_gap_size,
            None,
            None,
            None,
        )?;
        Ok(merged.iter().map(|request| request.file_range).collect())
    }

    #[test]
    fn merging_keeps_adjacent_chunks_together() {
        let merged = merge(&[(10, 5), (0, 10), (20, 5)], 5).unwrap();
        assert_eq!(merged, [Span::from_start_len(0, 25)]);

        let merged = merge(&[(10, 5), (0, 10), (20, 5)], 0).unwrap();
        assert_eq!(
            merged,
            [Span::from_start_len(0, 15), Span::from_start_len(20, 5)]
        );
    }

    #[test]
    fn merging_rejects_overlapping_chunks() {
        for spans in [&[(0, 10), (5, 10)][..], &[(0, 10), (2, 3)][..]] {
            for max_gap_size in [0, u64::MAX] {
                let err = merge(spans, max_gap_size).err().unwrap();
                assert!(!err.retryable, "{err:?}");
                assert!(err.msg.contains("manifest chunks overlap"), "{err:?}");
                assert!(!err.msg.contains("secret"), "{err:?}");
            }
        }
    }

    fn test_chunk(value: i64) -> Chunk {
        use arrow::array::{ArrayRef, Int64Array};
        use re_dataframe::external::re_chunk::RowId;

        let array: ArrayRef = Arc::new(Int64Array::from(vec![value]));
        Chunk::builder(re_log_types::EntityPath::from("/test"))
            .with_row(
                RowId::new(),
                re_log_types::TimePoint::STATIC,
                [(re_types_core::ComponentDescriptor::partial("value"), array)],
            )
            .build()
            .unwrap()
    }

    /// The bytes a manifest span points at: the message header plus the uncompressed `ArrowMsg`.
    fn encode_chunk(chunk: &Chunk) -> Vec<u8> {
        use re_log_encoding::{Encodable as _, ToTransport as _};

        let store_id = re_log_types::StoreId::new(
            re_log_types::StoreKind::Recording,
            "test_app",
            "segment".to_owned(),
        );
        let arrow_msg = chunk
            .to_arrow_msg()
            .unwrap()
            .to_transport((store_id, re_log_encoding::Compression::Off))
            .unwrap();
        let mut out = Vec::new();
        re_protos::log_msg::v1alpha1::log_msg::Msg::ArrowMsg(arrow_msg)
            .to_rrd_bytes(&mut out)
            .unwrap();
        out
    }

    fn merged_request(
        url: &str,
        file_range: Span<u64>,
        chunks: Vec<ChunkInMergedRange>,
    ) -> MergedRangeRequest {
        MergedRangeRequest {
            request: get(url),
            file_range,
            chunks,
            segment_id: None,
            expected_etag: None,
            registration_time: None,
        }
    }

    #[tokio::test]
    async fn merged_range_decodes_each_chunk_with_its_row() {
        let (first, second) = (test_chunk(1), test_chunk(2));
        let (first_bytes, second_bytes) = (encode_chunk(&first), encode_chunk(&second));
        let gap = b"not part of any chunk";

        let mut body = first_bytes.clone();
        body.extend_from_slice(gap);
        body.extend_from_slice(&second_bytes);
        let url = serve_once(http_response("206 Partial Content", &body)).await;

        let second_start = (first_bytes.len() + gap.len()) as u64;
        let request = merged_request(
            &url,
            Span::from_start_len(100, body.len() as u64),
            vec![
                ChunkInMergedRange {
                    original_row_index: 7,
                    span_in_merged: Span::from_start_len(0, first_bytes.len() as u64),
                },
                ChunkInMergedRange {
                    original_row_index: 3,
                    span_in_merged: Span::from_start_len(second_start, second_bytes.len() as u64),
                },
            ],
        );

        let (decoded, _) = fetch_merged_range(&reqwest::Client::new(), &request)
            .await
            .unwrap();

        let decoded: Vec<_> = decoded
            .iter()
            .map(|(row, chunk)| (*row, chunk.id()))
            .collect();
        assert_eq!(decoded, [(7, first.id()), (3, second.id())]);
    }

    /// The layout is checked before anything is sent, so the URL is never contacted.
    #[tokio::test]
    async fn overlapping_chunks_are_rejected_before_fetching() {
        let request = merged_request(
            "http://127.0.0.1:9/never-contacted.rrd",
            Span::from_start_len(0, 8),
            vec![
                ChunkInMergedRange {
                    original_row_index: 0,
                    span_in_merged: Span::from_start_len(0, 5),
                },
                ChunkInMergedRange {
                    original_row_index: 1,
                    span_in_merged: Span::from_start_len(4, 4),
                },
            ],
        );

        let err = fetch_merged_range(&reqwest::Client::new(), &request)
            .await
            .err()
            .unwrap();

        assert!(!err.retryable, "{err:?}");
        assert!(err.msg.contains("invalid merged range"), "{err:?}");
    }
}
