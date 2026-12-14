//! Async mpsc channel with byte-based backpressure.
//!
//! The receiver is async.
//! Senders can either `.await` or block the current thread, and are served in FIFO order.

use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Instant;

use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore, TryAcquireError, mpsc};

pub use tokio::sync::mpsc::error::SendError;

pub use crate::try_send_error::TrySendError;

use crate::{BLOCKED_WARNING_THRESHOLD, BLOCKED_WARNING_THRESHOLD_SECS};

/// A message together with the part of the byte budget it holds until received.
type Permitted<T> = (T, OwnedSemaphorePermit);

/// The sending end of a byte-bounded async channel.
pub struct Sender<T> {
    tx: mpsc::UnboundedSender<Permitted<T>>,

    /// One permit per byte that can be queued.
    budget: Arc<Semaphore>,

    /// Number of permits in [`Self::budget`] when the channel is empty.
    capacity_bytes: u64,

    debug_name: Arc<str>,
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            budget: Arc::clone(&self.budget),
            capacity_bytes: self.capacity_bytes,
            debug_name: Arc::clone(&self.debug_name),
        }
    }
}

impl<T: re_byte_size::SizeBytes> Sender<T> {
    /// Send a message, waiting until there is room for it in the channel.
    ///
    /// A message larger than the channel capacity waits until the channel is empty.
    /// Logs a message, once per channel, if this waits for over 5 seconds.
    ///
    /// Returns `Err` if the receiver has been dropped.
    ///
    /// # Panics
    ///
    /// Panics if polled outside of a tokio runtime with the time driver enabled.
    /// Use [`Self::blocking_send`] if there is no such runtime.
    pub async fn send(&self, msg: T) -> Result<(), SendError<T>> {
        let size_bytes = msg.total_size_bytes();
        self.send_with_size(msg, size_bytes).await
    }

    /// Like [`Self::send`], but blocks the current thread instead.
    ///
    /// This works outside of any async runtime.
    /// Inside a multi-threaded tokio runtime, wrap the call in [`tokio::task::block_in_place`].
    ///
    /// Never call this on the thread that drives the [`Receiver`]: it would wait for itself.
    pub fn blocking_send(&self, msg: T) -> Result<(), SendError<T>> {
        let acquire = self.acquire(msg.total_size_bytes());
        let acquired = block_on(acquire, || self.log_blocked());
        self.enqueue(msg, acquired)
    }

    /// Send a message only if there is room for it in the channel right now.
    ///
    /// Returns [`TrySendError::Full`] if there isn't room, or if another sender is waiting.
    /// A message larger than the capacity needs an empty channel.
    ///
    /// Returns [`TrySendError::Disconnected`] if the [`Receiver`] was dropped.
    pub fn try_send(&self, msg: T) -> Result<(), TrySendError<T>> {
        let num_permits = self.num_permits(msg.total_size_bytes());
        match Arc::clone(&self.budget).try_acquire_many_owned(num_permits) {
            Ok(permit) => self
                .enqueue(msg, Ok(permit))
                .map_err(|SendError(msg)| TrySendError::Disconnected(msg)),
            Err(TryAcquireError::NoPermits) => Err(TrySendError::Full(msg)),
            Err(TryAcquireError::Closed) => Err(TrySendError::Disconnected(msg)),
        }
    }
}

impl<T> Sender<T> {
    /// Like [`Self::send`], but with an explicit size in bytes.
    ///
    /// # Panics
    ///
    /// Panics if polled outside of a tokio runtime with the time driver enabled.
    pub async fn send_with_size(&self, msg: T, size_bytes: u64) -> Result<(), SendError<T>> {
        let mut acquire = std::pin::pin!(self.acquire(size_bytes));
        let acquired = match tokio::time::timeout(BLOCKED_WARNING_THRESHOLD, &mut acquire).await {
            Ok(acquired) => acquired,
            Err(_elapsed) => {
                self.log_blocked();
                acquire.await
            }
        };
        self.enqueue(msg, acquired)
    }

    /// Wait for enough of the byte budget to send a message of the given size.
    ///
    /// A message larger than the capacity takes the whole budget, i.e. waits for an empty channel.
    fn acquire(
        &self,
        size_bytes: u64,
    ) -> impl Future<Output = Result<OwnedSemaphorePermit, AcquireError>> {
        Arc::clone(&self.budget).acquire_many_owned(self.num_permits(size_bytes))
    }

    fn num_permits(&self, size_bytes: u64) -> u32 {
        // `channel` keeps the capacity within `u32`, so this never saturates.
        u32::try_from(size_bytes.min(self.capacity_bytes)).unwrap_or(u32::MAX)
    }

    fn enqueue(
        &self,
        msg: T,
        acquired: Result<OwnedSemaphorePermit, AcquireError>,
    ) -> Result<(), SendError<T>> {
        let Ok(permit) = acquired else {
            return Err(SendError(msg)); // The receiver closed the budget when it was dropped
        };
        self.tx
            .send((msg, permit))
            .map_err(|SendError((msg, _permit))| SendError(msg))
    }

    fn log_blocked(&self) {
        re_log::info_once!(
            "{}: Sender has been blocked for over {BLOCKED_WARNING_THRESHOLD_SECS} seconds waiting for space in channel",
            self.debug_name,
        );
    }
}

/// Block the current thread on a future, calling `on_slow` once if that takes long.
///
/// This does not need an async runtime.
fn block_on<F: Future>(future: F, on_slow: impl FnOnce()) -> F::Output {
    struct UnparkThread(std::thread::Thread);

    impl Wake for UnparkThread {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    // Without `unconstrained`, a task on a current-thread runtime runs out of tokio's
    // cooperative budget and then waits for a scheduler that this blocked thread should run.
    let mut future = std::pin::pin!(tokio::task::unconstrained(future));
    let waker = Waker::from(Arc::new(UnparkThread(std::thread::current())));
    let mut cx = Context::from_waker(&waker);

    let start = Instant::now();
    let mut on_slow = Some(on_slow);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }

        if on_slow.is_none() {
            std::thread::park();
        } else if let Some(remaining) = BLOCKED_WARNING_THRESHOLD.checked_sub(start.elapsed()) {
            std::thread::park_timeout(remaining);
        } else if let Some(on_slow) = on_slow.take() {
            on_slow();
        }
    }
}

/// The receiving end of a byte-bounded async channel.
pub struct Receiver<T> {
    rx: mpsc::UnboundedReceiver<Permitted<T>>,
    budget: Arc<Semaphore>,
}

impl<T> Receiver<T> {
    /// Receive the next message, freeing up its bytes in the channel.
    ///
    /// Returns `None` once all senders are dropped and the channel is empty.
    pub async fn recv(&mut self) -> Option<T> {
        let (msg, _permit) = self.rx.recv().await?;
        Some(msg)
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        // Make waiting senders fail right away, instead of when the dropped queue frees up space.
        self.budget.close();
    }
}

/// Create a new async byte-bounded mpsc channel.
///
/// # Arguments
///
/// * `debug_name` - A name used for logging messages about this channel.
/// * `capacity_bytes` - The maximum number of bytes allowed in the channel before senders wait.
///   Clamped to at least 1 byte, and at most 4 GiB ([`Semaphore::MAX_PERMITS`] on 32-bit targets).
pub fn channel<T>(debug_name: impl Into<String>, capacity_bytes: u64) -> (Sender<T>, Receiver<T>) {
    // An oversized message acquires the whole capacity, and tokio acquires at most `u32::MAX` permits at once.
    let max_capacity_bytes = u64::from(u32::MAX).min(Semaphore::MAX_PERMITS as u64);
    let capacity_bytes = capacity_bytes.clamp(1, max_capacity_bytes);
    let num_permits = usize::try_from(capacity_bytes).unwrap_or(Semaphore::MAX_PERMITS);
    let budget = Arc::new(Semaphore::new(num_permits));
    #[expect(clippy::disallowed_methods)] // `budget` applies the backpressure.
    let (tx, rx) = mpsc::unbounded_channel();
    (
        Sender {
            tx,
            budget: Arc::clone(&budget),
            capacity_bytes,
            debug_name: debug_name.into().into(),
        },
        Receiver { rx, budget },
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Use with `start_paused = true`, so that the timeout elapses as soon as all tasks are idle.
    async fn is_blocked(future: impl Future) -> bool {
        tokio::time::timeout(Duration::from_secs(1), future)
            .await
            .is_err()
    }

    #[tokio::test(start_paused = true)]
    async fn test_send_waits_for_space() {
        let (tx, mut rx) = channel::<u32>("test", 10);

        tx.send_with_size(1, 6).await.unwrap();
        assert!(is_blocked(tx.send_with_size(2, 6)).await);

        assert_eq!(rx.recv().await, Some(1));
        tx.send_with_size(2, 6).await.unwrap();
        assert_eq!(rx.recv().await, Some(2));
    }

    #[test]
    fn test_try_send() {
        let (tx, rx) = channel::<u32>("test", size_of::<u32>() as u64);

        tx.try_send(1).unwrap();
        assert!(matches!(tx.try_send(2), Err(TrySendError::Full(2))));

        drop(rx);
        assert!(matches!(tx.try_send(3), Err(TrySendError::Disconnected(3))));
    }

    #[tokio::test(start_paused = true)]
    async fn test_oversized_message_waits_for_empty_channel() {
        let (tx, mut rx) = channel::<u32>("test", 10);

        tx.send_with_size(1, 1).await.unwrap();
        assert!(is_blocked(tx.send_with_size(2, 100)).await);

        assert_eq!(rx.recv().await, Some(1));
        tx.send_with_size(2, 100).await.unwrap();
        assert!(is_blocked(tx.send_with_size(3, 1)).await);
    }

    #[tokio::test(start_paused = true)]
    async fn test_senders_are_served_in_order() {
        let (tx, mut rx) = channel::<u32>("test", 10);
        tx.send_with_size(1, 6).await.unwrap();

        let first_in_line = tokio::spawn({
            let tx = tx.clone();
            async move { tx.send_with_size(2, 10).await }
        });
        tokio::task::yield_now().await;

        // There is room for this one, but it must not overtake the waiting sender:
        assert!(is_blocked(tx.send_with_size(3, 1)).await);

        assert_eq!(rx.recv().await, Some(1));
        first_in_line.await.unwrap().unwrap();
        assert_eq!(rx.recv().await, Some(2));
    }

    #[tokio::test(start_paused = true)]
    async fn test_zero_capacity_holds_one_message() {
        let (tx, _rx) = channel::<u32>("test", 0);

        tx.send_with_size(1, 1).await.unwrap();
        assert!(is_blocked(tx.send_with_size(2, 1)).await);
    }

    #[tokio::test]
    async fn test_dropping_receiver_wakes_waiting_sender() {
        let (tx, rx) = channel::<u32>("test", 10);
        tx.send_with_size(1, 10).await.unwrap();

        let waiting = tokio::spawn(async move { tx.send_with_size(2, 10).await });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        drop(rx);

        assert_eq!(waiting.await.unwrap(), Err(SendError(2)));
    }

    #[tokio::test]
    async fn test_blocking_send_on_current_thread_runtime() {
        let (tx, mut rx) = channel::<u32>("test", size_of::<u32>() as u64);
        let receiver = std::thread::Builder::new()
            .name("receiver".to_owned())
            .spawn(move || pollster::block_on(async { while rx.recv().await.is_some() {} }))
            .unwrap();

        // Many more blocking waits than tokio's cooperative budget of 128:
        for i in 0..1000 {
            tx.blocking_send(i).unwrap();
        }

        drop(tx);
        receiver.join().unwrap();
    }

    #[test]
    fn test_blocking_send_without_runtime() {
        let (tx, mut rx) = channel::<u32>("test", 10);
        tx.blocking_send(1).unwrap();
        assert_eq!(pollster::block_on(rx.recv()), Some(1));
        drop(rx);
        assert_eq!(tx.blocking_send(2), Err(SendError(2)));
    }
}
