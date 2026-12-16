//! Chunk fetching strategies: direct URL (HTTP Range) and gRPC.
mod auth;

pub use auth::{NoOpObjectStoreAuthenticator, ObjectStoreAuthenticator};

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use arrow::array::{Array as _, RecordBatch};
use futures::StreamExt as _;
use itertools::Itertools as _;
use tonic::IntoRequest as _;
use tracing::Instrument as _;

use re_dataframe::external::re_chunk::Chunk;
use re_direct_fetch::{
    DirectFetchError, DirectFetchErrorKind, FetchedRange, MergedRange, RangeLayout, RetryFailure,
    build_range_request, calculate_adaptive_concurrency, calculate_optimal_gap_size,
    decode_chunk_from_bytes, fetch_range_bytes, merge_ranges, retry_direct_fetch,
};
use re_protos::cloud::v1alpha1::FetchChunksRequest;
use re_protos::cloud::v1alpha1::ext::ChunkCandidatesDataframe;
use re_protos::{
    cloud::v1alpha1::ext::{ChunkKey, ETag, RrdChunkLocation, url_strip_query},
    common::v1alpha1::ext::SegmentId,
};
use re_redap_client::ApiResult;
use re_span::Span;

use crate::analytics::{DirectFetchFailureReason, PendingQueryAnalytics, TaskFetchStats};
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

/// A [`MergedRange`] of one object, ready to send.
struct MergedRangeRequest {
    /// The prepared authenticated HTTP request.
    request: reqwest::Request,

    /// The byte span to request, and where each chunk sits in the response.
    range: MergedRange,

    /// Segment ID the chunks in this merged range belong to.
    segment_id: Option<SegmentId>,

    /// `ETag` the manifest registered for the source object, when known.
    expected_etag: Option<ETag>,

    /// Wall-clock registration time of the parent segment, when known.
    registration_time: Option<jiff::Timestamp>,
}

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
/// Each request is attempted up to [`re_direct_fetch::DIRECT_FETCH_MAX_ATTEMPTS`] times, retrying transient errors.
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
    /// Errors of every [`DirectFetchErrorKind`] but `Permanent` and `Transient` are classified by
    /// their kind, and the rest by their message.
    fn classify(err: &DirectFetchError) -> Self {
        match err.kind() {
            DirectFetchErrorKind::SourceChanged => return Self::SourceChanged,
            DirectFetchErrorKind::Decode => return Self::Decode,
            DirectFetchErrorKind::Throttled => return Self::Throttled,
            DirectFetchErrorKind::NotFound | DirectFetchErrorKind::Refused => return Self::Http4xx,
            DirectFetchErrorKind::Permanent | DirectFetchErrorKind::Transient => {}
        }
        // Lowercase before substring matching: reqwest/hyper capitalize their
        // transport errors (e.g. `client error (Connect)`), so a case-sensitive
        // match would misfile connection failures as `Other`.
        let msg = err.message().to_lowercase();
        if msg.contains("timed out") || msg.contains("timeout") {
            Self::Timeout
        } else if msg.contains("status 4") {
            Self::Http4xx
        } else if msg.contains("status 5") {
            Self::Http5xx
        } else if msg.contains("connection") || msg.contains("dns") || msg.contains("connect") {
            Self::Connection
        } else if msg.contains("decode") {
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

/// The first span that starts before the previous one ends, with where that one ends.
///
/// Every chunk is a self-contained message, so a manifest whose spans overlap is corrupt.
/// Spans with the same start count as one, since only the first of them is fetched.
fn first_overlap(chunks: &[(usize, Span<u64>)]) -> Option<(Span<u64>, u64)> {
    let mut spans: Vec<Span<u64>> = chunks.iter().map(|&(_, span)| span).collect();
    spans.sort_by_key(|span| span.start);
    spans.dedup_by_key(|span| span.start);
    spans
        .windows(2)
        .find(|pair| pair[1].start < pair[0].end())
        .map(|pair| (pair[1], pair[0].end()))
}

/// Merge byte ranges of a single URL into fewer, larger HTTP Range requests.
fn merge_ranges_for_url(
    http_client: &reqwest::Client,
    url: &reqwest::Url,
    chunks: Vec<(usize, Span<u64>)>, // (original_row_index, byte span in file)
    max_gap_size: u64,
    segment_id: Option<&SegmentId>,
    expected_etag: Option<&ETag>,
    registration_time: Option<jiff::Timestamp>,
) -> Result<Vec<MergedRangeRequest>, DirectFetchError> {
    if let Some((span, previous_end)) = first_overlap(&chunks) {
        let segment = segment_id.map_or("unknown", |id| id.as_str());
        return Err(DirectFetchError::permanent(format!(
            "manifest chunks overlap: a chunk at {span:?} starts before the previous one ends at byte {previous_end} (segment {segment})"
        ))
        .with_url(url));
    }

    merge_ranges(chunks, max_gap_size)
        .into_iter()
        .map(|range| {
            Ok(MergedRangeRequest {
                request: build_range_request(http_client, url, range.file_range, expected_etag)?,
                range,
                segment_id: segment_id.cloned(),
                expected_etag: expected_etag.cloned(),
                registration_time,
            })
        })
        .collect()
}

/// Fetches chunks for a single request batch using direct URLs and HTTP Range requests.
///
/// Adjacent byte ranges targeting the same URL are merged into larger HTTP Range requests
/// to reduce round-trips. Concurrency is adapted based on range sizes and total data volume.
/// The `chunk_key` spans cover whole RRD messages, `MessageHeader` included.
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
    let column = |err: quiver::Error| DirectFetchError::permanent(err.to_string());

    let mut chunk_segments = ChunkSegments::default();
    let batch = &chunk_segments
        .add_batch(batch)
        .map_err(|err| DirectFetchError::permanent(err.to_string()))?;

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
    let mut url_groups: BTreeMap<&str, UrlGroup> = BTreeMap::new();
    let mut all_ranges: Vec<Span<u64>> = Vec::with_capacity(num_rows);

    // `chunk_key` is non-nullable, so `extract` has already rejected any nulls there.
    for (i, (chunk_key, direct_url)) in std::iter::zip(&chunk_keys, &direct_urls).enumerate() {
        let Some(direct_url) = direct_url else {
            return Err(DirectFetchError::permanent(format!(
                "null direct_url at row {i}"
            )));
        };
        let chunk_key = ChunkKey::try_from(chunk_key).map_err(|err| {
            DirectFetchError::permanent(format!("failed to decode chunk_key at row {i}: {err}"))
        })?;
        let rrd_location =
            RrdChunkLocation::try_from(chunk_key.location.as_slice()).map_err(|err| {
                DirectFetchError::permanent(format!(
                    "failed to decode RrdChunkLocation at row {i}: {err}"
                ))
            })?;

        url_groups
            .entry(direct_url)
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
    let max_gap_size = calculate_optimal_gap_size(&all_ranges, None);
    let mut merged_requests: Vec<MergedRangeRequest> = url_groups
        .into_iter()
        .map(|(direct_url, group)| {
            let url = reqwest::Url::parse(direct_url).map_err(|err| {
                let row = group.ranges[0].0;
                DirectFetchError::permanent(format!("invalid direct_url at row {row}: {err}"))
            })?;
            merge_ranges_for_url(
                http_client,
                &url,
                group.ranges,
                max_gap_size,
                group.segment_id.as_ref(),
                group.expected_etag.as_ref(),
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
            DirectFetchError::permanent(format!("could not authenticate requests: {err}"))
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
                let useful_bytes = request.range.useful_bytes();
                re_log::debug!(
                    "Merged fetch [{req_idx}]: {file_range:?} ({} chunks)",
                    request.range.chunks.len(),
                    file_range = request.range.file_range,
                );

                let throttled_attempts = AtomicU64::new(0);
                let result = retry_direct_fetch(
                    || async {
                        let result = fetch_merged_range(http_client, &request).await;
                        if result
                            .as_ref()
                            .is_err_and(|err| err.kind() == DirectFetchErrorKind::Throttled)
                        {
                            throttled_attempts.fetch_add(1, Ordering::Relaxed);
                        }
                        result
                    },
                    |attempt, jittered| {
                        if attempt == 2 {
                            // Count this merged request as "needed a retry" on the first retry only.
                            local_stats.record_direct_request_was_retried();
                        }
                        local_stats.record_direct_retry(jittered, attempt as u64);
                    },
                )
                .await;
                for _ in 0..throttled_attempts.into_inner() {
                    local_stats.record_direct_throttled();
                }

                match result {
                    Ok((results, decode_elapsed)) => {
                        local_stats.record_direct_bytes(useful_bytes);
                        local_stats.record_decode(decode_elapsed);
                        (Ok(results), local_stats)
                    }
                    Err(RetryFailure::NonRetryable { attempt, err }) => {
                        re_log::error!(
                            "Non-retryable direct fetch failure on attempt {attempt}: {err}"
                        );
                        (Err(err), local_stats)
                    }
                    Err(RetryFailure::Exhausted(err)) => (Err(err), local_stats),
                }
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
        range: MergedRange { file_range, chunks },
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
            DirectFetchError::permanent(format!("invalid merged range: {err}"))
                .with_url(request.url())
        })?;
    re_log::debug_assert_eq!(layout.total_len() as u64, file_range.len);

    // The direct-fetch concurrency permit lives inside `fetch_merged_range_bytes`
    // and is released when it returns — decoding below runs uncapped.
    let FetchedRange {
        chunk_bytes,
        version,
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
                Ok(chunk) => Ok((info.row, chunk)),
                Err(err) => {
                    let logged_url = url_strip_query(source_url.as_str());
                    let drifted = match (expected_etag, version.etag.as_ref()) {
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
                        actual_etag = ?version.etag,
                        object_last_modified = ?version.last_modified,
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

    fetch_range_bytes(http_client, request, range_start, layout, segment_id).await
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

    use re_direct_fetch::ChunkInMergedRange;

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
        DirectFetchFailureReason::classify(&DirectFetchError::permanent(msg))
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

    #[test]
    fn classifies_decode_errors_by_kind() {
        assert_eq!(
            DirectFetchFailureReason::classify(&DirectFetchError::decode("invalid msg type")),
            DirectFetchFailureReason::Decode,
        );
    }

    /// S3 throttles with 503, so that must not count as a server error.
    #[tokio::test]
    async fn classifies_throttling() {
        for status in ["429 Too Many Requests", "503 Service Unavailable"] {
            assert_eq!(
                reason_for_status(status).await,
                DirectFetchFailureReason::Throttled,
                "{status}"
            );
        }
    }

    /// The kind decides, even when the URL in the message reads like another failure.
    #[tokio::test]
    async fn classifies_refused_urls_and_missing_objects_by_kind() {
        for status in ["403 Forbidden", "404 Not Found"] {
            let url = serve_once(http_response(status, b""))
                .await
                .replace("segment.rrd", "timeout_tests/segment.rrd");
            assert_eq!(
                reason_for_url(&url).await,
                DirectFetchFailureReason::Http4xx,
                "{status}"
            );
        }
    }

    /// The failure reason of a direct fetch answered with `status`.
    async fn reason_for_status(status: &str) -> DirectFetchFailureReason {
        reason_for_url(&serve_once(http_response(status, b"")).await).await
    }

    /// The failure reason of a direct fetch from `url`.
    async fn reason_for_url(url: &str) -> DirectFetchFailureReason {
        let chunk = ChunkInMergedRange {
            row: 0,
            span_in_merged: Span::from_start_len(0, 3),
        };
        let request = merged_request(url, Span::from_start_len(0, 3), vec![chunk]);
        let err = fetch_merged_range(&re_http::test_client(), &request)
            .await
            .err()
            .unwrap();
        DirectFetchFailureReason::classify(&err)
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
        re_http::test_client().get(url).build().unwrap()
    }

    fn merge(spans: &[(u64, u64)], max_gap_size: u64) -> Result<Vec<Span<u64>>, DirectFetchError> {
        let chunks = spans
            .iter()
            .enumerate()
            .map(|(row, &(start, len))| (row, Span::from_start_len(start, len)))
            .collect();
        let merged = merge_ranges_for_url(
            &re_http::test_client(),
            &"http://127.0.0.1:9/segment.rrd?X-Sig=secret"
                .parse()
                .unwrap(),
            chunks,
            max_gap_size,
            None,
            None,
            None,
        )?;
        Ok(merged
            .iter()
            .map(|request| request.range.file_range)
            .collect())
    }

    #[test]
    fn merging_rejects_overlapping_chunks() {
        let mib = 1024 * 1024;
        for spans in [
            &[(0, 10), (5, 10)][..],
            &[(0, 10), (2, 3)][..],
            // Larger together than one merged range, so the planner alone would split them.
            &[(0, 10 * mib), (2 * mib, 15 * mib)][..],
        ] {
            for max_gap_size in [0, u64::MAX] {
                let err = merge(spans, max_gap_size).err().unwrap();
                assert!(!err.is_retryable(), "{err:?}");
                assert!(err.message().contains("manifest chunks overlap"), "{err:?}");
                assert!(!err.message().contains("secret"), "{err:?}");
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
            range: MergedRange { file_range, chunks },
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
                    row: 7,
                    span_in_merged: Span::from_start_len(0, first_bytes.len() as u64),
                },
                ChunkInMergedRange {
                    row: 3,
                    span_in_merged: Span::from_start_len(second_start, second_bytes.len() as u64),
                },
            ],
        );

        let (decoded, _) = fetch_merged_range(&re_http::test_client(), &request)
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
                    row: 0,
                    span_in_merged: Span::from_start_len(0, 5),
                },
                ChunkInMergedRange {
                    row: 1,
                    span_in_merged: Span::from_start_len(4, 4),
                },
            ],
        );

        let err = fetch_merged_range(&re_http::test_client(), &request)
            .await
            .err()
            .unwrap();

        assert!(!err.is_retryable(), "{err:?}");
        assert!(err.message().contains("invalid merged range"), "{err:?}");
    }
}
