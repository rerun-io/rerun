//! Retries of RPCs that fail before the server answers them.

use http_body_util::{BodyExt as _, Full};
use re_protos::external::tonic_types::StatusExt as _;
use std::{collections::HashSet, sync::LazyLock, time::Duration};
use tower::ServiceExt as _;

// Deadlines must be measured on the clock that `re_async::sleep` waits on.
cfg_select! {
    target_arch = "wasm32" => {
        use web_time::Instant;
    }
    _ => {
        use tokio::time::Instant;
    }
}

/// Paths of the RPCs that the protocol marks as safe to call more than once, with
/// `idempotency_level`.
static RETRYABLE_RPCS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    re_protos::json::descriptor_pool()
        .services()
        .flat_map(|service| service.methods().collect::<Vec<_>>())
        // A request stream is consumed as it is sent, so it can't be replayed.
        .filter(|method| !method.is_client_streaming())
        .filter(|method| {
            let options = method.options();
            // `0` is `IDEMPOTENCY_UNKNOWN`.
            options
                .get_field_by_name("idempotency_level")
                .and_then(|level| level.as_enum_number())
                .is_some_and(|level| level != 0)
        })
        .map(|method| format!("/{}/{}", method.parent_service().full_name(), method.name()))
        .collect()
});

/// Time from an RPC's first failed attempt after which it is no longer retried.
const RETRY_BUDGET: Duration = Duration::from_secs(10);

/// How an attempt failed, when a later attempt may succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetryableErrorKind {
    /// The request didn't reach the server, or the server or a proxy in front of it was
    /// unavailable.
    Transient,

    /// The server's admission control turned the request away, before doing any work.
    Overloaded,

    /// The server hasn't caught up with the dataset revision that the request asks for.
    RevisionBehind,
}

impl RetryableErrorKind {
    fn backoff(self) -> re_backoff::BackoffGenerator {
        let (base, max) = match self {
            Self::Transient | Self::RevisionBehind => {
                (Duration::from_millis(100), Duration::from_secs(1))
            }
            // Admission control stays saturated while other requests run.
            Self::Overloaded => (Duration::from_millis(250), Duration::from_secs(2)),
        };
        re_backoff::BackoffGenerator::new(base, max).expect("valid backoff bounds")
    }
}

/// Retries RPCs whose attempt fails before the server answers it, when a later attempt may
/// succeed:
/// - the request doesn't reach the server, or the server or a proxy in front of it is
///   unavailable, such as when the server restarts or drains,
/// - the server's admission control turns it away with `RESOURCE_EXHAUSTED`,
/// - the server hasn't caught up with the dataset revision that the request asks for.
///
/// Only RPCs that the protocol marks as safe to call more than once are retried, as a failed
/// attempt may still have reached the server. An RPC commits once its response headers arrive
/// without an error: any later error, including one in the middle of a stream, is returned to the
/// caller. Every attempt goes through the inner service, so that its interceptors stamp it with
/// the latest dataset revision.
///
/// Retries stop [`RETRY_BUDGET`] after the first failure, with the last failure, except that an
/// RPC still behind on its dataset revision fails with `DEADLINE_EXCEEDED`.
#[derive(Clone)]
pub struct RpcRetry<S> {
    inner: S,
}

impl<S> RpcRetry<S> {
    pub fn new(inner: S) -> Self {
        Self { inner }
    }
}

impl<S, B> tower::Service<http::Request<tonic::body::Body>> for RpcRetry<S>
where
    S: tower::Service<
            http::Request<tonic::body::Body>,
            Response = http::Response<B>,
            Error = tonic::Status,
        > + Clone
        + Send
        + 'static,
    S::Future: Send,
    B: Send + 'static,
{
    type Response = http::Response<B>;
    type Error = tonic::Status;
    type Future = futures::future::BoxFuture<'static, tonic::Result<http::Response<B>>>;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<tonic::Result<()>> {
        // Each attempt waits for its own clone of the inner service, so that readiness failures
        // are retried too.
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<tonic::body::Body>) -> Self::Future {
        Box::pin(retry(self.inner.clone(), request))
    }
}

struct RetryAttempt {
    deadline: Instant,
    backoff: re_backoff::BackoffGenerator,

    /// How the last attempt failed, and with what.
    error: RetryableErrorKind,
    status: tonic::Status,
}

async fn retry<S, B>(
    mut inner: S,
    request: http::Request<tonic::body::Body>,
) -> tonic::Result<http::Response<B>>
where
    S: tower::Service<
            http::Request<tonic::body::Body>,
            Response = http::Response<B>,
            Error = tonic::Status,
        >,
{
    if !RETRYABLE_RPCS.contains(request.uri().path()) {
        return inner.oneshot(request).await;
    }

    let (parts, body) = request.into_parts();
    let payload = body.collect().await?.to_bytes();

    let mut retry: Option<RetryAttempt> = None;
    loop {
        let request = http::Request::from_parts(
            parts.clone(),
            tonic::body::Body::new(RetriableBody(Full::new(payload.clone()))),
        );
        let current_attempt = async {
            match inner.ready().await {
                Ok(service) => service.call(request).await,
                Err(err) => Err(err),
            }
        };
        let result = match &retry {
            // Waiting for a dataset revision is bounded by the deadline, attempts included.
            Some(retrying) if retrying.error == RetryableErrorKind::RevisionBehind => {
                let remaining = retrying.deadline.saturating_duration_since(Instant::now());

                match re_async::timeout(remaining, current_attempt).await {
                    Ok(result) => result,
                    Err(_) => return Err(revision_timeout(&retrying.status)),
                }
            }
            _ => current_attempt.await,
        };

        let Some((error, status)) = retryable_failure(&result) else {
            return result;
        };

        let retry = match &mut retry {
            Some(retry) => {
                if retry.error != error {
                    retry.error = error;
                    retry.backoff = error.backoff();
                }
                retry.status = status;
                retry
            }
            None => retry.insert(RetryAttempt {
                deadline: Instant::now() + RETRY_BUDGET,
                backoff: error.backoff(),
                error,
                status,
            }),
        };

        let remaining = retry.deadline.saturating_duration_since(Instant::now());
        let delay = retry.backoff.gen_next().jittered().min(remaining);
        tracing::debug!(
            rpc = parts.uri.path(),
            ?error,
            code = ?retry.status.code(),
            ?delay,
            "RPC failed, retrying after backoff"
        );
        re_async::sleep(delay).await;
        if Instant::now() >= retry.deadline {
            return match error {
                RetryableErrorKind::RevisionBehind => Err(revision_timeout(&retry.status)),
                RetryableErrorKind::Transient | RetryableErrorKind::Overloaded => result,
            };
        }
    }
}

/// How an attempt failed and with what, or `None` if its result is final.
fn retryable_failure<B>(
    result: &tonic::Result<http::Response<B>>,
) -> Option<(RetryableErrorKind, tonic::Status)> {
    let status = match result {
        // The request didn't get a response. Tonic reports HTTP/2 resets and `GOAWAY`s as
        // `Internal`, and other transport errors as `Unknown`.
        Err(err)
            if matches!(err.code(), tonic::Code::Unknown | tonic::Code::Internal)
                && !is_credentials_error(err) =>
        {
            return Some((RetryableErrorKind::Transient, err.clone()));
        }
        Err(err) => err.clone(),
        Ok(response) => match tonic::Status::from_header_map(response.headers()) {
            Some(status) => status,
            // In case the response is not proper gRPC (might happen with gRPC-web for example),
            // we should still handle the response code properly
            None => match response.status() {
                http::StatusCode::TOO_MANY_REQUESTS
                | http::StatusCode::BAD_GATEWAY
                | http::StatusCode::SERVICE_UNAVAILABLE
                | http::StatusCode::GATEWAY_TIMEOUT => {
                    tonic::Status::unavailable(response.status().to_string())
                }
                _ => return None,
            },
        },
    };
    let failure = match status.code() {
        tonic::Code::Unavailable => RetryableErrorKind::Transient,
        tonic::Code::ResourceExhausted => RetryableErrorKind::Overloaded,
        tonic::Code::FailedPrecondition if is_revision_behind(&status) => {
            RetryableErrorKind::RevisionBehind
        }
        _ => return None,
    };
    Some((failure, status))
}

fn is_credentials_error(status: &tonic::Status) -> bool {
    std::iter::successors(std::error::Error::source(status), |err| err.source())
        .any(|err| err.is::<re_auth::credentials::CredentialsProviderError>())
}

fn is_revision_behind(status: &tonic::Status) -> bool {
    status.get_details_error_info().is_some_and(|info| {
        info.domain == re_protos::error::ERROR_DOMAIN
            && info.reason == re_protos::error::DATASET_REVISION_BEHIND
    })
}

/// What an RPC rejected with `rejection` fails with once it runs out of time.
fn revision_timeout(rejection: &tonic::Status) -> tonic::Status {
    let mut timeout =
        tonic::Status::deadline_exceeded(format!("timed out {}", rejection.message()));
    if let Some(trace_id) = rejection
        .metadata()
        .get(crate::GRPC_RESPONSE_TRACEID_HEADER)
    {
        timeout
            .metadata_mut()
            .insert(crate::GRPC_RESPONSE_TRACEID_HEADER, trace_id.clone());
    }
    timeout
}

struct RetriableBody(Full<tonic::codegen::Bytes>);

impl http_body::Body for RetriableBody {
    type Data = tonic::codegen::Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        http_body::Body::poll_frame(std::pin::Pin::new(&mut self.0), cx)
    }

    fn is_end_stream(&self) -> bool {
        http_body::Body::is_end_stream(&self.0)
    }

    fn size_hint(&self) -> http_body::SizeHint {
        // An exact size makes hyper send `content-length`, which is problematic for proxied requests.
        http_body::SizeHint::default()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::grpc_test_util::Frames;
    use arrow::array::RecordBatch;
    use arrow::datatypes::Schema;
    use http_body::{Body as _, Frame};
    use re_log_types::EntryId;
    use re_protos::cloud::v1alpha1::ScanDatasetManifestResponse;
    use re_protos::cloud::v1alpha1::ext::ScanDatasetManifestDataframe;
    use re_protos::common::v1alpha1::DataframePart;
    use re_protos::external::prost::bytes::Bytes;
    use re_protos::external::tonic_types::ErrorDetails;
    use std::collections::{HashMap, VecDeque};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn rejection(domain: &str, reason: &str) -> tonic::Status {
        tonic::Status::with_error_details(
            tonic::Code::FailedPrecondition,
            "replica behind",
            ErrorDetails::with_error_info(
                reason,
                domain,
                HashMap::from([
                    ("datasetUrl".into(), "memory://datasets/test".into()),
                    ("watermark".into(), "7".into()),
                    ("promotedRevision".into(), "6".into()),
                ]),
            ),
        )
    }

    fn guard() -> tonic::Status {
        rejection(
            re_protos::error::ERROR_DOMAIN,
            re_protos::error::DATASET_REVISION_BEHIND,
        )
    }

    /// The one column the tests request from `scan_dataset_manifest`.
    const COLUMNS: [&str; 1] = [ScanDatasetManifestDataframe::COLUMN_RERUN_SEGMENT_ID_NAME];

    /// A batch with the requested column and no rows: the smallest item the scan accepts.
    fn manifest_batch() -> RecordBatch {
        RecordBatch::new_empty(Arc::new(Schema::new_with_metadata(
            vec![ScanDatasetManifestDataframe::COLUMN_RERUN_SEGMENT_ID.arrow_field()],
            Default::default(),
        )))
    }

    const FIND_ENTRIES: &str = "/rerun.cloud.v1alpha1.RerunCloudService/FindEntries";

    type Attempt = tonic::Result<http::Response<tonic::body::Body>>;

    type TestService = tower::util::BoxCloneSyncService<
        http::Request<tonic::body::Body>,
        http::Response<tonic::body::Body>,
        tonic::Status,
    >;

    type RequestBodies = Arc<re_mutex::Mutex<Vec<Bytes>>>;

    fn http_status(status: u16) -> http::Response<tonic::body::Body> {
        let mut response = http::Response::new(tonic::body::Body::default());
        *response.status_mut() = http::StatusCode::from_u16(status).expect("valid HTTP status");
        response
    }

    /// `message` as an uncompressed gRPC message, with its length prefix.
    fn grpc_frame(message: &impl re_protos::external::prost::Message) -> Frame<Bytes> {
        let message = message.encode_to_vec();
        let mut data = vec![0];
        data.extend_from_slice(&(message.len() as u32).to_be_bytes());
        data.extend_from_slice(&message);
        Frame::data(Bytes::from(data))
    }

    /// A successful unary response carrying `message`.
    fn unary_response(
        message: &impl re_protos::external::prost::Message,
    ) -> http::Response<tonic::body::Body> {
        let frames = VecDeque::from([
            grpc_frame(message),
            Frame::trailers(
                tonic::Status::ok("")
                    .into_http::<()>()
                    .into_parts()
                    .0
                    .headers,
            ),
        ]);
        let mut response = http::Response::new(tonic::body::Body::new(Frames(frames)));
        response.headers_mut().insert(
            "content-type",
            http::HeaderValue::from_static("application/grpc"),
        );
        response
    }

    async fn read_body(mut body: tonic::body::Body) -> Bytes {
        let mut bytes = Vec::new();
        while let Some(frame) =
            futures::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await
        {
            if let Ok(data) = frame.expect("the request body is readable").into_data() {
                bytes.extend_from_slice(&data);
            }
        }
        Bytes::from(bytes)
    }

    /// A service that answers each attempt with the next of `attempts`, and with `Unavailable`
    /// once they run out, recording the request body of every attempt.
    fn scripted_service(attempts: Vec<Attempt>) -> (TestService, RequestBodies) {
        let attempts = Arc::new(re_mutex::Mutex::new(VecDeque::from(attempts)));
        let bodies = Arc::new(re_mutex::Mutex::new(Vec::new()));
        let service = tower::service_fn({
            let bodies = bodies.clone();
            move |request: http::Request<tonic::body::Body>| {
                let attempts = attempts.clone();
                let bodies = bodies.clone();
                async move {
                    let body = read_body(request.into_body()).await;
                    bodies.lock().push(body);
                    let next = attempts.lock().pop_front();
                    next.unwrap_or_else(|| Err(tonic::Status::unavailable("still down")))
                }
            }
        });
        (TestService::new(service), bodies)
    }

    /// Sends one request to `rpc` through [`RpcRetry`], returning its result and the request
    /// body every attempt received.
    async fn send(rpc: &str, attempts: Vec<Attempt>) -> (Attempt, Vec<Bytes>) {
        use tower::ServiceExt as _;

        let (service, bodies) = scripted_service(attempts);
        let request = http::Request::post(rpc)
            .body(tonic::body::Body::new(http_body_util::Full::new(
                Bytes::from_static(b"request"),
            )))
            .expect("valid request");
        let result = RpcRetry::new(service).oneshot(request).await;
        let bodies = bodies.lock().clone();
        (result, bodies)
    }

    #[tokio::test(start_paused = true)]
    async fn retried_requests_have_no_content_length() {
        use tower::ServiceExt as _;

        let attempts = Arc::new(AtomicUsize::new(0));
        let service = tower::service_fn({
            let attempts = attempts.clone();
            move |request: http::Request<tonic::body::Body>| {
                let attempt = attempts.fetch_add(1, Ordering::SeqCst);
                async move {
                    // hyper sends an exact size as `content-length`.
                    assert_eq!(request.body().size_hint().exact(), None);
                    if attempt == 0 {
                        Err(tonic::Status::unavailable("tcp connect error"))
                    } else {
                        Ok(tonic::Status::ok("").into_http())
                    }
                }
            }
        });
        let request = http::Request::post(FIND_ENTRIES)
            .body(tonic::body::Body::new(http_body_util::Full::new(
                Bytes::from_static(b"request"),
            )))
            .expect("valid request");
        RpcRetry::new(TestService::new(service))
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn failures_before_an_answer_are_retried() {
        let failures: [fn() -> Attempt; 7] = [
            || Err(tonic::Status::unavailable("tcp connect error")),
            || Err(tonic::Status::unknown("transport error")),
            || Err(tonic::Status::internal("h2 protocol error: GOAWAY")),
            || Ok(tonic::Status::unavailable("upstream restarting").into_http()),
            || Ok(http_status(503)),
            || Ok(tonic::Status::resource_exhausted("too many streams").into_http()),
            || Ok(guard().into_http()),
        ];
        for failure in failures {
            let (result, bodies) = send(
                FIND_ENTRIES,
                vec![failure(), Ok(tonic::Status::ok("").into_http())],
            )
            .await;
            let response = result.unwrap();
            assert_eq!(
                tonic::Status::from_header_map(response.headers())
                    .unwrap()
                    .code(),
                tonic::Code::Ok
            );
            assert_eq!(bodies, vec![Bytes::from_static(b"request"); 2]);
        }
    }

    /// These RPCs are opened by dataset reads and queries, which rely on the retries to wait out
    /// admission control and dataset revisions.
    #[tokio::test(start_paused = true)]
    async fn dataset_reads_are_retried() {
        let overloaded = || tonic::Status::resource_exhausted("too many streams");
        let reads = [
            ("FindChunks", overloaded()),
            ("QueryDataset", overloaded()),
            ("ScanTable", overloaded()),
            ("ScanSegmentTable", overloaded()),
            ("ScanSegmentTable", guard()),
            ("ScanDatasetManifest", overloaded()),
            ("ScanDatasetManifest", guard()),
            ("GetSchemas", overloaded()),
            ("GetSchemas", guard()),
            ("GetDatasetSchema", guard()),
            ("GetSegmentTableSchema", guard()),
            ("GetDatasetManifestSchema", guard()),
            ("GetRrdManifest", guard()),
        ];
        for (rpc, rejection) in reads {
            let (result, bodies) = send(
                &format!("/rerun.cloud.v1alpha1.RerunCloudService/{rpc}"),
                vec![
                    Ok(rejection.into_http()),
                    Ok(tonic::Status::ok("").into_http()),
                ],
            )
            .await;
            let response = result.unwrap();
            assert_eq!(
                tonic::Status::from_header_map(response.headers())
                    .unwrap()
                    .code(),
                tonic::Code::Ok,
                "{rpc}"
            );
            assert_eq!(bodies.len(), 2, "{rpc}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn final_results_are_not_retried() {
        let results: [fn() -> Attempt; 12] = [
            // Committed: the error, if any, comes in the body.
            || Ok(http_status(200)),
            || Ok(tonic::Status::internal("server bug").into_http()),
            || Ok(tonic::Status::not_found("no such entry").into_http()),
            || Ok(tonic::Status::failed_precondition("unmarked").into_http()),
            || Ok(rejection("other", re_protos::error::DATASET_REVISION_BEHIND).into_http()),
            || Ok(rejection(re_protos::error::ERROR_DOMAIN, "OTHER").into_http()),
            || Ok(http_status(404)),
            || Err(tonic::Status::cancelled("Timeout expired")),
            || Err(tonic::Status::unauthenticated("bad token")),
            || {
                Err(tonic::Status::from_error(Box::new(
                    re_auth::credentials::CredentialsProviderError::SessionExpired,
                )))
            },
            || {
                Err(tonic::Status::with_details(
                    tonic::Code::FailedPrecondition,
                    "malformed",
                    Bytes::from_static(b"invalid"),
                ))
            },
            || Err(tonic::Status::not_found("deleted")),
        ];
        for result in results {
            let (_, bodies) = send(FIND_ENTRIES, vec![result()]).await;
            assert_eq!(bodies.len(), 1);
        }
    }

    #[test]
    fn every_rpc_sets_an_idempotency_level() {
        let service = re_protos::json::descriptor_pool()
            .get_service_by_name("rerun.cloud.v1alpha1.RerunCloudService")
            .unwrap();
        let unset: Vec<_> = service
            .methods()
            .filter(|method| !method.options().has_field_by_name("idempotency_level"))
            .map(|method| method.name().to_owned())
            .collect();
        assert!(
            unset.is_empty(),
            "set `idempotency_level` on these RPCs: {unset:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn rpcs_of_unknown_idempotency_are_not_retried() {
        for rpc in ["CreateDatasetEntry", "WriteTable"] {
            let (result, bodies) = send(
                &format!("/rerun.cloud.v1alpha1.RerunCloudService/{rpc}"),
                Vec::new(),
            )
            .await;
            assert_eq!(result.unwrap_err().code(), tonic::Code::Unavailable);
            assert_eq!(bodies.len(), 1, "{rpc}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retries_stop_at_the_budget() {
        let start = Instant::now();
        let (result, bodies) = send(FIND_ENTRIES, Vec::new()).await;
        assert_eq!(result.unwrap_err().code(), tonic::Code::Unavailable);
        assert!(2 < bodies.len(), "{}", bodies.len());
        let elapsed = start.elapsed();
        // Tokio timers round up to the next millisecond.
        assert!(
            RETRY_BUDGET <= elapsed && elapsed <= RETRY_BUDGET + Duration::from_millis(2),
            "{elapsed:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn client_rpcs_are_retried() {
        let (service, bodies) = scripted_service(vec![
            Err(tonic::Status::unavailable("tcp connect error")),
            Ok(unary_response(
                &re_protos::cloud::v1alpha1::FindEntriesResponse::default(),
            )),
        ]);
        let mut client = crate::RedapClient::new(
            re_uri::Origin::test(),
            crate::grpc::boxed_redap_grpc_client(service),
            None,
        );
        let entries = client
            .find_entries(re_protos::cloud::v1alpha1::EntryFilter::default())
            .await
            .unwrap();
        assert!(entries.is_empty());
        assert_eq!(bodies.lock().len(), 2);
    }

    /// A revision rejection carrying the trace-id of the attempt that got it.
    fn traced_guard(attempt: usize) -> http::Response<tonic::body::Body> {
        let mut response = guard().into_http();
        response.headers_mut().insert(
            crate::GRPC_RESPONSE_TRACEID_HEADER,
            format!("{attempt:032x}")
                .parse()
                .expect("a trace-id is a valid header value"),
        );
        response
    }

    #[tokio::test(start_paused = true)]
    async fn deadline_bounds_backoff_and_pending_attempts() {
        use tower::ServiceExt as _;

        for pending in [false, true] {
            let attempts = Arc::new(AtomicUsize::new(0));
            let service = tower::service_fn({
                let attempts = attempts.clone();
                move |_: http::Request<tonic::body::Body>| {
                    let attempt = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                    async move {
                        if pending && attempt > 1 {
                            futures::future::pending().await
                        } else {
                            Ok(traced_guard(attempt))
                        }
                    }
                }
            });
            let request = http::Request::post(FIND_ENTRIES)
                .body(tonic::body::Body::default())
                .unwrap();
            let start = Instant::now();
            let result =
                tokio::time::timeout(RETRY_BUDGET * 2, RpcRetry::new(service).oneshot(request))
                    .await
                    .unwrap();
            let error = result.unwrap_err();
            assert_eq!(error.code(), tonic::Code::DeadlineExceeded);
            assert_eq!(error.message(), format!("timed out {}", guard().message()));
            let attempts = attempts.load(Ordering::SeqCst);
            assert!(2 <= attempts);
            let elapsed = start.elapsed();
            // Tokio timers round up to the next millisecond.
            assert!(
                RETRY_BUDGET <= elapsed && elapsed <= RETRY_BUDGET + Duration::from_millis(2),
                "{elapsed:?}"
            );
            let last_rejection = if pending { 1 } else { attempts };
            assert_eq!(
                crate::extract_trace_id(error.metadata())
                    .unwrap()
                    .to_string(),
                format!("{last_rejection:032x}"),
            );
        }
    }

    #[tokio::test]
    async fn early_stream_errors_preserve_trace_id() {
        let header_trace = "11111111111111111111111111111111";
        for trailer_trace in [None, Some("22222222222222222222222222222222")] {
            let service =
                tower::service_fn(move |_: http::Request<tonic::body::Body>| async move {
                    let mut status = tonic::Status::not_found("missing segment");
                    if let Some(trace_id) = trailer_trace {
                        status.metadata_mut().insert(
                            crate::GRPC_RESPONSE_TRACEID_HEADER,
                            trace_id.parse().unwrap(),
                        );
                    }
                    let frames = VecDeque::from([Frame::trailers(
                        status.into_http::<()>().into_parts().0.headers,
                    )]);
                    let mut response = http::Response::new(tonic::body::Body::new(Frames(frames)));
                    response.headers_mut().insert(
                        "content-type",
                        http::HeaderValue::from_static("application/grpc"),
                    );
                    response.headers_mut().insert(
                        crate::GRPC_RESPONSE_TRACEID_HEADER,
                        header_trace.parse().unwrap(),
                    );
                    tonic::Result::Ok(response)
                });
            let mut client = crate::RedapClient::new(
                re_uri::Origin::test(),
                crate::grpc::boxed_redap_grpc_client(service),
                None,
            );
            let Err(err) = client
                .scan_dataset_manifest(EntryId::new(), COLUMNS, None, None)
                .await
            else {
                panic!("expected an early stream error");
            };
            assert_eq!(err.kind, crate::ApiErrorKind::NotFound);
            let expected_trace = trailer_trace.unwrap_or(header_trace);
            assert!(
                err.to_string()
                    .contains(&format!("trace-id: {expected_trace}"))
            );
        }
    }

    #[tokio::test]
    async fn scan_retries_rejections_in_headers_and_restamps_but_never_restarts_after_them() {
        for (trailers, committed, floored) in [
            (false, false, true),
            (true, false, true),
            (true, true, true),
            (false, false, false),
        ] {
            let id = EntryId::new();
            if floored {
                crate::dataset_revisions().observe(id, 7);
            }
            let attempts = Arc::new(AtomicUsize::new(0));
            let recorded = Arc::new(re_mutex::Mutex::new(None));
            let service = tower::service_fn({
                let attempts = attempts.clone();
                move |request: http::Request<tonic::body::Body>| {
                    let attempt = attempts.fetch_add(1, Ordering::SeqCst);
                    let recorded = recorded.clone();
                    async move {
                        let watermark = request
                            .headers()
                            .get("x-rerun-dataset-revision")
                            .map(|v| v.to_str().unwrap());
                        assert_eq!(
                            watermark,
                            if !floored {
                                None
                            } else if attempt == 0 {
                                Some("7")
                            } else {
                                Some("9")
                            }
                        );
                        assert_eq!(
                            request.uri().path(),
                            "/rerun.cloud.v1alpha1.RerunCloudService/ScanDatasetManifest"
                        );
                        let bytes = read_body(request.into_body()).await;
                        {
                            let mut recorded = recorded.lock();
                            if let Some(first) = recorded.as_ref() {
                                assert_eq!(first, &bytes);
                            } else {
                                *recorded = Some(bytes);
                            }
                        }
                        let reject = floored && attempt == 0;
                        let status = if reject {
                            guard()
                        } else {
                            tonic::Status::ok("")
                        };
                        if reject {
                            crate::dataset_revisions().observe(id, 9);
                        }
                        if reject && !trailers {
                            return tonic::Result::Ok(status.into_http());
                        }
                        let mut frames = VecDeque::new();
                        if !reject || committed {
                            frames.push_back(grpc_frame(&ScanDatasetManifestResponse {
                                data: Some(DataframePart::from(&manifest_batch())),
                                ..Default::default()
                            }));
                        }
                        frames.push_back(Frame::trailers(
                            status.into_http::<()>().into_parts().0.headers,
                        ));
                        let mut response =
                            http::Response::new(tonic::body::Body::new(Frames(frames)));
                        response.headers_mut().insert(
                            "content-type",
                            http::HeaderValue::from_static("application/grpc"),
                        );
                        Ok(response)
                    }
                }
            });
            let mut client = crate::RedapClient::new(
                re_uri::Origin::test(),
                crate::grpc::boxed_redap_grpc_client(service),
                None,
            );
            let result = client.scan_dataset_manifest(id, COLUMNS, None, None).await;
            if floored && trailers {
                let err = result.expect_err(
                    "an error after the response headers must surface instead of restarting the \
                     stream",
                );
                assert_eq!(err.kind, crate::ApiErrorKind::FailedPrecondition, "{err}");
            } else {
                let batches = result.expect("the scan succeeds").batches;
                let [batch] = batches.as_slice() else {
                    panic!("expected the one data item, got {} batches", batches.len());
                };
                assert_eq!(batch.schema(), manifest_batch().schema());
                assert_eq!(batch.num_rows(), 0);
            }
            assert_eq!(
                attempts.load(Ordering::SeqCst),
                if floored && !trailers { 2 } else { 1 }
            );
        }
    }
}
