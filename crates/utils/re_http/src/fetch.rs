use crate::{BufferedResponse, Client, Error, RequestBuilder};

/// Sends the request and downloads the whole response body.
///
/// Any HTTP status, including 4xx and 5xx, gives `Ok`; see [`Error`].
/// Native clients decode `data:` URLs on a blocking worker. Browsers use the Fetch API.
/// A request to a `data:` URL is always a plain `GET`: `reqwest` keeps nothing but its URL.
/// On the web, the same goes for a `blob:` URL that is not of an HTTP origin.
/// The returned future is `Send` on all targets.
/// Dropping it cancels network I/O. A native `data:` URL decode already in progress finishes.
pub async fn fetch(request: RequestBuilder) -> Result<BufferedResponse, Error> {
    let (client, request) = request.build_split();
    cfg_select! {
        target_arch = "wasm32" => {
            re_async::spawn_local_with_result(async move {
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
                download(client, request).await
            })
            .await
            .unwrap_or(Err(Error::Canceled))
        }
        _ => {
            use crate::runtime::RUNTIME;

            let task = match request {
                Ok(request) => RUNTIME.spawn(download(client, request)),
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

async fn download(client: Client, request: reqwest::Request) -> Result<BufferedResponse, Error> {
    #[expect(clippy::disallowed_methods)] // This is how `re_http` sends.
    let response = client.execute(request).await?;
    Ok(BufferedResponse {
        url: response.url().clone(),
        status: response.status(),
        headers: response.headers().clone(),
        bytes: response.bytes().await?,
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
