//! The viewer-control command that crosses into the viewer's UI thread.
//!
//! This is the transport-neutral half of the `ViewerControlService` API, defined by
//! `viewer_control.proto`. A gRPC server, or anything else that can reach this channel, turns a
//! request into a [`ViewerControlCommand`] and waits for the reply. Nothing here knows what an
//! operation does; that lives in the viewer.

use std::sync::Arc;

use re_log_types::StoreId;
use re_protos::viewer_control::v1alpha1::{ViewerControlRequest, ViewerControlResponse};

/// How long a transport waits for the viewer to answer a [`ViewerControlCommand`] before giving up.
///
/// Covers handing the command over as well as waiting for the reply. The channel blocks its
/// sender under backpressure, so a viewer that has stopped draining it would otherwise hang the
/// caller before the clock even started.
///
/// The viewer answers every operation within a few frames. Slow work, like `open` waiting
/// on a slow server, has a shorter time limit of its own, after which the viewer answers that
/// the work is still in progress. So if this limit is hit, the viewer has stopped responding.
/// Keep it in step with `re_rerun_mcp`'s own deadlines: whichever of the two is shorter is the
/// one that fires.
pub const VIEWER_CONTROL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Calls back on the UI thread once a command completes.
type UiCallbackFn<T> = Box<dyn FnOnce(T) + Send>;

pub struct UiCallback<T>(Arc<parking_lot::Mutex<Option<UiCallbackFn<T>>>>);

impl<T> Clone for UiCallback<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> UiCallback<T> {
    /// Creates a callback.
    pub fn new(callback: impl FnOnce(T) + Send + 'static) -> Self {
        Self(Arc::new(parking_lot::Mutex::new(Some(Box::new(callback)))))
    }

    /// Calls the callback once.
    pub fn call(&self, value: T) {
        if let Some(callback) = self.0.lock().take() {
            callback(value);
        }
    }
}

impl<T> std::fmt::Debug for UiCallback<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_tuple("UiCallback").finish()
    }
}

/// The recordings a close command targets.
#[derive(Clone, Debug)]
pub enum CloseRecordingTarget {
    /// The active recording.
    Current,

    /// Every open recording.
    All,

    /// The named recordings.
    Some(Vec<StoreId>),

    /// The recordings loaded from these sources, whose streams are stopped too.
    Sources(Vec<crate::LogSource>),
}

/// The reply to one viewer-control request, delivered after its queued work completes.
pub type ViewerControlReply = UiCallback<Result<ViewerControlResponse, ViewerControlError>>;

/// Viewer-control commands, issued while streaming in datasets or by a remote client.
///
/// If you're not in a ui context you can safely ignore these.
///
/// [`Self::ViewerControl`] carries the whole `ViewerControlService` API, defined by
/// `viewer_control.proto`. That file lists every place an operation has to be added.
#[derive(Clone, Debug)]
pub enum ViewerControlCommand {
    /// Navigate to time/entities/anchors/etc. that are set in a `re_uri::Fragment`.
    SetUrlFragment {
        store_id: StoreId,

        /// Uri fragment, see `re_uri::Fragment` on how to parse it.
        // Not using `re_uri::Fragment` to avoid further dependency entanglement.
        fragment: String, //re_uri::Fragment,
    },

    /// One `egui_inspection` exchange, driving the viewer's widgets directly.
    ///
    /// Not a viewer-control operation: the payload is an opaque body of another protocol, which
    /// is why it travels beside the envelope rather than inside it.
    EguiInspect {
        /// MessagePack-encoded `egui_inspection::protocol::Request`.
        request: Vec<u8>,

        /// Callback receiving the MessagePack-encoded response, or why it could not be serviced.
        on_done: UiCallback<Result<Vec<u8>, InspectError>>,
    },

    /// One operation of the `ViewerControlService` API.
    ///
    /// The request names the operation, so this single variant covers all of them.
    ViewerControl {
        /// What to do.
        request: ViewerControlRequest,

        /// Callback receiving the matching response, or why the operation failed.
        ///
        /// Not necessarily called in the same frame: a screenshot completes only once the image
        /// has been captured and written to disk.
        on_done: ViewerControlReply,
    },
}

/// A viewer-control operation that failed, with the status a transport should report.
///
/// The viewer decides what went wrong; the transport decides how to say it. Keeping the code
/// here lets a non-gRPC transport report the same failure in its own terms.
#[derive(Clone, Debug)]
pub struct ViewerControlError {
    /// Which kind of failure this is.
    pub code: ViewerControlErrorCode,

    /// What went wrong, for a human.
    pub message: String,
}

impl ViewerControlError {
    /// The caller asked for something malformed.
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self {
            code: ViewerControlErrorCode::InvalidArgument,
            message: message.into(),
        }
    }

    /// The thing the caller named is not open.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            code: ViewerControlErrorCode::NotFound,
            message: message.into(),
        }
    }

    /// The viewer is not in a state where this can work.
    pub fn failed_precondition(message: impl Into<String>) -> Self {
        Self {
            code: ViewerControlErrorCode::FailedPrecondition,
            message: message.into(),
        }
    }

    /// The viewer failed to carry the operation out.
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            code: ViewerControlErrorCode::Internal,
            message: message.into(),
        }
    }
}

/// Why a viewer-control operation failed, in terms a transport can map to its own errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerControlErrorCode {
    /// The request was malformed.
    InvalidArgument,

    /// The requested thing does not exist.
    NotFound,

    /// The viewer cannot do this right now.
    FailedPrecondition,

    /// The viewer failed to carry it out.
    Internal,
}

/// Why a `save_screenshot` operation did not produce a screenshot.
#[derive(thiserror::Error, Debug)]
pub enum SaveScreenshotError {
    /// The requested view id could not be parsed as a UUID.
    #[error("Failed to parse view id {input:?}, expected a UUID: {source}")]
    InvalidViewId {
        /// The text that is not a UUID.
        input: String,

        /// Why the text is not a UUID.
        source: uuid::Error,
    },

    /// The requested view does not exist (or is not currently visible).
    #[error("View {view_id} not found")]
    ViewNotFound {
        /// The UUID of the requested view.
        view_id: uuid::Uuid,
    },

    /// The requested view is too small to screenshot.
    #[error("View {view_id} is too small for a screenshot")]
    ViewTooSmall {
        /// The UUID of the requested view.
        view_id: uuid::Uuid,
    },

    /// The captured pixel data could not be turned into an image.
    #[error("Failed to create image from screenshot data")]
    InvalidImageData,

    /// Writing the screenshot to disk failed.
    #[error("Failed to save screenshot to {}: {reason}", path.display())]
    SaveToPathFailed {
        /// The file the screenshot was to be written to.
        path: std::path::PathBuf,

        /// Why the write failed.
        reason: String,
    },

    /// Encoding the screenshot as a PNG failed.
    #[error("Failed to encode screenshot as PNG: {reason}")]
    EncodePngFailed {
        /// Why the encoding failed.
        reason: String,
    },
}

/// Why an `egui_inspect` operation could not be serviced.
#[derive(thiserror::Error, Debug)]
pub enum InspectError {
    /// The request bytes could not be decoded as an `egui_inspection` request.
    #[error("Failed to decode inspect request: {0}")]
    DecodeRequest(String),

    /// The `egui_inspection` response could not be encoded.
    #[error("Failed to encode inspect response: {0}")]
    EncodeResponse(String),
}

impl re_byte_size::SizeBytes for ViewerControlCommand {
    fn heap_size_bytes(&self) -> u64 {
        match self {
            Self::SetUrlFragment { store_id, fragment } => {
                store_id.heap_size_bytes() + fragment.heap_size_bytes()
            }

            // Dominated by any `egui_inspect` payload, which `encoded_len` accounts for.
            Self::EguiInspect {
                request,
                on_done: _,
            } => request.len() as u64,

            Self::ViewerControl {
                request,
                on_done: _,
            } => re_protos::external::prost::Message::encoded_len(request) as u64,
        }
    }
}
