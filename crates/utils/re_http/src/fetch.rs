use std::time::Duration;

use futures::{Stream, StreamExt as _, TryStreamExt as _};
use tracing::Instrument as _;

use crate::STALL_TIMEOUT;
use crate::streaming::fail_on_stall;
use crate::{BufferedResponse, Client, Error, RequestBuilder};

/// Sends the request and downloads the whole response body.
///
/// Any HTTP status, including 4xx and 5xx, gives `Ok`; see [`Error`].
/// If no body data arrives for [`crate::STALL_TIMEOUT`], this fails with [`Error::Stalled`].
/// Native clients decode `data:` URLs on a blocking worker. Browsers use the Fetch API.
/// A request to a `data:` URL is always a plain `GET`: `reqwest` keeps nothing but its URL.
/// On the web, the same goes for a `blob:` URL that is not of an HTTP origin.
/// The returned future is `Send` on all targets.
/// Dropping it cancels network I/O. A native `data:` URL decode already in progress finishes.
// No fields: request URLs can carry credentials, such as presigned query parameters.
#[tracing::instrument(level = "info", skip_all)]
pub async fn fetch(request: RequestBuilder) -> Result<BufferedResponse, Error> {
    let (client, request) = request.build_split();
    cfg_select! {
        target_arch = "wasm32" => {
            let future = async move {
                let request = match request {
                    Ok(request) => request,
                    Err(err) => match err.url() {
                        // The browser can fetch these even when reqwest rejects a hostless URL.
                        Some(url) if matches!(url.scheme(), "data" | "blob") => {
                            reqwest::Request::new(reqwest::Method::GET, url.clone())
                        }
                        _ => return Err(err.into()),
                    },
                };
                download(client, request, STALL_TIMEOUT).await
            };
            re_async::spawn_local_with_result(future.in_current_span())
                .await
                .unwrap_or(Err(Error::Canceled))
        }
        _ => {
            use crate::runtime::RUNTIME;

            let task = match request {
                Ok(request) => {
                    RUNTIME.spawn(download(client, request, STALL_TIMEOUT).in_current_span())
                }
                // reqwest returns a hostless URL in the builder error.
                Err(err) => RUNTIME.spawn_blocking(move || match err.url() {
                    Some(url) if url.scheme() == "data" => crate::data::decode_data_url(url),
                    _ => Err(err.into()),
                }),
            };
            match tokio_util::task::AbortOnDropHandle::new(task).await {
                Ok(result) => result,
                Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
                Err(_) => Err(Error::Canceled),
            }
        }
    }
}

async fn download(
    client: Client,
    request: reqwest::Request,
    stall_timeout: Duration,
) -> Result<BufferedResponse, Error> {
    #[expect(clippy::disallowed_methods)] // This is how `re_http` sends.
    let response = client.execute(request).await?;
    let url = response.url().clone();
    let status = response.status();
    let headers = response.headers().clone();

    let size_hint = response.content_length();
    let body = fail_on_stall(response.bytes_stream().err_into(), stall_timeout);
    let bytes = collect_body(body, size_hint).await?;

    Ok(BufferedResponse {
        url,
        status,
        headers,
        bytes,
    })
}

/// Joins a body into one buffer, with no spare capacity.
///
/// With the size known up front, the buffer is allocated once,
/// so a large body needs little more memory than itself.
/// Otherwise the chunks are kept until the end, and copied once.
/// Nothing is allocated before the first chunk arrives: on the web, `size_hint` is the
/// `Content-Length` header even for a HEAD request, and Wasm memory never shrinks.
async fn collect_body(
    body: impl Stream<Item = Result<bytes::Bytes, Error>>,
    size_hint: Option<u64>,
) -> Result<bytes::Bytes, Error> {
    let mut body = std::pin::pin!(body);

    let Some(first_chunk) = body.next().await else {
        return Ok(bytes::Bytes::new());
    };
    let first_chunk = first_chunk?;

    let mut buffer = Vec::new();
    // The server picks the size, so a size that does not fit in memory must not abort.
    // Such a body is collected like one of unknown size.
    let is_reserved = size_hint
        .and_then(|size| usize::try_from(size).ok())
        .is_some_and(|size| buffer.try_reserve_exact(size).is_ok());
    if is_reserved {
        buffer.extend_from_slice(&first_chunk);
        while let Some(chunk) = body.next().await {
            buffer.extend_from_slice(&chunk?);
        }
        // A body that the browser decompressed is larger than its `Content-Length`.
        buffer.shrink_to_fit();
        return Ok(buffer.into());
    }

    let mut chunks = vec![first_chunk];
    while let Some(chunk) = body.next().await {
        chunks.push(chunk?);
    }
    Ok(match <[bytes::Bytes; 1]>::try_from(chunks) {
        Ok([chunk]) => chunk,
        Err(chunks) => chunks.concat().into(),
    })
}

#[cfg(all(test, target_arch = "wasm32"))]
mod web_tests {
    use super::*;

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn fetches_data_urls() -> Result<(), Error> {
        let response = fetch(crate::client().get("data:text/plain;base64,aGk=")).await?;
        assert_eq!(response.content_type(), Some("text/plain"));
        assert_eq!(response.text(), Some("hi"));
        assert!(
            fetch(crate::client().get("data:;base64,not*base64"))
                .await
                .is_err()
        );
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// `reqwest` rejects a `data:` URL when the request is built, before `fetch` sees a request.
    #[test]
    fn decodes_data_urls() {
        let request = crate::client().get("data:text/plain;base64,aGk=");
        let response = futures::executor::block_on(fetch(request)).unwrap();
        assert_eq!(response.text(), Some("hi"));
    }

    /// Some servers send gzip without being asked, e.g. for a file that was uploaded compressed.
    #[test]
    fn decodes_gzip_bodies() -> Result<(), Error> {
        // `gzip.compress(b"hello", mtime=0)` in Python.
        const GZIPPED_HELLO: [u8; 25] = [
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x13, 0xcb, 0x48, 0xcd, 0xc9,
            0xc9, 0x07, 0x00, 0x86, 0xa6, 0x10, 0x36, 0x05, 0x00, 0x00, 0x00,
        ];
        let response = tiny_http::Response::from_data(GZIPPED_HELLO).with_header(
            "Content-Encoding: gzip"
                .parse::<tiny_http::Header>()
                .unwrap(),
        );
        let url = crate::test_server::serve_once(response);

        let response =
            futures::executor::block_on(fetch(crate::client::loopback_client()?.get(url)))?;
        assert_eq!(response.text(), Some("hello"));
        Ok(())
    }

    /// A server that sends the head, but none of the body, must not hang the download.
    #[tokio::test]
    async fn a_stalled_body_is_an_error() -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::AsyncWriteExt as _;

        re_async::timeout(Duration::from_secs(10), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let client = crate::client::loopback_client()?;
            let request = client
                .get(format!("http://{}/", listener.local_addr()?))
                .build()?;
            let download = tokio::spawn(download(client, request, Duration::from_millis(100)));

            let mut reader = crate::test_server::accept_request(&listener).await?;
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 1\r\n\r\n")
                .await?;

            let result = download.await?;
            assert!(
                matches!(result, Err(Error::Stalled { .. })),
                "unexpected result: {result:?}"
            );
            Ok(())
        })
        .await?
    }

    /// Only the body can stall: a server may take its time before it answers.
    #[tokio::test]
    async fn a_slow_head_is_not_a_stall() -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::AsyncWriteExt as _;

        let stall_timeout = Duration::from_millis(100);
        re_async::timeout(Duration::from_secs(10), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let client = crate::client::loopback_client()?;
            let request = client
                .get(format!("http://{}/", listener.local_addr()?))
                .build()?;
            let download = tokio::spawn(download(client, request, stall_timeout));

            let mut reader = crate::test_server::accept_request(&listener).await?;
            // Take much longer than the stall timeout to send the head.
            tokio::time::sleep(3 * stall_timeout).await;
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi")
                .await?;

            assert_eq!(download.await??.text(), Some("hi"));
            Ok(())
        })
        .await?
    }

    /// A wrong size hint, including one too large to allocate, must not change the body.
    #[test]
    fn collects_a_body_with_any_size_hint() -> Result<(), Error> {
        for size_hint in [None, Some(0), Some(3), Some(5), Some(u64::MAX)] {
            let chunks = ["he", "ll", "o"].map(|chunk| Ok(bytes::Bytes::from(chunk)));
            let body = futures::executor::block_on(collect_body(
                futures::stream::iter(chunks),
                size_hint,
            ))?;
            assert_eq!(body, "hello", "size hint: {size_hint:?}");
        }
        Ok(())
    }

    /// A presigned URL carries a secret in its query, so no error may repeat the URL.
    #[test]
    fn errors_omit_the_url() {
        // `reqwest` attaches the URL to the error for a scheme that it cannot fetch.
        let request = crate::client().get("ftp://host/file?signature=SECRET");
        let err = futures::executor::block_on(fetch(request)).unwrap_err();
        let message = format!("{err} {err:?}");
        assert!(!message.contains("SECRET"), "the URL leaked: {message}");
    }
}
