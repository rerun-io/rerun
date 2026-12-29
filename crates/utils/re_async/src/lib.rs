//! Async runtime abstractions for native and `WebAssembly` targets.

use std::fmt::Debug;
use std::time::Duration;

mod read_at;
mod ui_waker;

pub use read_at::{AsyncReadAt, span_len_usize};
pub use ui_waker::UiWaker;

/// The timeout elapsed before the future completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("deadline has elapsed")]
pub struct Elapsed;

/// Waits for a future for at most `duration`, dropping it on timeout.
///
/// A future that does not yield can run past the timeout.
/// Dropping a future does not undo external side effects.
///
/// NOTE: On Wasm, durations are clamped to the browser timer limit, like [`sleep`].
pub async fn timeout<F: Future>(duration: Duration, future: F) -> Result<F::Output, Elapsed> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        tokio::time::timeout(duration, future)
            .await
            .map_err(|_err| Elapsed)
    }
    #[cfg(target_arch = "wasm32")]
    {
        use futures::future::{Either, select};

        let future = std::pin::pin!(future);
        let timer = std::pin::pin!(sleep(duration));
        match select(future, timer).await {
            Either::Left((output, _)) => Ok(output),
            Either::Right(((), _)) => Err(Elapsed),
        }
    }
}

/// Waits for at least `duration`.
#[cfg(not(target_arch = "wasm32"))]
#[inline]
pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

/// Waits for at least `duration` using the global timer queue.
///
/// JavaScript timers use signed 32-bit millisecond delays, so longer durations are clamped.
#[cfg(target_arch = "wasm32")]
pub async fn sleep(duration: Duration) {
    let milliseconds = i32::try_from(duration.as_millis()).unwrap_or(i32::MAX);
    use wasm_bindgen::JsCast as _;

    spawn_local_with_result(async move {
        let mut callback = |resolve: js_sys::Function, _reject: js_sys::Function| {
            let global = js_sys::global();
            let timer = js_sys::Reflect::get(&global, &"setTimeout".into())
                .expect("global timer should exist");
            timer
                .unchecked_ref::<js_sys::Function>()
                .call2(&global, &resolve, &milliseconds.into())
                .expect("global timer should be created");
        };

        js_sys::Promise::new(&mut callback)
            .await
            .expect("browser timer should complete");
    })
    .await
    .expect("browser timer task should not be canceled while it is awaited");
}

/// Yields to the Tokio scheduler so other tasks can run.
#[cfg(not(target_arch = "wasm32"))]
#[inline]
pub async fn yield_now() {
    tokio::task::yield_now().await;
}

/// Yields to the browser event loop so other tasks can run.
#[cfg(target_arch = "wasm32")]
#[inline]
pub async fn yield_now() {
    use wasm_bindgen::JsCast as _;

    // Use `scheduler.yield()`, if available. More information:
    // https://developer.mozilla.org/docs/Web/API/Scheduler/yield
    let global = js_sys::global();
    if let Ok(scheduler) = js_sys::Reflect::get(&global, &"scheduler".into())
        && let Ok(yield_fn) = js_sys::Reflect::get(&scheduler, &"yield".into())
        && let Some(yield_fn) = yield_fn.dyn_ref::<js_sys::Function>()
    {
        let promise = yield_fn
            .call0(&scheduler)
            .expect("scheduler.yield should return a promise")
            .dyn_into::<js_sys::Promise>()
            .expect("scheduler.yield should return a promise");
        promise.await.expect("scheduler.yield should complete");
    } else {
        sleep(Duration::ZERO).await;
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub trait WasmNotSend: Send {}

#[cfg(target_arch = "wasm32")]
pub trait WasmNotSend {}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> WasmNotSend for T {}

#[cfg(target_arch = "wasm32")]
impl<T> WasmNotSend for T {}

#[derive(Debug, thiserror::Error)]
pub enum AsyncRuntimeError {
    /// Tokio returned an error.
    #[cfg(not(target_arch = "wasm32"))]
    #[error("Tokio error: {0}")]
    TokioError(#[from] tokio::runtime::TryCurrentError),
}

/// A handle to an async executor supplied by the application.
///
/// On native targets this wraps a Tokio runtime handle.
/// On `WebAssembly` it dispatches futures to the browser's local executor.
#[derive(Clone)]
pub struct AsyncRuntimeHandle {
    #[cfg(not(target_arch = "wasm32"))]
    tokio: tokio::runtime::Handle,
}

impl Debug for AsyncRuntimeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsyncRuntimeHandle").finish()
    }
}

impl AsyncRuntimeHandle {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_native(tokio: tokio::runtime::Handle) -> Self {
        Self { tokio }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn new_web() -> Self {
        Self {}
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn inner(&self) -> &tokio::runtime::Handle {
        &self.tokio
    }

    /// Captures the current Tokio runtime on native or the browser executor on `WebAssembly`.
    #[cfg_attr(target_arch = "wasm32", expect(clippy::unnecessary_wraps))]
    pub fn from_current_tokio_runtime_or_wasmbindgen() -> Result<Self, AsyncRuntimeError> {
        cfg_select! {
            target_arch = "wasm32" => Ok(Self::new_web()),
            _ => Ok(Self::new_native(
                tokio::runtime::Handle::try_current()?.clone(),
            )),
        }
    }

    #[cfg(target_arch = "wasm32")]
    #[expect(clippy::unused_self)]
    pub fn spawn_future<F>(&self, future: F)
    where
        F: Future<Output = ()> + WasmNotSend + 'static,
    {
        spawn_local(future);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn spawn_future<F>(&self, future: F)
    where
        F: Future<Output = ()> + WasmNotSend + 'static,
    {
        self.tokio.spawn(future);
    }
}

/// The runtime shut down before a [`spawn_blocking`] closure ran.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the runtime shut down before the blocking task ran")]
pub struct BlockingTaskCancelled;

/// Runs CPU-heavy `f` off the async workers, so it does not stall other tasks.
///
/// On native, runs `f` on tokio's blocking pool when called within a tokio runtime, and inline
/// otherwise, e.g. under `futures::executor::block_on`.
/// On the web, runs `f` inline.
/// A panic in `f` resumes in the caller.
#[cfg_attr(
    target_arch = "wasm32",
    expect(clippy::unused_async, reason = "awaits only on native")
)]
pub async fn spawn_blocking<T, F>(f: F) -> Result<T, BlockingTaskCancelled>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return Ok(f());
        };
        match handle.spawn_blocking(f).await {
            Ok(output) => Ok(output),
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_cancelled) => Err(BlockingTaskCancelled),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        Ok(f())
    }
}

/// Indicates that a browser task was canceled before producing its result.
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("browser task was canceled")]
pub struct TaskCancelled;

/// Spawns a future on the browser's local executor.
#[cfg(target_arch = "wasm32")]
#[inline]
#[expect(
    clippy::disallowed_methods,
    reason = "this is the workspace's browser executor boundary"
)]
pub fn spawn_local(future: impl Future<Output = ()> + 'static) {
    js_sys::futures::spawn_local(future);
}

/// Spawns a possibly non-`Send` browser future and returns a `Send` future for its result.
///
/// Dropping the returned future cancels the spawned future.
#[cfg(target_arch = "wasm32")]
pub fn spawn_local_with_result<F, T>(
    future: F,
) -> impl Future<Output = Result<T, TaskCancelled>> + Send + 'static
where
    F: Future<Output = T> + 'static,
    T: Send + 'static,
{
    use futures::TryFutureExt as _;
    use futures::future::{Either, select};
    use futures::pin_mut;

    let (mut sender, receiver) = futures::channel::oneshot::channel();

    spawn_local(async move {
        let cancellation = sender.cancellation();
        pin_mut!(future, cancellation);

        if let Either::Left((result, _)) = select(future, cancellation).await {
            sender.send(result).ok();
        }
    });

    receiver.map_err(|futures::channel::oneshot::Canceled| TaskCancelled)
}

#[cfg(test)]
async fn check_timeout() {
    assert_eq!(timeout(Duration::ZERO, async { 42 }).await, Ok(42));

    let dropped = std::cell::Cell::new(false);

    struct MarkDropped<'a>(&'a std::cell::Cell<bool>);

    impl Drop for MarkDropped<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let guard = MarkDropped(&dropped);
    let pending = async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    };
    assert_eq!(timeout(Duration::ZERO, pending).await, Err(Elapsed));
    assert!(dropped.get());
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod native_tests {
    #[test]
    fn timeout_completes_or_cancels() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(super::check_timeout());
    }

    #[test]
    fn spawn_blocking_runs_inline_outside_a_runtime() {
        let caller = std::thread::current().id();
        let ran_on =
            futures::executor::block_on(super::spawn_blocking(|| std::thread::current().id()));
        assert_eq!(ran_on, Ok(caller));
    }

    #[test]
    fn spawn_blocking_leaves_the_async_worker_inside_a_runtime() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let caller = std::thread::current().id();
        let ran_on = runtime
            .block_on(super::spawn_blocking(|| std::thread::current().id()))
            .unwrap();
        assert_ne!(ran_on, caller);
    }

    #[test]
    fn supplied_runtime_does_not_need_to_be_entered_when_spawning() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let handle = super::AsyncRuntimeHandle::new_native(runtime.handle().clone());
        let (sender, receiver) = tokio::sync::oneshot::channel();

        handle.spawn_future(async move {
            sender.send(42).ok();
        });

        assert_eq!(runtime.block_on(receiver), Ok(42));
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod web_tests {
    use futures::channel::oneshot;
    use wasm_bindgen_test::wasm_bindgen_test;

    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    async fn returns_result() {
        assert_eq!(super::spawn_local_with_result(async { 42 }).await, Ok(42));
    }

    #[wasm_bindgen_test]
    async fn timeout_completes_or_cancels() {
        super::check_timeout().await;
    }

    #[wasm_bindgen_test]
    async fn sleeps() {
        // The call under test: it must return.
        super::sleep(std::time::Duration::ZERO).await;
    }

    #[wasm_bindgen_test]
    async fn yield_now_allows_other_tasks_to_run() {
        let (other_task_tx, mut other_task_rx) = oneshot::channel();
        let (result_tx, result_rx) = oneshot::channel();

        // We defer this to later, so that we can first observe the second task.
        super::spawn_local(async move {
            super::yield_now().await;
            result_tx.send(other_task_rx.try_recv()).ok();
        });
        super::spawn_local(async move {
            other_task_tx.send(()).ok();
        });

        assert_eq!(result_rx.await, Ok(Ok(Some(()))));
    }

    #[wasm_bindgen_test]
    async fn dropping_result_cancels_spawned_future() {
        struct NotifyOnDrop(Option<oneshot::Sender<()>>);

        impl Drop for NotifyOnDrop {
            fn drop(&mut self) {
                self.0
                    .take()
                    .expect("drop notification should be sent once")
                    .send(())
                    .ok();
            }
        }

        let (started_tx, started_rx) = oneshot::channel();
        let (cancelled_tx, cancelled_rx) = oneshot::channel();
        let task = super::spawn_local_with_result(async move {
            let _notify_on_drop = NotifyOnDrop(Some(cancelled_tx));
            started_tx.send(()).ok();
            futures::future::pending::<()>().await;
        });

        started_rx.await.expect("spawned future should start");
        drop(task);
        cancelled_rx
            .await
            .expect("dropping the result should cancel the spawned future");
    }
}
