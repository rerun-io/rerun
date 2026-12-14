//! Positional reads of one remote object, served by HTTP range requests.

use std::io;
use std::sync::Arc;

use re_async::AsyncReadAt;
use re_protos::cloud::v1alpha1::ext::url_strip_query;
use re_span::Span;
use tracing::Instrument as _;

use crate::error::classify_http_status;
use crate::http::{RangeResponseHead, check_range_response};
use crate::{
    DirectFetchError, DirectFetchErrorKind, ObjectVersion, RetryFailure, build_range_request,
    retry_direct_fetch,
};

/// How many bytes of the object's tail [`HttpRangeReader::open`] caches.
///
/// The footer of a typical RRD fits in this block, so reading it costs no further requests.
const DEFAULT_TAIL_BYTES: u64 = 1024 * 1024;

/// How long [`SharedReaders`] reuses a reader.
///
/// Long enough to cover opening an object twice in a row, e.g. to probe it and then to register
/// it, short enough that the next open after a pause sees a replaced object.
const SHARED_READER_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// How many readers [`SharedReaders`] keeps.
///
/// Each one holds up to [`DEFAULT_TAIL_BYTES`] of cached tail, so this bounds the cache to 16 MiB.
const MAX_SHARED_READERS: usize = 16;

/// How many bytes of the object's head [`HttpRangeReader::open`] caches: an RRD's stream header.
const HEAD_BYTES: u64 = re_log_encoding::StreamHeader::ENCODED_SIZE_BYTES as u64;

/// Positional reads of a remote object, served by HTTP range requests.
///
/// Reads after the first fail with [`crate::DirectFetchErrorKind::SourceChanged`] instead of
/// reading a replaced object, as far as [`ObjectVersion::check`] can tell.
/// On native, they also carry the object's `ETag` as `If-Match`.
/// On the web, requests carry no header but a single-range `Range`, which the Fetch standard
/// treats as CORS-safelisted, so browsers that follow it send no preflight.
///
/// Clones share the cached head and tail, and the HTTP client's connections.
#[derive(Clone)]
pub struct HttpRangeReader {
    http_client: reqwest::Client,
    url: url::Url,
    size: u64,

    /// The version the object's first response described.
    version: ObjectVersion,

    cache: Arc<Cache>,
}

/// Blocks of the object read while opening it.
struct Cache {
    /// The span `[0, head.len())`.
    head: bytes::Bytes,

    /// The span `[size - tail.len(), size)`.
    tail: bytes::Bytes,
}

impl HttpRangeReader {
    /// Open a remote object for positional reads, learning its size and caching its head and tail.
    ///
    /// Fails, without downloading the object, if the server does not honor range requests.
    /// Also fails if the object's size cannot be learned, since every later read depends on it.
    ///
    /// `http_client` must have a connection pool of its own, like
    /// [`crate::DIRECT_FETCH_HTTP_CLIENT`], because requests are sent on the current runtime.
    pub async fn open(
        http_client: reqwest::Client,
        url: url::Url,
    ) -> Result<Self, DirectFetchError> {
        Self::open_caching_tail(http_client, url, DEFAULT_TAIL_BYTES).await
    }

    /// Like [`Self::open`], caching `tail_bytes` of the object's tail, so that tests can read past
    /// the cache of a small object.
    #[cfg(feature = "testing")]
    pub async fn open_with_tail(
        http_client: reqwest::Client,
        url: url::Url,
        tail_bytes: u64,
    ) -> Result<Self, DirectFetchError> {
        Self::open_caching_tail(http_client, url, tail_bytes).await
    }

    async fn open_caching_tail(
        http_client: reqwest::Client,
        url: url::Url,
        tail_bytes: u64,
    ) -> Result<Self, DirectFetchError> {
        // A bounded head read rather than a suffix range: Azure rejects suffix ranges.
        let head = get_range(
            &http_client,
            &url,
            Span::from_start_len(0, HEAD_BYTES),
            &ObjectVersion::default(),
            None,
        )
        .await?;

        let version = head.version;
        let size = match head.object_size {
            Some(size) => size,

            // Browsers hide `Content-Range` unless the host exposes it, while `Content-Length` is
            // always readable.
            None => content_length_from_head(&http_client, &url).await?,
        };

        let tail_len = tail_bytes.min(size);
        let tail = if tail_len == 0 {
            bytes::Bytes::new()
        } else {
            let span = Span::from_start_len(size - tail_len, tail_len);
            get_range(&http_client, &url, span, &version, Some(size))
                .await
                .map_err(|err| {
                    if err.kind() == DirectFetchErrorKind::SourceChanged {
                        // Opening it again reads one version throughout.
                        DirectFetchError::transient(
                            "the object was replaced while it was being opened; open it again",
                        )
                        .with_url(url.as_str())
                    } else {
                        err
                    }
                })?
                .bytes
        };

        Ok(Self {
            http_client,
            url,
            size,
            version,
            cache: Arc::new(Cache {
                head: head.bytes,
                tail,
            }),
        })
    }

    /// The URL without its query, safe to show in diagnostics.
    ///
    /// The query of a presigned URL carries credentials.
    pub fn redacted_url(&self) -> &str {
        url_strip_query(self.url.as_str())
    }

    /// The object's size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The object's URL, query included.
    pub fn url(&self) -> &url::Url {
        &self.url
    }

    /// The version the object had when it was opened.
    pub fn version(&self) -> &ObjectVersion {
        &self.version
    }

    /// The client whose connections this reader uses.
    pub fn http_client(&self) -> &reqwest::Client {
        &self.http_client
    }

    /// The bytes of `span` if they were cached at open time, so reading them costs no request.
    pub fn cached(&self, span: Span<u64>) -> Option<bytes::Bytes> {
        let end = span.start.checked_add(span.len)?;

        let head = &self.cache.head;
        if end <= head.len() as u64 {
            return Some(head.slice(span.start as usize..end as usize));
        }

        let tail = &self.cache.tail;
        let tail_start = self.size.checked_sub(tail.len() as u64)?;
        if tail_start <= span.start && end <= self.size {
            let start = (span.start - tail_start) as usize;
            return Some(tail.slice(start..start + span.len as usize));
        }

        None
    }
}

#[async_trait::async_trait]
impl AsyncReadAt for HttpRangeReader {
    async fn read_exact_at(&self, span: Span<u64>) -> io::Result<bytes::Bytes> {
        if span.len == 0 {
            return Ok(bytes::Bytes::new());
        }

        if span
            .start
            .checked_add(span.len)
            .is_none_or(|end| end > self.size)
        {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "read of {span:?} reaches past the end of the {} byte object\nURL: {}",
                    self.size,
                    self.redacted_url()
                ),
            ));
        }

        if let Some(bytes) = self.cached(span) {
            return Ok(bytes);
        }

        get_range(
            &self.http_client,
            &self.url,
            span,
            &self.version,
            Some(self.size),
        )
        .await
        .map(|range| range.bytes)
        .map_err(io::Error::other)
    }

    async fn size(&self) -> io::Result<u64> {
        Ok(self.size)
    }
}

impl std::fmt::Debug for HttpRangeReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRangeReader")
            .field("url", &self.redacted_url())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Readers opened recently, so that opening one object twice in quick succession, e.g. to probe
/// it and then to register it, reads its head and tail once.
///
/// Clones share the readers.
#[derive(Clone, Default)]
pub struct SharedReaders {
    recent: Arc<re_mutex::Mutex<Vec<(web_time::Instant, HttpRangeReader)>>>,
}

impl SharedReaders {
    /// [`HttpRangeReader::open`], or a reader opened for the same URL within the last 30 s.
    ///
    /// A reused reader keeps the client it was opened with, and may describe an object that has
    /// since been replaced; its reads then fail with
    /// [`crate::DirectFetchErrorKind::SourceChanged`].
    /// Two concurrent opens of a URL that is not cached both open it.
    /// `http_client` must have a connection pool of its own, as for [`HttpRangeReader::open`].
    pub async fn open(
        &self,
        http_client: reqwest::Client,
        url: url::Url,
    ) -> Result<HttpRangeReader, DirectFetchError> {
        {
            let mut recent = self.recent.lock();
            recent.retain(|(opened_at, _)| opened_at.elapsed() < SHARED_READER_TTL);
            if let Some((_, reader)) = recent.iter().find(|(_, reader)| reader.url == url) {
                return Ok(reader.clone());
            }
        }

        let reader = HttpRangeReader::open(http_client, url).await?;
        let mut recent = self.recent.lock();
        if recent.len() >= MAX_SHARED_READERS {
            recent.remove(0);
        }
        recent.push((web_time::Instant::now(), reader.clone()));
        Ok(reader)
    }
}

/// The body of a range response.
struct RangeBody {
    /// Exactly the requested span of the object.
    bytes: bytes::Bytes,

    /// The object's total size, if the server told.
    object_size: Option<u64>,

    /// The version of the object the response came from.
    version: ObjectVersion,
}

/// `GET` the bytes of `span` from `url`, retrying failures that may be transient.
///
/// Checks the status and headers before reading the body, so a server that ignores `Range`, or
/// declares a body of another length, costs no download.
/// Fails unless the body is exactly `span`, and with
/// [`crate::DirectFetchErrorKind::SourceChanged`] if the object is not `expected`, or not
/// `expected_size` bytes.
async fn get_range(
    http_client: &reqwest::Client,
    url: &url::Url,
    span: Span<u64>,
    expected: &ObjectVersion,
    expected_size: Option<u64>,
) -> Result<RangeBody, DirectFetchError> {
    retry_direct_fetch(
        || async {
            let request =
                build_range_request(http_client, url.as_str(), span, expected.etag.as_ref())?;
            let url = url.clone();
            let expected = expected.clone();
            crate::http::execute(
                http_client,
                request,
                span.len,
                move |http_client, request| async move {
                    send_range_request(&http_client, request, &url, span, &expected, expected_size)
                        .await
                },
            )
            .await
        },
        |_, _| {},
    )
    .instrument(tracing::debug_span!(
        "direct_fetch_range",
        start = span.start,
        len = span.len
    ))
    .await
    .map_err(RetryFailure::into_error)
}

async fn send_range_request(
    http_client: &reqwest::Client,
    request: reqwest::Request,
    url: &url::Url,
    span: Span<u64>,
    expected: &ObjectVersion,
    expected_size: Option<u64>,
) -> Result<RangeBody, DirectFetchError> {
    #[expect(clippy::disallowed_methods)] // The caller guarantees a connection pool of its own.
    let response = http_client.execute(request).await?;
    let RangeResponseHead {
        version,
        object_size,
    } = check_range_response(&response, span, expected, expected_size, None)?;

    // The server chose this length, so asking again gets the same answer.
    // Servers shorten a range past the end of the object, and without a visible `Content-Range`
    // this is the only sign of it.
    if let Some(content_length) = response.content_length()
        && content_length < span.len
    {
        return Err(DirectFetchError::permanent(format!(
            "server answered a {} byte range with a {content_length} byte body; the object may \
             be too small to read {span:?}",
            span.len
        ))
        .with_url(url.as_str()));
    }

    let bytes = read_body(response, span.len, url).await?;

    if bytes.len() as u64 != span.len {
        // A body cut short in transit may arrive whole next time.
        return Err(DirectFetchError::transient(format!(
            "server answered a {} byte range with {} bytes",
            span.len,
            bytes.len()
        ))
        .with_url(url.as_str()));
    }

    Ok(RangeBody {
        bytes,
        object_size,
        version,
    })
}

/// The body of `response`, unless it is longer than `max_len` bytes.
///
/// On the web, the caller must bound the body's size beforehand, since it is buffered whole.
async fn read_body(
    response: reqwest::Response,
    max_len: u64,
    url: &url::Url,
) -> Result<bytes::Bytes, DirectFetchError> {
    let read_error = |err: reqwest::Error| {
        DirectFetchError::transient(format!("failed to read body: {err}")).with_url(url.as_str())
    };

    cfg_select! {
        target_arch = "wasm32" => {
            _ = max_len;
            response.bytes().await.map_err(read_error)
        }
        _ => {
            use futures::StreamExt as _;
            let mut body = bytes::BytesMut::new();
            let mut stream = response.bytes_stream();
            while let Some(frame) = stream.next().await {
                let frame = frame.map_err(read_error)?;
                if (body.len() + frame.len()) as u64 > max_len {
                    return Err(DirectFetchError::permanent(format!(
                        "server answered a {max_len} byte range with a longer body"
                    ))
                    .with_url(url.as_str()));
                }
                body.extend_from_slice(&frame);
            }
            Ok(body.freeze())
        }
    }
}

/// The size of the object, from the `Content-Length` of a `HEAD` request, retrying failures that
/// may be transient.
async fn content_length_from_head(
    http_client: &reqwest::Client,
    url: &url::Url,
) -> Result<u64, DirectFetchError> {
    retry_direct_fetch(
        || async {
            let request = http_client.head(url.clone());
            // See `build_range_request`.
            #[cfg(target_arch = "wasm32")]
            let request = request.fetch_cache_no_cache();
            let request = request.build().map_err(|err| {
                DirectFetchError::permanent(format!("Request builder error: {err}"))
            })?;
            let url = url.clone();
            crate::http::execute(
                http_client,
                request,
                0,
                move |http_client, request| async move {
                    send_head_request(&http_client, request, &url).await
                },
            )
            .await
        },
        |_, _| {},
    )
    .instrument(tracing::debug_span!("direct_fetch_head"))
    .await
    .map_err(RetryFailure::into_error)
}

async fn send_head_request(
    http_client: &reqwest::Client,
    request: reqwest::Request,
    url: &url::Url,
) -> Result<u64, DirectFetchError> {
    #[expect(clippy::disallowed_methods)] // The caller guarantees a connection pool of its own.
    let response = http_client.execute(request).await?;

    let status = response.status();
    if !status.is_success() {
        let err = classify_http_status(status);

        // A presigned URL covers one method, so a fresh URL signed for `GET` is refused too.
        let refuses_head = err.kind() == DirectFetchErrorKind::Refused
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
            || status == reqwest::StatusCode::NOT_IMPLEMENTED;
        if !refuses_head {
            return Err(err.with_url(url.as_str()));
        }

        let hint = if cfg!(target_arch = "wasm32") {
            " Expose it to the browser with `Access-Control-Expose-Headers: Content-Range`."
        } else {
            ""
        };
        return Err(DirectFetchError::permanent(format!(
            "cannot learn the object's size: range responses carry no readable Content-Range, \
             and the server answered HEAD with {status}.{hint}"
        ))
        .with_url(url.as_str()));
    }

    content_length(response.headers()).ok_or_else(|| {
        DirectFetchError::permanent(
            "cannot learn the object's size: the server exposes neither Content-Range nor a \
             Content-Length on HEAD",
        )
        .with_url(url.as_str())
    })
}

/// The `Content-Length` header, read directly: a `HEAD` response has no body to size.
fn content_length(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}
