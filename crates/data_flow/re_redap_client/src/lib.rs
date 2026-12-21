//! Official gRPC client for the Rerun Data Protocol.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

mod analytics_exporter;
mod api_error;
mod api_response_stream;
mod asset;
mod chunk_cache;
mod connection_client;
mod connection_handle;
mod connection_registry;
mod dataset_revisions;
mod grpc;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod grpc_test_util;
#[cfg(not(target_arch = "wasm32"))]
mod grpc_web_on_native;
mod registration_response;
mod renamed_env_var;
mod rpc_retry;
mod schema_cache;
mod tasks;

#[cfg(not(target_arch = "wasm32"))]
mod known_servers;
#[cfg(not(target_arch = "wasm32"))]
mod segment_chunk_provider;

#[cfg(not(target_arch = "wasm32"))]
pub use self::known_servers::{KnownServers, KnownServersError};
#[cfg(not(target_arch = "wasm32"))]
pub use self::segment_chunk_provider::SegmentChunkProvider;

pub use self::analytics_exporter::ConnectionAnalyticsExporter;
pub use self::api_error::{ApiError, ApiErrorKind, ApiResult};

pub use self::api_response_stream::ApiResponseStream;
pub use self::chunk_cache::{ChunkCache, ChunkCacheHandle};
pub use self::connection_client::{
    BoxedRedapClientStack, Connection, ConnectionClient, DatasetManifest, DatasetSchema,
    FetchChunksResponseStream, OnMissingGetSchemas, RedapClient,
};
pub use self::connection_handle::ConnectionHandle;
pub use self::connection_registry::{
    ClientCredentialsError, ConnectionRegistry, ConnectionRegistryHandle, CredentialSource,
    Credentials, SourcedCredentials, TOKEN_ENV_VAR,
};
pub use self::dataset_revisions::{DatasetRevisions, dataset_revisions};
pub use self::grpc::{
    FetchedPayloads, RedapClientStack, STREAMING_CONNECTION_POOL_SIZE, SegmentDownload,
    StreamingOptions, blueprint_log_channel, blueprint_store_id_for_segment, channel,
    fetch_chunks_response_to_chunks, stream_active_blueprint_segment_from_server,
    stream_blueprint_and_segment_from_server, stream_table_blueprint_segment_from_server,
};
pub use self::renamed_env_var::RenamedEnvVar;
pub use self::tasks::{TaskCompletion, TaskStatus};

#[cfg(not(target_arch = "wasm32"))]
pub use self::grpc::PoolChannel;

/// Re-export of [`opentelemetry::TraceId`] for callers constructing
/// [`ApiError`]s without taking a direct dependency on `opentelemetry`.
pub use opentelemetry::TraceId;

pub const MAX_DECODING_MESSAGE_SIZE: usize = u32::MAX as usize;

/// Per-call deadline for `FetchChunks` requests sent via this client.
///
/// Server-streaming `FetchChunks` calls have no natural cap; without a deadline
/// a stuck stream pegs an HTTP/2 stream slot indefinitely until the caller
/// cancels the surrounding query. Set as the `grpc-timeout` header on every
/// `tonic::Request`, so the server returns `DeadlineExceeded` if a single call
/// exceeds this.
///
/// # Relationship with HTTP/2 keep-alive
///
/// This is **not** the same thing as the HTTP/2 keep-alive on the underlying
/// transport (~50s combined PING interval + ack timeout, configured on both
/// client and server). The two mechanisms are orthogonal:
///
/// - **Keep-alive** is a connection-level liveness probe. It only fires when
///   the connection has been **silent** for a while (no DATA/HEADERS frames),
///   and tears the connection down only if the peer fails to ack a PING. An
///   active `FetchChunks` stream that's emitting chunks keeps the connection
///   non-silent, so keep-alive never fires for it. Its job is to recycle
///   already-dead connections (typically idle TCP killed by a NAT / cloud LB
///   between calls).
///
/// - **This deadline** is a per-call budget. It applies regardless of how
///   chatty the stream is, and bounds the lifetime of an individual call so
///   one runaway server-side handler can't sit on an HTTP/2 stream slot
///   forever.
///
/// Concretely:
///
/// | Situation                                            | Keep-alive (~50s)        | Deadline (this) |
/// |------------------------------------------------------|--------------------------|-----------------|
/// | Healthy stream, frames every few s                   | doesn't fire             | doesn't hit     |
/// | Stream silent for 30s+ but TCP path alive            | PINGs acked, no teardown | runs to deadline → `DeadlineExceeded` |
/// | Stream active but TCP path silently dropped          | teardown at +50s         | moot, conn died first |
/// | Idle between calls, NAT drops TCP                    | teardown at +50s         | not applicable  |
///
/// The value is sized to be a hard cap above observed real `FetchChunks` p95
/// (≈ 250s for large queries on production traffic), so it kills stuck calls
/// without truncating legitimate large fetches.
pub const FETCH_CHUNKS_DEADLINE: std::time::Duration = std::time::Duration::from_mins(5);

/// Responses from the Rerun DB server can optionally include this header to communicate back the trace id of the request.
const GRPC_RESPONSE_TRACEID_HEADER: &str = "x-request-trace-id";

/// Extract the server's trace-id from gRPC response metadata, if present.
pub fn extract_trace_id(metadata: &tonic::metadata::MetadataMap) -> Option<opentelemetry::TraceId> {
    let s = metadata.get(GRPC_RESPONSE_TRACEID_HEADER)?.to_str().ok()?;
    opentelemetry::TraceId::from_hex(s).ok()
}

/// Format a leading trace-id section for a task error message.
pub fn format_trace_ids(
    request_trace_id: Option<TraceId>,
    query_trace_id: Option<TraceId>,
) -> String {
    let mut lines = Vec::new();
    if let Some(trace_id) = request_trace_id {
        lines.push(format!("Registration request trace-id: {trace_id}"));
    }
    if let Some(trace_id) = query_trace_id {
        lines.push(format!("Task-completion query trace-id: {trace_id}"));
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("\n{}", lines.join("\n"))
    }
}

/// Wrapper with a nicer error message
#[derive(Debug)]
pub struct TonicStatusError(Box<tonic::Status>);

const _: () = assert!(
    std::mem::size_of::<TonicStatusError>() <= 32,
    "Error type is too large. Try to reduce its size by boxing some of its variants.",
);

impl AsRef<tonic::Status> for TonicStatusError {
    #[inline]
    fn as_ref(&self) -> &tonic::Status {
        &self.0
    }
}

impl TonicStatusError {
    /// Returns the inner [`tonic::Status`].
    pub fn into_inner(self) -> tonic::Status {
        *self.0
    }
}

impl std::fmt::Display for TonicStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // NOTE: near-duplicate of the ones in `re_relay_server` and `re_relay_client`
        fmt_tonic_status(f, &self.0)
    }
}

fn fmt_tonic_status(f: &mut std::fmt::Formatter<'_>, status: &tonic::Status) -> std::fmt::Result {
    let code = status.code();

    // The server message may come with details of its own, which must stay details.
    let mut error = re_error::StructuredError::parse(status.message());

    if error.summary.is_empty() {
        error.summary = "gRPC error".to_owned();
    }

    // `Unknown` says nothing, and is what a browser reports for any blocked `fetch`; the rest are
    // worth naming. An `ApiError` wrapping this leaves out its own kind when it is just this code
    // by another name, so the two don't say the same thing twice.
    if code != tonic::Code::Unknown {
        error.summary = format!("{} ({code:?})", error.summary);
    }

    if !status.metadata().is_empty() {
        error.add_detail(format!("metadata: {:?}", status.metadata().as_ref()));
    }

    write!(f, "{error}")
}

impl From<tonic::Status> for TonicStatusError {
    fn from(value: tonic::Status) -> Self {
        Self(Box::new(value))
    }
}

impl std::error::Error for TonicStatusError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// How many times [`with_retry`] attempts a request.
const MAX_ATTEMPTS: usize = 5;

/// Runs `f`, retrying it with backoff while it fails with an [`ApiErrorKind::is_retryable`]
/// error.
///
/// Gives up after `MAX_ATTEMPTS` attempts, with the last error.
pub async fn with_retry<T, F, Fut>(req_name: &str, f: F) -> ApiResult<T>
where
    F: Fn() -> Fut,
    Fut: Future<Output = ApiResult<T>>,
{
    use tracing::Instrument as _;
    let span = tracing::debug_span!(
        "with_retry",
        otel.name = format!("{req_name} with_retry"),
        req_name,
    );
    async {
        let start = web_time::Instant::now();
        let mut backoff_gen = re_backoff::BackoffGenerator::new(
            std::time::Duration::from_millis(100),
            std::time::Duration::from_secs(3),
        )
        .expect("base is less than max");

        let mut attempts = 1;
        loop {
            let res = f()
                .instrument(tracing::debug_span!("attempt", attempts))
                .await;

            match res {
                Err(err) if err.kind.is_retryable() && attempts < MAX_ATTEMPTS => {
                    let backoff = backoff_gen.gen_next();
                    tracing::trace!(
                        attempts,
                        max_attempts = MAX_ATTEMPTS,
                        ?backoff,
                        "{req_name} failed with retryable gRPC error, retrying after backoff"
                    );
                    backoff.sleep().await;
                }
                Err(err) => {
                    tracing::trace!(
                        attempts,
                        max_attempts = MAX_ATTEMPTS,
                        elapsed_ms = start.elapsed().as_millis() as u64,
                        "{req_name} failed, not retrying: {err}"
                    );
                    return Err(err);
                }
                Ok(value) => {
                    tracing::trace!(attempts, "{req_name} succeeded");
                    return Ok(value);
                }
            }

            attempts += 1;
        }
    }
    .instrument(span)
    .await
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod retry_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn resource_exhausted_err() -> ApiError {
        ApiError::tonic(
            &re_uri::Origin::test(),
            tonic::Status::resource_exhausted("busy"),
            "test",
        )
    }

    #[tokio::test(start_paused = true)]
    async fn retryable_errors_retry_until_success() {
        let calls = AtomicUsize::new(0);
        let res: ApiResult<u32> = with_retry("test", || async {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            if n < 3 {
                Err(resource_exhausted_err())
            } else {
                Ok(42)
            }
        })
        .await;

        assert_eq!(res.expect("should eventually succeed"), 42);
        // 3 failed attempts + 1 success.
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
}
