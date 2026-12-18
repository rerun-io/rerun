use std::sync::Arc;

use crate::connection_registry::ClientCredentialsError;
use crate::extract_trace_id;

/// Something went wrong while talking to a server.
///
/// Every [`ApiError`] names the server it is about, because the viewer can be connected to several
/// at once. It is therefore for server interactions only: a failure with no server behind it (a
/// local decode, a bad argument the client caught on its own) should use its own error type.
///
/// [`std::fmt::Display`] renders it as `{message}: {source} ({kind})`, followed by a details
/// section with the server, the trace-id, and whatever details the source carried. Keep `message`
/// free of the source's text: it is added when displaying.
///
/// A `message` that is nothing but the gRPC endpoint (`"/FetchChunks"`) is rendered as a detail
/// instead of as a prefix of the summary, so that the summary is what went wrong rather than a
/// chain of layers announcing that it did. That is the convention for a call whose only context
/// is the endpoint it made; a call site with more to say puts it in the message as prose.
#[derive(Clone, Debug)]
pub struct ApiError {
    /// The server this error is about.
    ///
    /// The viewer can be connected to several servers at once, so an error that doesn't name one
    /// leaves the user guessing.
    pub origin: re_uri::Origin,

    /// A message that does NOT include the contents of [`Self::source`].
    ///
    /// Either the gRPC endpoint on its own (`"/FetchChunks"`), or prose describing what was being
    /// attempted. See the type docs for how the two are displayed.
    ///
    /// Context that is not part of the sentence — a URL, a segment id — belongs in the details
    /// section rather than in the summary. Put it there with [`re_error::format_with_details`] or
    /// [`re_error::StructuredError`], never by writing the detail markers by hand.
    pub message: String,

    pub kind: ApiErrorKind,

    pub source: Option<Arc<dyn std::error::Error + Send + Sync + 'static>>,

    /// When the error comes from the server returning a trace id, we include it in the client
    /// error for easier reporting.
    trace_id: Option<opentelemetry::TraceId>,
}

/// Convenience for `Result<T, ApiError>`
pub type ApiResult<T = ()> = Result<T, ApiError>;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ApiErrorKind {
    NotFound,
    AlreadyExists,
    PermissionDenied,
    Unauthenticated,

    /// The requested operation or feature is not implemented.
    Unimplemented,
    Connection,
    Timeout,
    Internal,
    InvalidArguments,
    FailedPrecondition,
    ResourcesExhausted,

    /// Failed to decode data received from the server (e.g. protobuf → Arrow conversion).
    Deserialization,

    /// Failed to encode data for sending to the server.
    Serialization,

    InvalidServer,
}

impl From<tonic::Code> for ApiErrorKind {
    fn from(code: tonic::Code) -> Self {
        match code {
            tonic::Code::NotFound => Self::NotFound,
            tonic::Code::AlreadyExists => Self::AlreadyExists,
            tonic::Code::PermissionDenied => Self::PermissionDenied,
            tonic::Code::ResourceExhausted => Self::ResourcesExhausted,
            tonic::Code::Unauthenticated => Self::Unauthenticated,
            tonic::Code::Unimplemented => Self::Unimplemented,
            tonic::Code::Unavailable => Self::Connection,
            tonic::Code::InvalidArgument => Self::InvalidArguments,
            tonic::Code::FailedPrecondition => Self::FailedPrecondition,
            tonic::Code::DeadlineExceeded => Self::Timeout,
            _ => Self::Internal,
        }
    }
}

impl ApiErrorKind {
    /// Transient errors that may succeed on retry (with backoff).
    pub fn is_retryable(self) -> bool {
        match self {
            Self::Connection | Self::Timeout | Self::Internal | Self::ResourcesExhausted => true,

            Self::NotFound
            | Self::AlreadyExists
            | Self::PermissionDenied
            | Self::Unauthenticated
            | Self::Unimplemented
            | Self::InvalidArguments
            | Self::FailedPrecondition
            | Self::Deserialization
            | Self::Serialization
            | Self::InvalidServer => false,
        }
    }
}

impl std::fmt::Display for ApiErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "NotFound"),
            Self::AlreadyExists => write!(f, "AlreadyExists"),
            Self::PermissionDenied => write!(f, "PermissionDenied"),
            Self::Unauthenticated => write!(f, "Unauthenticated"),
            Self::Unimplemented => write!(f, "Unimplemented"),
            Self::Connection => write!(f, "Connection"),
            Self::Internal => write!(f, "Internal"),
            Self::InvalidArguments => write!(f, "InvalidArguments"),
            Self::FailedPrecondition => write!(f, "FailedPrecondition"),
            Self::ResourcesExhausted => write!(f, "ResourcesExhausted"),
            Self::Deserialization => write!(f, "Deserialization"),
            Self::Serialization => write!(f, "Serialization"),
            Self::Timeout => write!(f, "Timeout"),
            Self::InvalidServer => write!(f, "InvalidServer"),
        }
    }
}

impl ApiError {
    #[inline]
    fn new(origin: &re_uri::Origin, kind: ApiErrorKind, message: impl Into<String>) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind,
            source: None,
            trace_id: None,
        }
    }

    /// Do NOT include `err` in the `message` - it will be added for you.
    #[inline]
    fn new_with_source(
        origin: &re_uri::Origin,
        err: impl std::error::Error + Send + Sync + 'static,
        kind: ApiErrorKind,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind,
            source: Some(Arc::new(err)),
            trace_id: None,
        }
    }

    /// Do NOT include `err` in the `message` - it will be added for you.
    #[inline]
    fn new_with_source_and_trace_id(
        origin: &re_uri::Origin,
        err: impl std::error::Error + Send + Sync + 'static,
        kind: ApiErrorKind,
        message: impl Into<String>,
        trace_id: opentelemetry::TraceId,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind,
            source: Some(Arc::new(err)),
            trace_id: Some(trace_id),
        }
    }

    /// Construct an [`ApiError`] with an explicit `kind` and an optional `trace_id`.
    ///
    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn with_kind_and_source(
        origin: &re_uri::Origin,
        kind: ApiErrorKind,
        trace_id: Option<opentelemetry::TraceId>,
        err: impl std::error::Error + Send + Sync + 'static,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    /// Convert an unsuccessful HTTP status into an [`ApiError`].
    ///
    /// See [`Self::http_status_with_source`] for how statuses map to error kinds.
    pub fn http_status(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        status: http::StatusCode,
        message: impl Into<String>,
    ) -> Self {
        Self::http_status_with_source(
            origin,
            trace_id,
            status,
            std::io::Error::other(format!("HTTP {status}")),
            message,
        )
    }

    /// Convert an unsuccessful HTTP status into an [`ApiError`] with a specific source error.
    ///
    /// Authentication, authorization, missing-resource, precondition, and throttling responses map
    /// to their corresponding API error kinds.
    /// 503 counts as throttling, because S3 sends it when a client exceeds its request rate
    /// (`SlowDown`).
    /// Other server errors are treated as connection failures so callers may retry them.
    /// Other statuses indicate that the server did not honor the expected HTTP protocol.
    ///
    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn http_status_with_source(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        status: http::StatusCode,
        err: impl std::error::Error + Send + Sync + 'static,
        message: impl Into<String>,
    ) -> Self {
        let kind = match status {
            http::StatusCode::UNAUTHORIZED => ApiErrorKind::Unauthenticated,
            http::StatusCode::FORBIDDEN => ApiErrorKind::PermissionDenied,
            http::StatusCode::NOT_FOUND => ApiErrorKind::NotFound,
            http::StatusCode::PRECONDITION_FAILED => ApiErrorKind::FailedPrecondition,
            http::StatusCode::TOO_MANY_REQUESTS | http::StatusCode::SERVICE_UNAVAILABLE => {
                ApiErrorKind::ResourcesExhausted
            }
            _ if status.is_server_error() => ApiErrorKind::Connection,
            _ => ApiErrorKind::InvalidServer,
        };
        Self::with_kind_and_source(origin, kind, trace_id, err, message)
    }

    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn tonic(origin: &re_uri::Origin, err: tonic::Status, message: impl Into<String>) -> Self {
        let message = message.into();
        let kind = ApiErrorKind::from(err.code());

        // On the web, the browser blocks failed `fetch` calls (CORS, mixed content, server
        // unreachable, DNS, …) and — for security reasons — hides the actual cause from
        // JavaScript, surfacing only an opaque message (e.g. `TypeError: Failed to fetch` in
        // Chrome, `NetworkError when attempting to fetch resource` in Firefox, `Load failed` in
        // Safari). `tonic-web-wasm-client` wraps all of these as `Error::JsError`, which tonic
        // turns into a `Code::Unknown` status whose message is prefixed `js api error:`.
        //
        // Note: other `Code::Unknown` variants (malformed response, missing content-type, …)
        // mean the server *did* respond but with non-gRPC data (wrong port, a proxy serving
        // HTML, …) — those are not network failures, so we deliberately don't add the hint there.
        //
        // Point the user at the developer console, where the browser *does* print the real
        // reason (e.g. the missing CORS header).
        #[cfg(target_arch = "wasm32")]
        let (kind, message) = if err.code() == tonic::Code::Unknown
            && err.message().to_ascii_lowercase().contains("js api error")
        {
            (
                ApiErrorKind::Connection,
                format!(
                    "{message}: failed to reach the server. \
                     This is often a CORS issue, but can also mean the server is unreachable. \
                     Open your browser's developer console for the underlying error."
                ),
            )
        } else {
            (kind, message)
        };

        let trace_id = extract_trace_id(err.metadata());
        let err = crate::TonicStatusError::from(err); // Wrap in TonicStatusError so we get our nice Display formatting
        if let Some(trace_id) = trace_id {
            Self::new_with_source_and_trace_id(origin, err, kind, message, trace_id)
        } else {
            Self::new_with_source(origin, err, kind, message)
        }
    }

    /// Sets the trace-id if not already set.
    #[must_use]
    pub fn with_trace_id(mut self, trace_id: Option<opentelemetry::TraceId>) -> Self {
        if self.trace_id.is_none() {
            self.trace_id = trace_id;
        }
        self
    }

    /// Failed to decode data received from the server.
    pub fn deserialization(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind: ApiErrorKind::Deserialization,
            source: None,
            trace_id,
        }
    }

    /// Failed to decode data received from the server.
    ///
    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn deserialization_with_source(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        err: impl std::error::Error + Send + Sync + 'static,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind: ApiErrorKind::Deserialization,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    /// Failed to decode a quiver record batch received from the server.
    ///
    /// Decoding server data is a [`ApiErrorKind::Deserialization`]; the quiver error names the
    /// offending column and the exact mismatch, so no extra message is needed.
    pub fn deserialization_quiver(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        err: quiver::Error,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: "failed to decode record batch".to_owned(),
            kind: ApiErrorKind::Deserialization,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    /// Like [`Self::deserialization_quiver`], but names where the batch came from (the endpoint or
    /// response stream); the quiver error itself only describes the schema mismatch.
    pub fn deserialization_quiver_from(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        err: quiver::Error,
        context: impl std::fmt::Display,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: format!("failed to decode record batch from {context}"),
            kind: ApiErrorKind::Deserialization,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    /// Failed to encode data for sending to the server.
    pub fn serialization(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::Serialization, message)
    }

    /// Failed to encode a quiver record batch for sending to the server.
    pub fn serialization_quiver(origin: &re_uri::Origin, err: quiver::Error) -> Self {
        Self::new_with_source(
            origin,
            err,
            ApiErrorKind::Serialization,
            "failed to encode record batch",
        )
    }

    /// Failed to encode data for sending to the server.
    ///
    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn serialization_with_source(
        origin: &re_uri::Origin,
        err: impl std::error::Error + Send + Sync + 'static,
        message: impl Into<String>,
    ) -> Self {
        Self::new_with_source(origin, err, ApiErrorKind::Serialization, message)
    }

    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn invalid_arguments_with_source(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        err: impl std::error::Error + Send + Sync + 'static,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind: ApiErrorKind::InvalidArguments,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    pub fn not_found(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::NotFound, message)
    }

    pub fn already_exists(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::AlreadyExists, message)
    }

    pub fn invalid_arguments(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::InvalidArguments, message)
    }

    /// The request's preconditions are not met.
    pub fn failed_precondition(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::FailedPrecondition, message)
    }

    /// The requested operation or feature is not implemented.
    pub fn unimplemented(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::Unimplemented, message)
    }

    pub fn internal(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::Internal, message)
    }

    /// Failed to decode a quiver record batch. The quiver error names the offending column and the
    /// record-batch schema, so no extra message is needed.
    pub fn internal_quiver(origin: &re_uri::Origin, err: quiver::Error) -> Self {
        Self::new_with_source(
            origin,
            err,
            ApiErrorKind::Internal,
            "failed to decode record batch",
        )
    }

    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn internal_with_source(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        err: impl std::error::Error + Send + Sync + 'static,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind: ApiErrorKind::Internal,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn connection_with_source(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        err: impl std::error::Error + Send + Sync + 'static,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind: ApiErrorKind::Connection,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    pub fn connection(origin: &re_uri::Origin, message: impl Into<String>) -> Self {
        Self::new(origin, ApiErrorKind::Connection, message)
    }

    pub fn permission_denied(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind: ApiErrorKind::PermissionDenied,
            source: None,
            trace_id,
        }
    }

    /// Do NOT include `err` in the `message` - it will be added for you.
    pub fn credentials_with_source(
        origin: &re_uri::Origin,
        trace_id: Option<opentelemetry::TraceId>,
        err: ClientCredentialsError,
        message: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.clone(),
            message: message.into(),
            kind: ApiErrorKind::Unauthenticated,
            source: Some(Arc::new(err)),
            trace_id,
        }
    }

    /// Helper method to downcast the source error to a `ClientCredentialsError` if possible.
    #[inline]
    pub fn as_client_credentials_error(&self) -> Option<&ClientCredentialsError> {
        self.source
            .as_ref()?
            .downcast_ref::<ClientCredentialsError>()
    }

    #[inline]
    pub fn is_client_credentials_error(&self) -> bool {
        self.kind == ApiErrorKind::Unauthenticated
            && matches!(self.source.as_ref(), Some(e) if e.is::<ClientCredentialsError>())
    }
}

/// The gRPC endpoint a message names, if that is all it names: `"/FetchChunks"`, but not
/// `"/CreateTable: entry ID not set in response"`.
///
/// The leading `/` and the absence of any prose is what distinguishes the two. Call sites that
/// have something to say beyond the endpoint keep saying it in the summary.
pub fn endpoint_only(message: &str) -> Option<&str> {
    let message = message.trim();
    (message.starts_with('/') && !message.contains(char::is_whitespace)).then_some(message)
}

impl From<&ApiError> for re_error::StructuredError {
    fn from(err: &ApiError) -> Self {
        let ApiError {
            message,
            kind,
            source,
            origin,
            trace_id,
        } = err;

        let source = source.as_ref().map(|err| err.to_string());

        // A `message` may carry detail lines of its own (a long URL, say), which belong in the
        // one details section rather than in the summary.
        let message = Self::parse(message);

        let mut details = Vec::new();

        details.push(format!("Server: {origin}"));

        // An endpoint-only message says which call failed, not what went wrong; the source says
        // that, in words that already name the operation. Keeping both in the summary reads as the
        // same failure told twice, so the endpoint goes to the details.
        //
        // Only when there is a source, or hoisting it would leave nothing to read.
        let endpoint = source
            .is_some()
            .then(|| endpoint_only(&message.summary))
            .flatten();
        let has_endpoint = endpoint.is_some();
        if let Some(endpoint) = endpoint {
            details.push(format!("Endpoint: {endpoint}"));
        }

        if let Some(trace_id) = trace_id {
            details.push(format!("trace-id: {trace_id}"));
        }

        let source_summary = source.as_deref().map(|source| {
            let source = Self::parse(source);
            details.extend(source.details);
            source.summary
        });

        // A gRPC source already names its status code, and our kind is derived from that very
        // code; naming it again would say the same thing twice. `Unknown` is the exception: the
        // source leaves that one out, so the kind is all the reader gets.
        let kind_is_the_grpc_code = err
            .source
            .as_ref()
            .and_then(|source| source.downcast_ref::<crate::TonicStatusError>())
            .map(|status| status.as_ref().code())
            .is_some_and(|code| code != tonic::Code::Unknown && ApiErrorKind::from(code) == *kind);

        let kind = if kind_is_the_grpc_code {
            String::new()
        } else {
            format!(" ({kind})")
        };

        let Self {
            summary: message,
            details: message_details,
        } = message;
        let message = if has_endpoint { "" } else { &message };

        let summary = match source_summary {
            Some(source_summary) if message.is_empty() => format!("{source_summary}{kind}"),
            Some(source_summary) => format!("{message}: {source_summary}{kind}"),
            None => format!("{message}{kind}"),
        };

        Self::from_summary(summary.trim_start())
            .with_details(details)
            .with_details(message_details)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        re_error::StructuredError::from(self).fmt(f)
    }
}

impl std::error::Error for ApiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|e| e.as_ref() as &(dyn std::error::Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worst case: a server error whose message carries details of its own, plus response
    /// metadata, plus a trace-id, plus a known server.
    ///
    /// Everything the user needs must be in the summary, and everything else on the detail lines,
    /// without any of it being said twice.
    #[test]
    fn test_display_of_server_error() {
        let mut status = tonic::Status::not_found(
            "the dataset has no promoted revision yet\n- dataset url: file:///path/to/file",
        );
        status.metadata_mut().insert(
            crate::GRPC_RESPONSE_TRACEID_HEADER,
            tonic::metadata::MetadataValue::from_static("abba000000000000000000000000abba"),
        );

        let origin = "rerun+https://api.example.com:443"
            .parse::<re_uri::Origin>()
            .expect("hardcoded origin should parse");

        let err = ApiError::tonic(&origin, status, "/GetRrdManifest");

        assert_eq!(
            err.to_string(),
            "the dataset has no promoted revision yet (NotFound)\n\
             - Server: rerun://api.example.com:443\n\
             - Endpoint: /GetRrdManifest\n\
             - trace-id: abba000000000000000000000000abba\n\
             - dataset url: file:///path/to/file\n\
             - metadata: {\"x-request-trace-id\": \"abba000000000000000000000000abba\"}"
        );
    }

    /// A code that has no `ApiErrorKind` of its own must still be named, or it is lost: several
    /// of them collapse into `Internal`.
    #[test]
    fn test_display_keeps_a_collapsed_grpc_code() {
        let err = ApiError::tonic(
            &re_uri::Origin::test(),
            tonic::Status::aborted("transaction aborted"),
            "/RegisterWithDataset",
        );

        assert_eq!(
            err.to_string(),
            "transaction aborted (Aborted)\n\
             - Server: rerun://example.com:443\n\
             - Endpoint: /RegisterWithDataset"
        );
    }

    /// A URL is context, not part of the sentence: it must not stretch the summary a reader is
    /// meant to take in at a glance.
    #[test]
    fn test_display_hoists_details_out_of_the_message() {
        let err = ApiError::connection_with_source(
            &re_uri::Origin::test(),
            None,
            std::io::Error::other("connection reset"),
            re_error::format_with_details(
                "failed to fetch RRD manifest directly",
                "URL: https://example.com/very/long/path.rrd",
            ),
        );

        assert_eq!(
            err.to_string(),
            "failed to fetch RRD manifest directly: connection reset (Connection)\n\
             - Server: rerun://example.com:443\n\
             - URL: https://example.com/very/long/path.rrd"
        );
    }

    /// A call site with something to say beyond the endpoint keeps saying it in the summary,
    /// endpoint and all: there is no endpoint to hoist out of prose.
    #[test]
    fn test_display_keeps_a_message_that_is_more_than_an_endpoint() {
        let err = ApiError::tonic(
            &re_uri::Origin::test(),
            tonic::Status::internal("the table is gone"),
            "/CreateTable, retried twice",
        );

        assert_eq!(
            err.to_string(),
            "/CreateTable, retried twice: the table is gone (Internal)\n\
             - Server: rerun://example.com:443"
        );
    }

    /// Without a source there is nothing to promote into the summary, so the endpoint stays put
    /// rather than leaving the reader with a lone error kind.
    #[test]
    fn test_display_keeps_an_endpoint_that_is_all_there_is() {
        assert_eq!(
            ApiError::internal(&re_uri::Origin::test(), "/CreateTable").to_string(),
            "/CreateTable (Internal)\n- Server: rerun://example.com:443"
        );
    }

    #[test]
    fn test_display_without_source_or_trace_id() {
        assert_eq!(
            ApiError::internal(&re_uri::Origin::test(), "something went wrong").to_string(),
            "something went wrong (Internal)\n- Server: rerun://example.com:443"
        );
    }

    /// 503 is throttling like 429, but the rest of the 5xx range is still a connection failure.
    #[test]
    fn test_http_status_503_is_throttling() {
        let kind = |status| {
            let status = http::StatusCode::from_u16(status).unwrap();
            ApiError::http_status(&re_uri::Origin::test(), None, status, "").kind
        };
        assert_eq!(kind(429), ApiErrorKind::ResourcesExhausted);
        assert_eq!(kind(503), ApiErrorKind::ResourcesExhausted);
        assert_eq!(kind(500), ApiErrorKind::Connection);
        assert_eq!(kind(599), ApiErrorKind::Connection);
    }
}
