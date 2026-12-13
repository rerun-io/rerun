use std::{error::Error as _, fmt::Write as _};

use re_protos::cloud::v1alpha1::ext::{SOURCE_CHANGED_MESSAGE, url_strip_query};
use re_protos::common::v1alpha1::ext::SegmentId;

/// Maximum number of `Error::source` levels to unwind when building an error
/// message. A safety bound against a pathological self-referential source chain.
const MAX_ERROR_SOURCE_DEPTH: usize = 10;

/// What kind of failure a [`DirectFetchError`] is, and so whether it is worth retrying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectFetchErrorKind {
    /// The fetched bytes are not a valid chunk message.
    Decode,

    /// Any other failure that is not worth retrying.
    Permanent,

    /// The object changed since the caller recorded its `ETag`.
    SourceChanged,

    /// The object store rejected the request because of the client's request rate.
    Throttled,

    /// A failure that the same request may not hit again, e.g. a lost connection or a `500`.
    Transient,
}

/// Error from a direct URL fetch attempt.
#[derive(Debug)]
pub struct DirectFetchError {
    msg: String,

    kind: DirectFetchErrorKind,
}

impl DirectFetchError {
    /// A [`DirectFetchErrorKind::Transient`] error.
    pub fn transient(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            kind: DirectFetchErrorKind::Transient,
        }
    }

    /// A [`DirectFetchErrorKind::Permanent`] error.
    pub fn permanent(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            kind: DirectFetchErrorKind::Permanent,
        }
    }

    /// A [`DirectFetchErrorKind::Decode`] error.
    pub fn decode(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            kind: DirectFetchErrorKind::Decode,
        }
    }

    /// Appends `source_url` to the message.
    ///
    /// The URL's query string is stripped, since it may carry presigned credentials.
    #[must_use]
    pub fn with_url(self, source_url: &str) -> Self {
        Self {
            msg: re_error::format_with_details(
                self.msg,
                format!("URL: {}", url_strip_query(source_url)),
            ),
            kind: self.kind,
        }
    }

    /// The source object backing this fetch has changed since the dataset was
    /// registered. Non-retryable: re-trying produces the same drift.
    pub fn source_changed(segment_id: Option<&SegmentId>) -> Self {
        let msg = if let Some(id) = segment_id {
            format!("{SOURCE_CHANGED_MESSAGE}: {id}")
        } else {
            SOURCE_CHANGED_MESSAGE.to_owned()
        };
        Self {
            msg,
            kind: DirectFetchErrorKind::SourceChanged,
        }
    }

    /// The error message, as shown by `Display`.
    pub fn message(&self) -> &str {
        &self.msg
    }

    /// What kind of failure this is.
    pub fn kind(&self) -> DirectFetchErrorKind {
        self.kind
    }

    /// Whether the same request may succeed when sent again.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind,
            DirectFetchErrorKind::Throttled | DirectFetchErrorKind::Transient
        )
    }
}

impl std::fmt::Display for DirectFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for DirectFetchError {}

pub fn classify_http_status(status: reqwest::StatusCode) -> DirectFetchError {
    DirectFetchError {
        msg: format!("HTTP request returned status {status}"),
        kind: status_kind(status),
    }
}

/// The error to report once `attempts` attempts failed, the last one with `last`.
///
/// Keeps the kind, so that e.g. throttling is still reported as throttling.
pub fn after_attempts(last: &DirectFetchError, attempts: usize) -> DirectFetchError {
    DirectFetchError {
        msg: format!("request failed after {attempts} attempts: {}", last.msg),
        kind: last.kind,
    }
}

/// S3 answers with 503 (`SlowDown`) when a client exceeds its request rate.
fn status_kind(status: reqwest::StatusCode) -> DirectFetchErrorKind {
    match status {
        reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE => {
            DirectFetchErrorKind::Throttled
        }
        reqwest::StatusCode::BAD_REQUEST
        | reqwest::StatusCode::UNAUTHORIZED
        | reqwest::StatusCode::FORBIDDEN
        | reqwest::StatusCode::METHOD_NOT_ALLOWED => DirectFetchErrorKind::Permanent,
        _ => DirectFetchErrorKind::Transient,
    }
}

impl From<reqwest::Error> for DirectFetchError {
    fn from(err: reqwest::Error) -> Self {
        let status = err.status();

        // Strip the query string before the URL enters any error message:
        // presigned URLs carry credentials (`X-Amz-Security-Token`, signature)
        // that must not leak into logs.
        let redacted_url = err.url().map(|u| url_strip_query(u.as_str()).to_owned());
        let err = err.without_url();

        let mut msg = match status {
            Some(status) => {
                format!("HTTP request failed with status {status}: {err}")
            }
            None => format!("HTTP request failed: {err}"),
        };

        // reqwest's immediate source is often an opaque wrapper (e.g. `client error (Connect)`)
        // whose own source carries the actionable OS cause (`connection refused`,
        // `operation timed out`, `no route to host`).
        let mut source = err.source();
        for _ in 0..MAX_ERROR_SOURCE_DEPTH {
            let Some(cause) = source else { break };
            if let Err(err) = write!(msg, " ({cause})") {
                re_log::debug!("Failed to append error source to message: {err}");
                break;
            }
            source = cause.source();
        }

        if let Some(url) = redacted_url {
            msg = re_error::format_with_details(msg, format!("URL: {url}"));
        }

        Self {
            msg,
            kind: status.map_or(DirectFetchErrorKind::Transient, status_kind),
        }
    }
}
