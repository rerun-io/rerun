use std::time::Duration;

/// A request failed before a full response was received.
///
/// An HTTP error status, such as 404 or 500, is not an `Error`.
/// It arrives as a response with that status,
/// so check [`crate::BufferedResponse::is_success`].
///
/// The message never contains the request URL, since it may carry a secret,
/// such as a presigned query string. Callers add a redacted URL where it helps.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request was canceled before it completed.
    #[error("HTTP request was canceled")]
    Canceled,

    /// A `data:` URL is malformed.
    #[error("Malformed data URL: {0}")]
    DataUrl(#[from] data_url::DataUrlError),

    /// A base64 `data:` URL has an invalid payload.
    #[error("Invalid base64 in data URL: {0}")]
    DataUrlBase64(#[from] data_url::forgiving_base64::InvalidBase64),

    /// The request could not be sent, or its response could not be read.
    ///
    /// The message includes the whole source chain, since the top-level
    /// [`reqwest::Error`] message rarely says what went wrong.
    #[error("{}", re_error::format_ref(.0))]
    Reqwest(reqwest::Error),

    /// The server stopped sending the response body; see [`crate::STALL_TIMEOUT`].
    #[error("HTTP download stalled: no data arrived for {timeout:?}")]
    Stalled {
        /// How long the download waited for more data.
        timeout: Duration,
    },
}

impl From<reqwest::Error> for Error {
    fn from(err: reqwest::Error) -> Self {
        Self::Reqwest(err.without_url())
    }
}
