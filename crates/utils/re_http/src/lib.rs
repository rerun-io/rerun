//! Async HTTP client for native and `WebAssembly` targets, built on [`reqwest`].
//!
//! On native, every request runs on a dedicated Tokio runtime owned by this crate.
//! On `WebAssembly`, requests go through the browser's `fetch` API.
//!
//! ## The dedicated runtime
//!
//! Benefits:
//! * Callers need no runtime of their own, so requests work from the UI thread and plain threads.
//! * The pooled connections of [`client()`] are tasks on the runtime that opened them.
//!   With one runtime, no caller can drop a runtime that other callers' connections live on.
//! * A busy or blocked application runtime does not stall HTTP, and the reverse.
//!
//! Drawbacks:
//! * One more thread, started on the first request.
//! * Each [`fetch()`] hops between runtimes, so task-locals do not follow the request.
//!   [`fetch()`], [`fetch_streaming()`], and [`spawn()`] carry the current `tracing` span over.
//! * See [Concurrency](#concurrency) for the single worker thread.
//!
//! ## Concurrency
//!
//! This crate does not limit concurrent requests, but HTTP/2 servers do:
//! * HTTP/1.1: each concurrent request to a host gets its own connection.
//! * HTTP/2: all requests to a host share one connection.
//!   The server limits how many run at once, often to 100, and the rest wait for a free slot.
//!   See <https://github.com/seanmonstar/reqwest/issues/976>.
//!
//! On native, all requests share one worker thread, so the CPU work of concurrent requests,
//! such as TLS, does not run in parallel.
//! Browsers limit connections per host themselves.

mod client;
#[cfg(not(target_arch = "wasm32"))]
mod data;
mod error;
mod fetch;
mod response;
mod runtime;
mod streaming;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod test_server;

pub use reqwest;
pub use reqwest::{Client, IntoUrl, RequestBuilder, StatusCode, Url, header};

#[cfg(not(target_arch = "wasm32"))]
pub use self::client::test_client;
pub use self::client::{SMALL_REQUEST_TIMEOUT, STALL_TIMEOUT, build_client, client};
pub use self::error::Error;
pub use self::fetch::fetch;
pub use self::response::BufferedResponse;
pub use self::runtime::spawn;
pub use self::streaming::{StreamingResponse, fetch_streaming};
