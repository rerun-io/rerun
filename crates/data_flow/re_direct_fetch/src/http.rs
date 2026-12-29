//! HTTP range requests against object storage.

use std::sync::LazyLock;
use std::time::Duration;

use bytes::Bytes;
use re_protos::cloud::v1alpha1::ext::ETag;
use re_protos::common::v1alpha1::ext::SegmentId;
use re_span::Span;

use crate::error::{after_attempts, classify_http_status};
use crate::{DirectFetchError, ObjectVersion, RangeLayout};

/// How many times a direct fetch is attempted, retries included, before it fails for good.
pub const DIRECT_FETCH_MAX_ATTEMPTS: usize = 10;

/// Connect timeout for direct-URL (S3) fetches. Bounds DNS + TCP + TLS
/// setup so a hung connect cannot indefinitely hold a caller's concurrency
/// permit. Mirrors the gRPC client's 10s.
#[cfg(not(target_arch = "wasm32"))]
const DIRECT_FETCH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Idle read timeout for direct-URL fetches: the max gap between received
/// bytes. Idle-based (not a total-request cap) so a large-but-progressing
/// merged range is never falsely cancelled, while a stalled body still
/// releases a caller's concurrency permit.
#[cfg(not(target_arch = "wasm32"))]
const DIRECT_FETCH_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How long an unused connection stays in the pool before it is closed.
#[cfg(not(target_arch = "wasm32"))]
const DIRECT_FETCH_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Process-wide HTTP client for direct-URL (presigned object-store) chunk
/// fetches, so the connection pool stays warm across queries and partitions
/// instead of paying a cold handshake per partition.
///
/// HTTP/1 only: a single pooled HTTP/2 connection multiplexes every request and caps throughput
/// far below what parallel HTTP/1 connections reach against object storage.
///
/// On the web, the browser owns connections, pooling and timeouts.
///
/// Cloning is a cheap `Arc` bump that shares the same pool.
pub static DIRECT_FETCH_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    re_http::build_client(|| {
        let builder = reqwest::Client::builder();

        #[cfg(not(target_arch = "wasm32"))]
        let builder = builder
            .connect_timeout(DIRECT_FETCH_CONNECT_TIMEOUT)
            .read_timeout(DIRECT_FETCH_READ_TIMEOUT)
            .pool_idle_timeout(DIRECT_FETCH_POOL_IDLE_TIMEOUT)
            .http1_only();

        builder
    })
});

/// Build a GET for `file_range` of `url`.
pub fn build_range_request(
    http_client: &reqwest::Client,
    url: &reqwest::Url,
    file_range: Span<u64>,
    expected_etag: Option<&ETag>,
) -> Result<reqwest::Request, DirectFetchError> {
    // `Range` headers are inclusive, so an empty span has no end to ask for.
    let Some(range_end) = file_range.end().checked_sub(1) else {
        return Err(DirectFetchError::permanent(
            "refusing to fetch an empty byte range",
        ));
    };
    let range_start = file_range.start;

    let mut request = http_client
        .get(url.clone())
        .header("Range", format!("bytes={range_start}-{range_end}"));

    // If-Match makes the object store reject the request if the object changed.
    // It is not CORS-safelisted, so on the web the host must allow it, and browsers send a
    // preflight, which they cache for the host's `Access-Control-Max-Age`.
    if let Some(etag) = expected_etag.and_then(ETag::as_if_match) {
        request = request.header(reqwest::header::IF_MATCH, etag);
    }

    // Browsers may cache range responses, and serve those of an object that was since replaced.
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_cache();

    request
        .build()
        .map_err(|err| DirectFetchError::permanent(format!("Request builder error: {err}")))
}

/// The least throughput a request on the web is given time for, on top of
/// [`WEB_REQUEST_BASE_TIMEOUT`]: 2 Mbit/s, a slow but usable connection.
#[cfg(target_arch = "wasm32")]
const WEB_MIN_BYTES_PER_SECOND: u64 = 256 * 1024;

/// How long a request on the web may take before its first byte, matching the native connect
/// and read timeouts together.
#[cfg(target_arch = "wasm32")]
const WEB_REQUEST_BASE_TIMEOUT: Duration = Duration::from_secs(40);

/// Run `send` on `request`, whose body is `body_len` bytes long.
///
/// On the web, the browser has no connect or read timeout, and reqwest's timeout covers the
/// whole body, so the request gets one that grows with `body_len`.
/// Browser futures are not `Send`, so there `send` runs on the local executor.
pub async fn execute<T, Fut>(
    http_client: &reqwest::Client,
    request: reqwest::Request,
    body_len: u64,
    send: impl FnOnce(reqwest::Client, reqwest::Request) -> Fut + 'static,
) -> Result<T, DirectFetchError>
where
    T: Send + 'static,
    Fut: Future<Output = Result<T, DirectFetchError>> + 'static,
{
    cfg_select! {
        target_arch = "wasm32" => {
            let mut request = request;
            *request.timeout_mut() = Some(
                WEB_REQUEST_BASE_TIMEOUT
                    + Duration::from_secs(body_len / WEB_MIN_BYTES_PER_SECOND),
            );
            re_async::spawn_local_with_result(send(http_client.clone(), request))
                .await
                .unwrap_or_else(|_cancelled| {
                    Err(DirectFetchError::transient("HTTP request was cancelled"))
                })
        }
        _ => {
            _ = body_len;
            send(http_client.clone(), request).await
        }
    }
}

/// What the status and headers of a range response tell about the object.
pub struct RangeResponseHead {
    /// The version of the object the response came from.
    pub version: ObjectVersion,

    /// The object's total size, if the response told.
    pub object_size: Option<u64>,
}

/// Check the status and headers of the response to a request for `span` of an object.
///
/// Fails with [`crate::DirectFetchErrorKind::SourceChanged`] if the response describes another
/// version than `expected`, or another size than `expected_size`.
/// Otherwise fails if the server ignored the range, answered another range, or declared a body
/// longer than `span`, so that such a response costs no download.
/// `segment_id` names the segment in a `SourceChanged` error.
pub fn check_range_response(
    response: &reqwest::Response,
    span: Span<u64>,
    expected: &ObjectVersion,
    expected_size: Option<u64>,
    segment_id: Option<&SegmentId>,
) -> Result<RangeResponseHead, DirectFetchError> {
    let url = response.url();
    let error = |make_err: fn(String) -> DirectFetchError, msg: String| make_err(msg).with_url(url);
    let source_changed = || DirectFetchError::source_changed(segment_id).with_url(url);

    let content_length = response.content_length();
    let partial = match response.status() {
        reqwest::StatusCode::PARTIAL_CONTENT => true,

        // A range covering the whole object may be answered with the whole object.
        reqwest::StatusCode::OK if span.start == 0 && content_length == Some(span.len) => false,

        // Asking again gets the same answer, and skipping to the range could mean downloading
        // most of a large object.
        reqwest::StatusCode::OK => {
            return Err(error(
                DirectFetchError::permanent,
                format!(
                    "server ignored the Range header and answered a read at offset {} with the \
                     whole object",
                    span.start
                ),
            ));
        }

        status if status.is_success() => {
            return Err(error(
                DirectFetchError::permanent,
                format!("HTTP request returned status {status} instead of 206 Partial Content"),
            ));
        }

        reqwest::StatusCode::PRECONDITION_FAILED => return Err(source_changed()),

        status => return Err(classify_http_status(status).with_url(url)),
    };

    // A replaced object can make a valid request look invalid, e.g. by ending before `span`.
    let version = ObjectVersion::from_headers(response.headers());
    if expected.check(&version).is_err() {
        return Err(source_changed());
    }

    let object_size = if partial {
        // Missing on the web unless the host exposes it to the browser.
        let content_range = match response.headers().get(reqwest::header::CONTENT_RANGE) {
            None => None,
            Some(value) => Some(
                value
                    .to_str()
                    .ok()
                    .and_then(parse_content_range)
                    .ok_or_else(|| {
                        error(
                            DirectFetchError::permanent,
                            format!("server sent an invalid Content-Range: {value:?}"),
                        )
                    })?,
            ),
        };
        if let Some(content_range) = &content_range {
            if let (Some(size), Some(expected_size)) = (content_range.size, expected_size)
                && size != expected_size
            {
                return Err(source_changed());
            }
            if content_range.start != span.start {
                return Err(error(
                    DirectFetchError::permanent,
                    format!(
                        "server answered a read at offset {} with bytes from offset {}",
                        span.start, content_range.start
                    ),
                ));
            }
            if let Some(size) = content_range.size
                && size < span.end()
            {
                return Err(error(
                    DirectFetchError::permanent,
                    format!("the object is {size} bytes, too small to read {span:?}"),
                ));
            }
        }
        content_range.and_then(|content_range| content_range.size)
    } else {
        Some(span.len)
    };

    match content_length {
        Some(content_length) if content_length > span.len => {
            return Err(error(
                DirectFetchError::permanent,
                format!(
                    "server answered a {} byte range with a {content_length} byte body",
                    span.len
                ),
            ));
        }
        // On the web the body is buffered whole before its length is checked, so an unbounded
        // body could exhaust the browser's memory.
        None if cfg!(target_arch = "wasm32") => {
            return Err(error(
                DirectFetchError::permanent,
                "response has no Content-Length, so its size cannot be bounded".to_owned(),
            ));
        }
        Some(_) | None => {}
    }

    Ok(RangeResponseHead {
        version,
        object_size,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct ContentRange {
    /// Offset of the first byte the server answered with.
    start: u64,

    /// Total size of the object, unless the server gave `*`.
    size: Option<u64>,
}

/// Parse a `Content-Range: bytes {first}-{last}/{size}` header, where `size` may be `*`.
///
/// Returns `None` for the `bytes */{size}` form, which names no span (RFC 9110 §14.4), and for
/// a header that is not valid.
fn parse_content_range(header: &str) -> Option<ContentRange> {
    let (unit, range) = header.trim().split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }

    let (span, size) = range.trim().split_once('/')?;
    let (first, last) = span.split_once('-')?;

    let start: u64 = first.trim().parse().ok()?;
    let last: u64 = last.trim().parse().ok()?;
    let size: Option<u64> = match size.trim() {
        "*" => None,
        size => Some(size.parse().ok()?),
    };

    (start <= last && size.is_none_or(|size| last < size)).then_some(ContentRange { start, size })
}

/// The undecoded bytes and metadata of a fetched merged range.
pub struct FetchedRange {
    /// One buffer per chunk, in the order of the [`RangeLayout`] the range was fetched with.
    pub chunk_bytes: Vec<Bytes>,

    /// The version of the object the range came from, for telling a changed object from a
    /// corrupt one.
    pub version: ObjectVersion,

    /// The URL the range was fetched from, including its query.
    pub source_url: reqwest::Url,
}

/// Send one range request and split its body into one buffer per chunk of `layout`, without
/// decoding them.
///
/// `range_start` is where the requested range starts in the object.
/// Fails with [`crate::DirectFetchErrorKind::SourceChanged`] before reading the body if the
/// response describes another version than `expected`, or another size than `expected_size`.
/// `segment_id` names the segment in that error.
/// `http_client` must have a connection pool of its own, like [`DIRECT_FETCH_HTTP_CLIENT`],
/// because the request is sent on the current runtime.
pub async fn fetch_range_bytes(
    http_client: &reqwest::Client,
    request: reqwest::Request,
    range_start: u64,
    layout: RangeLayout,
    expected: &ObjectVersion,
    expected_size: Option<u64>,
    segment_id: Option<&SegmentId>,
) -> Result<FetchedRange, DirectFetchError> {
    #[expect(clippy::disallowed_methods)] // The caller guarantees a connection pool of its own.
    let response = http_client.execute(request).await?;

    let span = Span::from_start_len(range_start, layout.total_len() as u64);
    let RangeResponseHead { version, .. } =
        check_range_response(&response, span, expected, expected_size, segment_id)?;
    let source_url = response.url().clone();

    // A short body is worth retrying, a long one will not get better.
    let body_error = |make_err: fn(String) -> DirectFetchError, err: &dyn std::error::Error| {
        make_err(format!("failed to read body: {err}")).with_url(&source_url)
    };

    let chunk_bytes = {
        let mut sink = layout.sink();
        cfg_select! {
            target_arch = "wasm32" => {
                let body = response.bytes().await.map_err(|err| body_error(DirectFetchError::transient, &err))?;
                sink.write(&body).map_err(|err| body_error(DirectFetchError::permanent, &err))?;
            }
            _ => {
                use futures::StreamExt as _;
                let mut stream = response.bytes_stream();
                while let Some(frame) = stream.next().await {
                    let src = frame.map_err(|err| body_error(DirectFetchError::transient, &err))?;
                    sink.write(&src).map_err(|err| body_error(DirectFetchError::permanent, &err))?;
                }
            }
        }
        sink.finish()
            .map_err(|err| body_error(DirectFetchError::transient, &err))?
    };

    Ok(FetchedRange {
        chunk_bytes,
        version,
        source_url,
    })
}

/// Why [`retry_direct_fetch`] gave up.
#[derive(Debug)]
pub enum RetryFailure {
    /// An attempt failed with an error that retrying would not fix.
    NonRetryable {
        /// The 1-based number of the failed attempt.
        attempt: usize,

        /// The error of that attempt.
        err: DirectFetchError,
    },

    /// All [`DIRECT_FETCH_MAX_ATTEMPTS`] attempts failed with retryable errors.
    ///
    /// The error says so, includes the last attempt's message, and keeps its kind.
    Exhausted(DirectFetchError),
}

impl RetryFailure {
    /// The error to report to the caller.
    pub fn into_error(self) -> DirectFetchError {
        match self {
            Self::NonRetryable { err, .. } | Self::Exhausted(err) => err,
        }
    }
}

/// Run `attempt` until it succeeds, fails with a non-retryable error, or has run
/// [`DIRECT_FETCH_MAX_ATTEMPTS`] times.
///
/// Between attempts it sleeps with jittered exponential backoff (base 100ms, max 3s), matching
/// the gRPC retry settings. `on_retry(attempt, sleep)` runs before each sleep.
/// Log messages do not name the request, so run this inside a span that does.
pub async fn retry_direct_fetch<T, Fut>(
    mut attempt: impl FnMut() -> Fut,
    mut on_retry: impl FnMut(usize, Duration),
) -> Result<T, RetryFailure>
where
    Fut: Future<Output = Result<T, DirectFetchError>>,
{
    let mut backoff_gen =
        re_backoff::BackoffGenerator::new(Duration::from_millis(100), Duration::from_secs(3))
            .expect("base is less than max");

    let mut last_err: Option<DirectFetchError> = None;
    for attempt_nr in 1..=DIRECT_FETCH_MAX_ATTEMPTS {
        if last_err.is_some() {
            let backoff = backoff_gen.gen_next();
            let jittered = backoff.jittered();
            re_log::debug!(
                "Direct fetch retry attempt {attempt_nr}/{DIRECT_FETCH_MAX_ATTEMPTS} after {jittered:?}"
            );
            on_retry(attempt_nr, jittered);
            backoff.sleep().await;
        }

        match attempt().await {
            Ok(value) => {
                if attempt_nr > 1 {
                    re_log::debug!("Direct fetch succeeded on attempt {attempt_nr}");
                }
                return Ok(value);
            }
            Err(err) if err.is_retryable() => {
                re_log::debug!(
                    "Direct fetch failure (attempt {attempt_nr}/{DIRECT_FETCH_MAX_ATTEMPTS}): {err}"
                );
                last_err = Some(err);
            }
            Err(err) => {
                return Err(RetryFailure::NonRetryable {
                    attempt: attempt_nr,
                    err,
                });
            }
        }
    }

    let err = last_err.expect("at least one attempt was made");
    Err(RetryFailure::Exhausted(after_attempts(
        &err,
        DIRECT_FETCH_MAX_ATTEMPTS,
    )))
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use crate::DirectFetchErrorKind;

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

    fn layout(spans: &[(u64, u64)]) -> RangeLayout {
        let spans: Vec<_> = spans
            .iter()
            .map(|&(start, len)| Span::from_start_len(start, len))
            .collect();
        RangeLayout::new(spans.iter()).unwrap()
    }

    async fn fetch(
        url: &str,
        range_start: u64,
        spans: &[(u64, u64)],
    ) -> Result<FetchedRange, DirectFetchError> {
        let client = re_http::test_client();
        let request = client.get(url).build().unwrap();
        fetch_range_bytes(
            &client,
            request,
            range_start,
            layout(spans),
            &ObjectVersion::default(),
            None,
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

        assert!(err.is_retryable(), "{err:?}");
        assert!(
            err.message().contains("body ended after 7 of 9 bytes"),
            "{err:?}"
        );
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
        assert!(!err.is_retryable(), "{err:?}");
        assert!(
            err.message().contains("ignored the Range header"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn ok_response_for_a_range_past_the_start_is_not_retryable() {
        let url = serve_once(http_response("200 OK", b"whole object")).await;

        let err = fetch(&url, 100, &[(0, 3)]).await.err().unwrap();

        assert!(!err.is_retryable(), "{err:?}");
        assert!(
            err.message().contains("ignored the Range header"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn chunked_body_longer_than_the_range_is_not_retryable() {
        let url = serve_once(chunked_http_response("206 Partial Content", b"abc__defg_")).await;

        let err = fetch(&url, 100, &[(0, 3), (5, 4)]).await.err().unwrap();

        assert!(!err.is_retryable(), "{err:?}");
        assert!(
            err.message().contains("longer than the 9 requested bytes"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn precondition_failed_is_source_changed() {
        let url = serve_once(http_response("412 Precondition Failed", b"")).await;

        let err = fetch(&url, 100, &[(0, 3)]).await.err().unwrap();

        assert_eq!(err.kind(), DirectFetchErrorKind::SourceChanged);
    }

    #[test]
    fn parses_a_content_range() {
        assert_eq!(
            parse_content_range("bytes 100-199/1000"),
            Some(ContentRange {
                start: 100,
                size: Some(1000)
            })
        );
        assert_eq!(
            parse_content_range("bytes 0-0/1"),
            Some(ContentRange {
                start: 0,
                size: Some(1)
            })
        );
        assert_eq!(
            parse_content_range("bytes 0-9/*"),
            Some(ContentRange {
                start: 0,
                size: None
            })
        );
    }

    #[test]
    fn rejects_a_content_range_it_cannot_use() {
        assert!(parse_content_range("bytes */1000").is_none());
        assert!(parse_content_range("items 0-99/1000").is_none());
        assert!(parse_content_range("bytes 900-1999/1000").is_none());
        assert!(parse_content_range("bytes 99-0/1000").is_none());
        assert!(parse_content_range("").is_none());
        assert!(parse_content_range("bytes 0-99").is_none());
    }

    /// Check a `206` response with `headers` to a read of 10 bytes at offset 1000 of a 5000 byte
    /// object whose `ETag` was `"old"`.
    fn check_partial_response(
        headers: &[(&str, &str)],
    ) -> Result<RangeResponseHead, DirectFetchError> {
        let mut response = ::http::Response::builder().status(206);
        for (name, value) in headers {
            response = response.header(*name, *value);
        }
        let response = reqwest::Response::from(response.body(Vec::<u8>::new()).unwrap());
        let expected = ObjectVersion {
            etag: Some(ETag::new("\"old\"")),
            last_modified: None,
        };
        check_range_response(
            &response,
            Span::from_start_len(1000, 10),
            &expected,
            Some(5000),
            None,
        )
    }

    #[test]
    fn checks_the_content_range_of_a_partial_response() {
        let kind = |headers: &[(&str, &str)]| {
            check_partial_response(headers)
                .map(|head| head.object_size)
                .map_err(|err| err.kind())
        };

        assert_eq!(
            kind(&[("content-range", "bytes 1000-1009/5000")]),
            Ok(Some(5000))
        );
        assert_eq!(kind(&[("content-range", "bytes 1000-1009/*")]), Ok(None));
        assert_eq!(kind(&[]), Ok(None));

        for invalid in [
            "bytes 0-9/*",
            "bytes 0-9/5000",
            "bytes 1000-1009",
            "items 1000-1009/5000",
        ] {
            assert_eq!(
                kind(&[("content-range", invalid)]),
                Err(DirectFetchErrorKind::Permanent),
                "{invalid}"
            );
        }
    }

    /// A replacement is reported as such, even when the response also looks invalid for the
    /// requested range.
    #[test]
    fn a_partial_response_of_another_version_or_size_is_source_changed() {
        for headers in [
            &[("etag", "\"new\""), ("content-range", "bytes 0-9/5000")][..],
            &[("content-range", "bytes 1000-1009/6000")][..],
        ] {
            let err = check_partial_response(headers).err().unwrap();
            assert_eq!(
                err.kind(),
                DirectFetchErrorKind::SourceChanged,
                "{headers:?}"
            );
        }
    }

    /// Runs [`retry_direct_fetch`] with attempts that fail with `failures` in order and then
    /// succeed, returning the result, the number of attempts, and the attempt numbers that
    /// `on_retry` saw.
    async fn run_retry(
        failures: Vec<DirectFetchError>,
    ) -> (Result<(), RetryFailure>, usize, Vec<usize>) {
        let failures = std::cell::RefCell::new(failures.into_iter());
        let attempts = std::cell::Cell::new(0);
        let mut retried = Vec::new();
        let result = retry_direct_fetch(
            || {
                attempts.set(attempts.get() + 1);
                let failure = failures.borrow_mut().next();
                async move { failure.map_or(Ok(()), Err) }
            },
            |attempt, _sleep| retried.push(attempt),
        )
        .await;
        (result, attempts.get(), retried)
    }

    fn transient() -> DirectFetchError {
        DirectFetchError::transient("connection reset")
    }

    #[tokio::test(start_paused = true)]
    async fn retries_transient_errors_until_success() {
        let (result, attempts, retried) = run_retry(vec![transient(), transient()]).await;

        assert!(result.is_ok());
        assert_eq!(attempts, 3);
        assert_eq!(
            retried,
            [2, 3],
            "on_retry gets the number of the attempt it precedes"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn stops_at_the_first_non_retryable_error() {
        let failures = vec![transient(), DirectFetchError::permanent("forbidden")];
        let (result, attempts, retried) = run_retry(failures).await;

        let Err(RetryFailure::NonRetryable { attempt, err }) = result else {
            panic!("expected a non-retryable failure");
        };
        assert_eq!(attempt, 2);
        assert_eq!(err.message(), "forbidden");
        assert_eq!(attempts, 2);
        assert_eq!(retried, [2]);
    }

    #[tokio::test(start_paused = true)]
    async fn gives_up_after_max_retries() {
        let failures = std::iter::repeat_with(transient)
            .take(DIRECT_FETCH_MAX_ATTEMPTS + 1)
            .collect();
        let (result, attempts, retried) = run_retry(failures).await;

        let Err(RetryFailure::Exhausted(err)) = result else {
            panic!("expected the retries to run out");
        };
        assert_eq!(attempts, DIRECT_FETCH_MAX_ATTEMPTS);
        assert_eq!(retried, (2..=DIRECT_FETCH_MAX_ATTEMPTS).collect::<Vec<_>>());
        assert_eq!(
            err.message(),
            format!("request failed after {DIRECT_FETCH_MAX_ATTEMPTS} attempts: connection reset")
        );
        assert_eq!(err.kind(), DirectFetchErrorKind::Transient);
    }

    /// S3 throttles with 503, so that must not count as a server error.
    #[test]
    fn classifies_throttling() {
        for status in [
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let err = classify_http_status(status);
            assert_eq!(err.kind(), DirectFetchErrorKind::Throttled, "{status}");
            assert!(err.is_retryable(), "{status}");
        }
        assert_eq!(
            classify_http_status(reqwest::StatusCode::INTERNAL_SERVER_ERROR).kind(),
            DirectFetchErrorKind::Transient
        );
    }

    #[tokio::test(start_paused = true)]
    async fn throttling_survives_running_out_of_retries() {
        let failures = std::iter::repeat_with(|| {
            classify_http_status(reqwest::StatusCode::SERVICE_UNAVAILABLE)
        })
        .take(DIRECT_FETCH_MAX_ATTEMPTS)
        .collect();
        let (result, _, _) = run_retry(failures).await;

        let Err(RetryFailure::Exhausted(err)) = result else {
            panic!("expected the retries to run out");
        };
        assert_eq!(err.kind(), DirectFetchErrorKind::Throttled);
    }
}
