//! A mpsc channel that applies backpressure based on byte size.

/// Same as [`BLOCKED_WARNING_THRESHOLD`] but as a raw `u64` for use in format strings.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const BLOCKED_WARNING_THRESHOLD_SECS: u64 = 5;

/// How long to wait before logging a warning that send is blocked.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const BLOCKED_WARNING_THRESHOLD: std::time::Duration =
    std::time::Duration::from_secs(BLOCKED_WARNING_THRESHOLD_SECS);

mod try_send_error;

pub mod sync;

/// Async (tokio-based) broadcast channel with byte-based backpressure.
///
/// Only available on native platforms with the `tokio` feature enabled.
#[cfg(all(not(target_arch = "wasm32"), feature = "tokio"))]
pub mod async_broadcast_channel;

/// Thin wrapper around [`tokio::sync::mpsc`] that logs a warning if send blocks too long.
///
/// Only available on native platforms with the `tokio` feature enabled.
#[cfg(all(not(target_arch = "wasm32"), feature = "tokio"))]
#[deprecated = "Use `async_quota_mpsc`, which bounds the channel by bytes instead of messages"]
pub mod async_mpsc_channel_old;

/// Async mpsc channel with byte-based backpressure.
///
/// Only available on native platforms with the `tokio` feature enabled.
#[cfg(all(not(target_arch = "wasm32"), feature = "tokio"))]
pub mod async_quota_mpsc;

pub use sync::{
    Receiver, RecvError, RecvTimeoutError, Select, SelectTimeoutError, SelectedOperation,
    SendError, Sender, TryRecvError, TrySelectError, channel,
};

/// A message together with its size in bytes.
pub struct SizedMessage<T> {
    pub msg: T,
    pub size_bytes: u64,
}

/// Create a blocking crossbeam channel on native, and an unbounded one on web.
pub fn create_crossbeam_channel<T>(
    num_items: usize,
) -> (
    crossbeam::channel::Sender<T>,
    crossbeam::channel::Receiver<T>,
) {
    cfg_select! {
        target_arch = "wasm32" => {
            _ = num_items;
            crossbeam::channel::unbounded() // we're not allowed to block on web
        }
        _ => crossbeam::channel::bounded(num_items),
    }
}

/// Send a message on a crossbeam channel, and warn if it is taking too long.
#[track_caller]
pub fn send_crossbeam<T: std::fmt::Debug>(
    sender: &crossbeam::channel::Sender<T>,
    msg: T,
) -> Result<(), crossbeam::channel::SendError<T>> {
    cfg_select! {
        target_arch = "wasm32" => {
            // On web we cannot block, so we just do a normal send.
            sender.send(msg)
        }
        _ => {
            use crossbeam::channel::SendTimeoutError;

            match sender.send_timeout(msg, BLOCKED_WARNING_THRESHOLD) {
                Ok(()) => Ok(()),
                Err(SendTimeoutError::Disconnected(msg)) => Err(crossbeam::channel::SendError(msg)),
                Err(SendTimeoutError::Timeout(msg)) => {
                    let caller = std::panic::Location::caller();
                    re_log::debug_once!(
                        "{}:{}: failed to send message within {BLOCKED_WARNING_THRESHOLD_SECS}s. Message: {msg:?}. Will keep blocking…",
                        caller.file(),
                        caller.line(),
                    );

                    #[expect(clippy::disallowed_methods)]
                    // This is the one place we're allowed to call `Sender::send`.
                    sender.send(msg)
                }
            }
        }
    }
}
