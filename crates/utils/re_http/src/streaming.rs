use std::convert::Infallible;
use std::pin::Pin;
use std::time::Duration;

use futures::channel::{mpsc, oneshot};
use futures::future::Either;
use futures::{SinkExt as _, Stream, StreamExt as _, TryStreamExt as _};

use crate::{Error, RequestBuilder, StatusCode, Url, header};

/// How many downloaded chunks may wait for the consumer.
///
/// When that many wait, the download pauses.
/// This bounds the memory use of a consumer that is slower than the network.
const MAX_PENDING_CHUNKS: usize = 16;

/// A response whose body arrives chunk by chunk.
///
/// Dropping it cancels the download.
#[derive(Debug)]
pub struct StreamingResponse {
    /// The final URL, after redirects.
    pub url: Url,

    /// The HTTP status code.
    pub status: StatusCode,

    /// The response headers.
    pub headers: header::HeaderMap,

    chunks: mpsc::Receiver<Result<bytes::Bytes, Error>>,

    /// The download stops when this is dropped.
    _keep_alive: oneshot::Receiver<Infallible>,
}

impl StreamingResponse {
    /// The next chunk of the body, or `None` at the end of the body.
    ///
    /// The body ends after the first error.
    pub async fn next_chunk(&mut self) -> Result<Option<bytes::Bytes>, Error> {
        self.chunks.next().await.transpose()
    }
}

/// The sending half of a body.
///
/// If it is dropped before the body is complete, e.g. because the download panicked,
/// the consumer gets an error instead of what looks like the end of the body.
struct BodySender {
    tx_chunk: mpsc::Sender<Result<bytes::Bytes, Error>>,
    is_complete: bool,
}

impl Drop for BodySender {
    fn drop(&mut self) {
        if !self.is_complete {
            // This fails if the consumer is gone, and then nobody wants the error.
            self.tx_chunk.try_send(Err(Error::Canceled)).ok();
        }
    }
}

/// What [`fail_on_stall`] keeps between two chunks.
struct StallState<Body, Timer> {
    body: Pin<Box<Body>>,
    timer: Pin<Box<Timer>>,

    /// Whether a chunk arrived since `timer` was armed.
    got_chunk: bool,
}

/// Sends the request, and returns when the response headers have arrived.
///
/// Use this instead of [`crate::fetch()`] for a body that is too large to keep in memory,
/// or that is useful before it is complete.
/// A slow consumer of the body does not block the thread that all requests share.
///
/// Any HTTP status, including 4xx and 5xx, gives `Ok`; see [`Error`].
/// If no body data arrives for [`crate::STALL_TIMEOUT`], the body ends with [`Error::Stalled`].
/// Waiting for the consumer of this body does not count.
/// On HTTP/2, consumers that stop reading can use up the flow-control window of the connection,
/// and so stall other requests to the same host.
/// Unlike [`crate::fetch()`], this does not handle `data:` URLs.
/// The returned future is `Send` on all targets.
/// Dropping it cancels the request.
/// Its `tracing` span lasts until the body ends or the [`StreamingResponse`] is dropped.
// No fields: request URLs can carry credentials, such as presigned query parameters.
#[tracing::instrument(level = "info", skip_all)]
pub async fn fetch_streaming(request: RequestBuilder) -> Result<StreamingResponse, Error> {
    let (tx_head, rx_head) = oneshot::channel();
    // The channel holds one message per sender more than its buffer.
    let (tx_chunk, chunks) = mpsc::channel(MAX_PENDING_CHUNKS - 1);
    let (mut tx_keep_alive, keep_alive) = oneshot::channel();

    crate::spawn(async move {
        let download = async move {
            #[expect(clippy::disallowed_methods)] // This is how `re_http` sends.
            let response = match request.send().await {
                Ok(response) => response,
                Err(err) => {
                    // The receiver is only gone if the caller canceled the request.
                    tx_head.send(Err(Error::from(err))).ok();
                    return;
                }
            };

            let head = (
                response.url().clone(),
                response.status(),
                response.headers().clone(),
            );
            if tx_head.send(Ok(head)).is_err() {
                return;
            }

            forward_body(
                response.bytes_stream().err_into(),
                crate::STALL_TIMEOUT,
                tx_chunk,
            )
            .await;
        };

        let canceled = tx_keep_alive.cancellation();
        futures::pin_mut!(download, canceled);
        futures::future::select(download, canceled).await;
    });

    let (url, status, headers) = rx_head.await.unwrap_or(Err(Error::Canceled))?;
    Ok(StreamingResponse {
        url,
        status,
        headers,
        chunks,
        _keep_alive: keep_alive,
    })
}

/// Ends `body` with [`Error::Stalled`] after a whole `stall_timeout` without a chunk.
///
/// One timer serves many chunks: it is re-armed only when it fires,
/// so a download sets one timer per `stall_timeout` instead of one per chunk,
/// and a stall is detected after between one and two `stall_timeout`.
/// On the web, each timer is a `setTimeout` of the browser, which is not free.
/// Time between polls, e.g. while the consumer is slow, never counts as a stall.
pub fn fail_on_stall(
    body: impl Stream<Item = Result<bytes::Bytes, Error>>,
    stall_timeout: Duration,
) -> impl Stream<Item = Result<bytes::Bytes, Error>> {
    let state = StallState {
        body: Box::pin(body),
        timer: Box::pin(re_async::sleep(stall_timeout)),
        got_chunk: false,
    };
    futures::stream::unfold(Some(state), move |state| async move {
        let mut state = state?;
        loop {
            let StallState { body, timer, .. } = &mut state;
            let next = match futures::future::select(body.next(), timer.as_mut()).await {
                Either::Left((next, _)) => Some(next),
                Either::Right(((), _)) => None,
            };
            match next {
                Some(Some(chunk)) => {
                    state.got_chunk = true;
                    return Some((chunk, Some(state)));
                }
                Some(None) => return None,
                None if state.got_chunk => {
                    state.got_chunk = false;
                    state.timer = Box::pin(re_async::sleep(stall_timeout));
                }
                None => {
                    let stalled = Error::Stalled {
                        timeout: stall_timeout,
                    };
                    return Some((Err(stalled), None));
                }
            }
        }
    })
}

/// Sends `body` to the consumer, chunk by chunk, and stops after the first error.
async fn forward_body(
    body: impl Stream<Item = Result<bytes::Bytes, Error>>,
    stall_timeout: Duration,
    tx_chunk: mpsc::Sender<Result<bytes::Bytes, Error>>,
) {
    let mut sender = BodySender {
        tx_chunk,
        is_complete: false,
    };

    let mut body = std::pin::pin!(fail_on_stall(body, stall_timeout));
    while let Some(chunk) = body.next().await {
        let is_last = chunk.is_err();
        if sender.tx_chunk.send(chunk).await.is_err() || is_last {
            break;
        }
    }

    sender.is_complete = true;
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn streams_the_body() -> Result<(), Error> {
        futures::executor::block_on(async {
            let url = crate::test_server::serve_once(
                tiny_http::Response::from_string("not found").with_status_code(404),
            );
            let mut response = fetch_streaming(crate::client::loopback_client()?.get(url)).await?;
            assert_eq!(response.status, StatusCode::NOT_FOUND);

            let mut body = Vec::new();
            while let Some(chunk) = response.next_chunk().await? {
                body.extend_from_slice(&chunk);
            }
            assert_eq!(body, b"not found");
            Ok(())
        })
    }

    /// A download that dies must not look like the end of the body.
    #[test]
    fn a_panic_in_the_download_is_an_error() {
        let body = futures::stream::iter([false, true]).map(|is_broken| {
            assert!(!is_broken, "the download broke");
            Ok(bytes::Bytes::from_static(b"chunk"))
        });
        let (tx_chunk, chunks) = mpsc::channel(MAX_PENDING_CHUNKS);
        crate::spawn(forward_body(body, crate::STALL_TIMEOUT, tx_chunk));

        let chunks: Vec<_> = futures::executor::block_on(chunks.collect());
        assert!(
            matches!(chunks.as_slice(), [Ok(_), Err(Error::Canceled)]),
            "unexpected chunks: {chunks:?}"
        );
    }

    #[test]
    fn a_stalled_body_is_an_error() {
        let body = futures::stream::iter([Ok(bytes::Bytes::from_static(b"chunk"))])
            .chain(futures::stream::pending());
        let (tx_chunk, chunks) = mpsc::channel(MAX_PENDING_CHUNKS);
        crate::spawn(forward_body(body, Duration::from_millis(100), tx_chunk));

        let chunks: Vec<_> = futures::executor::block_on(chunks.collect());
        assert!(
            matches!(chunks.as_slice(), [Ok(_), Err(Error::Stalled { .. })]),
            "unexpected chunks: {chunks:?}"
        );
    }

    /// Chunks that keep coming, each well within the timeout, are no stall, however long it takes.
    #[test]
    fn a_trickling_body_is_not_a_stall() {
        let stall_timeout = Duration::from_millis(200);
        let num_chunks = 25;
        let body = futures::stream::iter(0..num_chunks).then(|_| async {
            // Each chunk is slow, but well within the stall timeout.
            re_async::sleep(Duration::from_millis(20)).await;
            Ok(bytes::Bytes::from_static(b"chunk"))
        });
        let (tx_chunk, chunks) = mpsc::channel(MAX_PENDING_CHUNKS);
        crate::spawn(forward_body(body, stall_timeout, tx_chunk));

        let chunks: Vec<_> = futures::executor::block_on(chunks.collect());
        assert_eq!(chunks.len(), num_chunks);
        assert!(
            chunks.iter().all(Result::is_ok),
            "unexpected chunks: {chunks:?}"
        );
    }

    /// While the consumer is slow, the download waits for it, and that is not a stall.
    #[test]
    fn a_slow_consumer_is_not_a_stall() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let stall_timeout = Duration::from_millis(100);
        let num_chunks = 2 * MAX_PENDING_CHUNKS;
        let num_produced = std::sync::Arc::new(AtomicUsize::new(0));
        let body = futures::stream::repeat_with({
            let num_produced = num_produced.clone();
            move || {
                num_produced.fetch_add(1, Ordering::Relaxed);
                Ok(bytes::Bytes::from_static(b"chunk"))
            }
        })
        .take(num_chunks);
        let (tx_chunk, chunks) = mpsc::channel(MAX_PENDING_CHUNKS);
        crate::spawn(forward_body(body, stall_timeout, tx_chunk));

        // The download fills the channel, then waits with the next chunk.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while num_produced.load(Ordering::Relaxed) <= MAX_PENDING_CHUNKS {
            assert!(
                std::time::Instant::now() < deadline,
                "the download never filled the channel"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        // Keep the download waiting on the full channel for much longer than the stall timeout.
        std::thread::sleep(3 * stall_timeout);
        let chunks: Vec<_> = futures::executor::block_on(chunks.collect());
        assert_eq!(chunks.len(), num_chunks);
        assert!(
            chunks.iter().all(Result::is_ok),
            "unexpected chunks: {chunks:?}"
        );
    }

    #[tokio::test]
    async fn dropping_the_future_cancels_the_request() -> Result<(), Box<dyn std::error::Error>> {
        assert_drop_closes_connection(false).await
    }

    #[tokio::test]
    async fn dropping_the_response_cancels_the_download() -> Result<(), Box<dyn std::error::Error>>
    {
        assert_drop_closes_connection(true).await
    }

    /// Drops the request before or after a server sends its headers, then waits for EOF.
    async fn assert_drop_closes_connection(
        drop_after_head: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use futures::FutureExt as _;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        re_async::timeout(Duration::from_secs(10), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let url = format!("http://{}/", listener.local_addr()?);
            let mut request = Box::pin(fetch_streaming(crate::client::loopback_client()?.get(url)));
            assert!(request.as_mut().now_or_never().is_none());

            let mut reader = crate::test_server::accept_request(&listener).await?;

            if drop_after_head {
                // The head promises more of the body than the server sends.
                reader
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n1")
                    .await?;
                drop(request.await?);
            } else {
                drop(request);
            }

            reader.read_to_end(&mut Vec::new()).await?;
            Ok(())
        })
        .await?
    }
}
