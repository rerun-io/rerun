use std::ops::ControlFlow;
use std::sync::Arc;

use re_log_msg::LogMsg;

/// An intermediate message when decoding an rrd file fetched over HTTP.
#[derive(Debug)]
pub enum HttpMessage {
    /// The next [`LogMsg`] in the decoding stream.
    LogMsg(LogMsg),

    /// Everything has been successfully decoded. End of stream.
    Success,

    /// Something went wrong. End of stream.
    Failure(Error),
}

/// Error type for HTTP streaming failures.
#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("Failed to fetch .rrd file: HTTP {status}, url: {url}")]
    HttpStatus {
        status: re_http::StatusCode,
        url: String,
    },

    #[error("Failed to fetch .rrd file: {source}, url: {url}")]
    Fetch {
        #[source]
        source: re_http::Error,
        url: String,
    },

    #[error("Failed to decode .rrd file: {source}, url: {url}")]
    Decode {
        #[source]
        source: crate::DecodeError,
        url: String,
    },

    #[error("Failed to decode .rrd: {0}")]
    DecodeEager(#[source] crate::DecodeError),
}

pub type HttpMessageCallback = dyn Fn(HttpMessage) -> ControlFlow<()> + Send + Sync;

pub fn stream_from_http(url: String, on_msg: Arc<HttpMessageCallback>) {
    stream_from_http_with(re_http::client().clone(), url, on_msg);
}

/// Like [`stream_from_http`], but sends with `client`.
fn stream_from_http_with(client: re_http::Client, url: String, on_msg: Arc<HttpMessageCallback>) {
    re_log::debug!("Downloading .rrd file from {url:?}…");

    let task = async move {
        let last_message = match download_and_decode(&client, &url, &*on_msg).await {
            Ok(ControlFlow::Continue(())) => HttpMessage::Success,
            Ok(ControlFlow::Break(())) => return,
            Err(err) => HttpMessage::Failure(err),
        };
        let _ignored_control_flow = on_msg(last_message);
    };

    cfg_select! {
        target_arch = "wasm32" => {
            re_async::spawn_local(task);
        }
        _ => {
            // `on_msg` may block, so it gets its own thread.
            if let Err(err) = std::thread::Builder::new()
                .name("stream_from_http".to_owned())
                .spawn(move || futures::executor::block_on(task))
            {
                re_log::error!("Failed to spawn a thread for decoding the .rrd stream: {err}");
            }
        }
    }
}

/// Passes each decoded message to `on_msg`.
///
/// Returns [`ControlFlow::Break`] if `on_msg` asked to stop before the end of the file.
async fn download_and_decode(
    client: &re_http::Client,
    url: &str,
    on_msg: &HttpMessageCallback,
) -> Result<ControlFlow<()>, Error> {
    let fetch_error = |source| Error::Fetch {
        source,
        url: url.to_owned(),
    };

    let mut response = re_http::fetch_streaming(client.get(url))
        .await
        .map_err(fetch_error)?;

    let status = response.status;
    re_log::trace!("{url} status: {status}");
    re_log::trace!("{url} headers: {:#?}", response.headers);
    if !status.is_success() {
        return Err(Error::HttpStatus {
            status,
            url: url.to_owned(),
        });
    }

    let mut decoder = crate::Decoder::new();
    while let Some(chunk) = response.next_chunk().await.map_err(fetch_error)? {
        re_tracing::profile_scope!("decoding_rrd_stream");
        decoder.push_byte_chunk(chunk);
        while let Some(message) = decoder.try_read().map_err(|source| Error::Decode {
            source,
            url: url.to_owned(),
        })? {
            if on_msg(HttpMessage::LogMsg(message)).is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
    }

    re_log::debug!("Finished decoding .rrd file from {url:?}…");
    Ok(ControlFlow::Continue(()))
}

#[cfg(target_arch = "wasm32")]
// TODO(#3408): remove unwrap()
#[expect(clippy::unwrap_used)]
mod web_event_listener {
    use std::sync::Arc;

    use js_sys::Uint8Array;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast as _, JsValue};
    use web_sys::MessageEvent;

    use super::HttpMessageCallback;

    /// Install an event-listener on `window` which will decode the incoming event as an rrd
    ///
    /// From javascript you can send an rrd using:
    /// ``` ignore
    /// var rrd = new Uint8Array(…); // Get an RRD from somewhere
    /// window.postMessage(rrd, "*")
    /// ```
    pub fn stream_rrd_from_event_listener(on_msg: Arc<HttpMessageCallback>) {
        let window = web_sys::window().expect("no global `window` exists");
        let closure = Closure::wrap(Box::new({
            move |event: JsValue| match event.dyn_into::<MessageEvent>() {
                Ok(message_event) => {
                    let uint8_array = Uint8Array::new(&message_event.data());
                    let result: Vec<u8> = uint8_array.to_vec();
                    crate::rrd::stream_from_http::decode_rrd(result, Arc::clone(&on_msg));
                }
                Err(js_val) => {
                    re_log::error!("Incoming event was not a MessageEvent. {:?}", js_val);
                }
            }
        }) as Box<dyn FnMut(_)>);
        window
            .add_event_listener_with_callback("message", closure.as_ref().unchecked_ref())
            .unwrap();
        closure.forget();
    }
}

#[cfg(target_arch = "wasm32")]
pub use web_event_listener::stream_rrd_from_event_listener;

#[cfg(target_arch = "wasm32")]
pub mod web_decode {
    use std::sync::Arc;

    use super::{Error, HttpMessage, HttpMessageCallback};

    pub fn decode_rrd(rrd_bytes: Vec<u8>, on_msg: Arc<HttpMessageCallback>) {
        re_async::spawn_local(decode_rrd_async(rrd_bytes, on_msg));
    }

    /// Decodes the file in chunks, with a yield between each chunk.
    ///
    /// This is cooperative multi-tasking.
    async fn decode_rrd_async(rrd_bytes: Vec<u8>, on_msg: Arc<HttpMessageCallback>) {
        let mut last_yield = web_time::Instant::now();

        match crate::Decoder::decode_eager(rrd_bytes.as_slice()) {
            Ok(decoder) => {
                for msg in decoder {
                    match msg {
                        Ok(msg) => {
                            if on_msg(HttpMessage::LogMsg(msg)).is_break() {
                                return;
                            }
                        }
                        Err(err) => {
                            re_log::warn_once!("Failed to decode message: {err}");
                        }
                    }

                    if on_msg(HttpMessage::Success).is_break() {
                        return;
                    }

                    if last_yield.elapsed() > web_time::Duration::from_millis(10) {
                        re_async::yield_now().await;
                        last_yield = web_time::Instant::now();
                    }
                }
            }
            Err(err) => {
                // Regardless of what the message handler returns, we are done here.
                let _ignored_control_flow = on_msg(HttpMessage::Failure(Error::DecodeEager(err)));
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
use web_decode::decode_rrd;

#[cfg(all(test, feature = "encoder", not(target_arch = "wasm32")))]
mod tests {
    #![expect(clippy::unwrap_used)] // tests

    use super::*;

    /// Serves `body` with `status` once, and streams it through [`stream_from_http`].
    fn stream_once(status: u16, body: Vec<u8>) -> Vec<HttpMessage> {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/test.rrd", server.server_addr().to_ip().unwrap());
        std::thread::Builder::new()
            .name("test_rrd_server".to_owned())
            .spawn(move || {
                let request = server.recv().unwrap();
                let response = tiny_http::Response::from_data(body).with_status_code(status);
                request.respond(response).unwrap();
            })
            .unwrap();

        // The request to the local server must not go through a proxy from the environment.
        re_tls::install_default_crypto_provider();
        let client = re_http::Client::builder().no_proxy().build().unwrap();

        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        stream_from_http_with(
            client,
            url,
            Arc::new(move |msg| {
                let is_last = !matches!(msg, HttpMessage::LogMsg(_));
                tx.send(msg).unwrap();
                if is_last {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            }),
        );

        // A stalled download fails the test, instead of hanging it.
        let mut messages = Vec::new();
        while let Ok(msg) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
            messages.push(msg);
        }
        messages
    }

    #[test]
    fn decodes_a_served_rrd() {
        let store_id =
            re_log_types::StoreId::random(re_log_types::StoreKind::Recording, "test_app");
        let msg = LogMsg::SetStoreInfo(re_log_msg::SetStoreInfo {
            row_id: *re_chunk::RowId::new(),
            info: re_log_msg::StoreInfo::new(store_id, re_log_msg::StoreSource::RustSdk),
        });
        let rrd = crate::Encoder::encode(std::iter::once(Ok(&msg))).unwrap();

        let messages = stream_once(200, rrd);
        assert!(
            matches!(
                messages.as_slice(),
                [
                    HttpMessage::LogMsg(LogMsg::SetStoreInfo(_)),
                    HttpMessage::Success
                ]
            ),
            "unexpected messages: {messages:?}"
        );
    }

    #[test]
    fn reports_http_errors() {
        let messages = stream_once(404, Vec::new());
        assert!(
            matches!(
                messages.as_slice(),
                [HttpMessage::Failure(Error::HttpStatus {
                    status: re_http::StatusCode::NOT_FOUND,
                    ..
                })]
            ),
            "unexpected messages: {messages:?}"
        );
    }
}
