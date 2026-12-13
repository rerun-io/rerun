/// The runtime that runs every native request.
#[cfg(not(target_arch = "wasm32"))]
pub static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> = std::sync::LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread() // relint: allow(tokio_runtime): re_http owns this process-wide runtime, so the pool of `CLIENT` never outlives its runtime
        .worker_threads(1)
        .thread_name("re_http")
        .enable_all()
        .build()
        .unwrap_or_else(|err| panic!("Failed to start the HTTP runtime: {err}"))
});

/// Runs `future` in the background, so code that is not async can send requests.
///
/// Unlike [`re_async::AsyncRuntimeHandle`], this needs no runtime from the caller.
/// `future` runs in the `tracing` span that is current when this is called,
/// and keeps that span open until it finishes.
/// On native, `future` runs on the Tokio runtime owned by `re_http`, next to the
/// connection pool of [`crate::client()`].
/// It shares the single worker thread of that runtime with every request, so it must not block.
/// On `WebAssembly`, this is `re_async::spawn_local`.
pub fn spawn(future: impl Future<Output = ()> + re_async::WasmNotSend + 'static) {
    let future = tracing::Instrument::in_current_span(future);
    cfg_select! {
        target_arch = "wasm32" => {
            re_async::spawn_local(future);
        }
        _ => {
            RUNTIME.spawn(future);
        }
    }
}
