//! Rerun gRPC header conventions: the `x-rerun-*` header consts, the
//! [`RerunVersionInterceptor`] that stamps every outbound request with the
//! client (or server) identity and version, the matching tower `Layer`
//! helpers that wire it into a stack, and a small fork of
//! `tower-http::propagate_header` used to propagate multiple Rerun headers
//! between requests and responses.

/// The HTTP header key that identifies a client instance.
pub const RERUN_HTTP_HEADER_CLIENT_ID: &str = "x-rerun-client-id";

/// The HTTP header key to pass an entry ID to the `RerunCloudService` APIs.
pub const RERUN_HTTP_HEADER_ENTRY_ID: &str = "x-rerun-entry-id";

/// The HTTP header key to pass an entry name to the `RerunCloudService` APIs.
///
/// This will automatically be resolved to an entry ID, as long as a dataset with the associated
/// name can be found in the database.
///
/// This is serialized as base64-encoded data (hence `-bin`), since entry names can be any UTF8 strings,
/// while HTTP2 headers only support ASCII.
pub const RERUN_HTTP_HEADER_ENTRY_NAME: &str = "x-rerun-entry-name-bin";

/// The HTTP header key to pass a minimum dataset revision to dataset read APIs.
///
/// Clients may attach this header to write requests, where it is ignored.
pub const RERUN_HTTP_HEADER_DATASET_REVISION: &str = "x-rerun-dataset-revision";

/// The HTTP header key that all our official gRPC clients use to specify their identity and version.
///
/// All our official gRPC servers make sure to always return a copy of this header to the client as-is, in
/// addition to propagating it into our gRPC metrics and traces.
pub const RERUN_HTTP_HEADER_CLIENT_VERSION: &str = "x-rerun-client-version";

/// The HTTP header key that all our official gRPC servers use to specify their identity and version.
///
/// All our official gRPC servers always set this header in all their responses, in addition to
/// propagating it into our gRPC metrics and traces.
pub const RERUN_HTTP_HEADER_SERVER_VERSION: &str = "x-rerun-server-version";

/// The HTTP header key that a viewer sends its secret in, on every call to
/// `ReverseViewerControlService`.
///
/// Not [`HTTP_HEADER_AUTHORIZATION`], since that one carries Rerun DB credentials.
pub const RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET: &str = "x-rerun-viewer-control-secret";

/// HTTP authorization header key, used to transport authorization tokens
pub const HTTP_HEADER_AUTHORIZATION: &str = "authorization";

// ---

pub type RerunHeadersLayer = tower::layer::util::Stack<
    PropagateHeadersLayer,
    tower::layer::util::Stack<
        tonic::service::InterceptorLayer<RerunVersionInterceptor>,
        tower::layer::util::Identity,
    >,
>;

#[derive(Clone)]
pub enum RerunIdentity {
    Client { id: Tuid, name: Option<String> },
    Service { name: Option<String> },
}

/// Instantiates a compound [`tower::Layer`] that handles all things related to Rerun headers.
pub fn new_rerun_headers_layer(
    identity: RerunIdentity,
    version: Option<String>,
) -> RerunHeadersLayer {
    tower::ServiceBuilder::new()
        .layer(tonic::service::interceptor::InterceptorLayer::new({
            RerunVersionInterceptor::new(identity, version)
        }))
        .layer(new_rerun_headers_propagation_layer())
        .into_inner()
}

/// Build the standard SDK-side Rerun headers layer.
///
/// This is the `(identity, version)` pair every Rerun gRPC client should use
/// unless it has a specific reason not to (e.g. the `redap_cli` binary, which advertises
/// its own `CARGO_PKG_VERSION`). It is the single source of truth for client-side header
/// configuration, so any path that opens a sibling channel (the main redap RPC stack, the
/// per-connection analytics OTLP exports, etc.) presents the same
/// `x-rerun-client-version` value to the server.
///
/// `name` overrides the client identity, e.g. to tell apart SDK components sharing a process.
/// Otherwise, on wasm the identity is hard-coded to `"rerun-web"` so the cloud server can
/// distinguish browser traffic, and on native it falls through the standard
/// `RerunVersionInterceptor` chain (`OTEL_SERVICE_NAME` → exe stem → `re_protos`'s
/// `CARGO_PKG_NAME`). On native, the version respects `RERUN_CLIENT_VERSION_OVERRIDE` for tests.
#[cfg(target_arch = "wasm32")]
pub fn new_rerun_client_headers_layer(name: Option<String>) -> RerunHeadersLayer {
    new_rerun_headers_layer(
        RerunIdentity::Client {
            id: Tuid::new(),
            name: Some(name.unwrap_or_else(|| "rerun-web".to_owned())),
        },
        None,
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub fn new_rerun_client_headers_layer(name: Option<String>) -> RerunHeadersLayer {
    new_rerun_headers_layer(
        RerunIdentity::Client {
            id: Tuid::new(),
            name,
        },
        std::env::var("RERUN_CLIENT_VERSION_OVERRIDE").ok(),
    )
}

/// Creates a new [`tower::Layer`] middleware that always makes sure to propagate Rerun headers
/// back and forth across requests and responses.
pub fn new_rerun_headers_propagation_layer() -> PropagateHeadersLayer {
    PropagateHeadersLayer::new(
        [
            http::HeaderName::from_static(RERUN_HTTP_HEADER_ENTRY_ID),
            http::HeaderName::from_static(RERUN_HTTP_HEADER_CLIENT_VERSION),
            http::HeaderName::from_static(RERUN_HTTP_HEADER_SERVER_VERSION),
        ]
        .into_iter()
        .collect(),
    )
}

/// Implements a `[tonic::service::Interceptor]` that records the identity and version of the client and/or server
/// in well-known headers.
///
/// See also [`RERUN_HTTP_HEADER_CLIENT_VERSION`] & [`RERUN_HTTP_HEADER_SERVER_VERSION`].
#[derive(Clone)]
pub struct RerunVersionInterceptor {
    identity: ResolvedRerunIdentity,
    version: String,
}

#[derive(Clone)]
enum ResolvedRerunIdentity {
    Client { id: Tuid, name: String },
    Service { name: String },
}

impl RerunVersionInterceptor {
    pub fn new_client(name: Option<String>, version: Option<String>) -> Self {
        Self::new(
            RerunIdentity::Client {
                id: Tuid::new(),
                name,
            },
            version,
        )
    }

    pub fn new_server(name: Option<String>, version: Option<String>) -> Self {
        Self::new(RerunIdentity::Service { name }, version)
    }

    pub fn new(identity: RerunIdentity, version: Option<String>) -> Self {
        let resolve_name = |name: Option<String>| {
            let name = name
                .or_else(|| std::env::var("OTEL_SERVICE_NAME").ok())
                .or_else(|| {
                    let path = std::env::current_exe().ok()?;
                    path.file_stem()
                        .map(|stem| stem.to_string_lossy().to_string())
                })
                .unwrap_or_else(|| env!("CARGO_PKG_NAME").to_owned());

            if name.is_ascii() {
                name
            } else {
                "<non_ascii_name_redacted>".to_owned()
            }
        };

        let identity = match identity {
            RerunIdentity::Client { id, name } => ResolvedRerunIdentity::Client {
                id,
                name: resolve_name(name),
            },
            RerunIdentity::Service { name } => ResolvedRerunIdentity::Service {
                name: resolve_name(name),
            },
        };
        let version = version.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());

        Self { identity, version }
    }
}

impl tonic::service::Interceptor for RerunVersionInterceptor {
    fn call(&mut self, mut req: tonic::Request<()>) -> tonic::Result<tonic::Request<()>> {
        let Self { identity, version } = self;

        let (name, version_header) = match identity {
            ResolvedRerunIdentity::Client { id, name } => {
                let client_id: tonic::metadata::AsciiMetadataValue = id
                    .to_string()
                    .parse()
                    .map_err(|err| tonic::Status::internal(format!("invalid client ID: {err}")))?;
                req.metadata_mut()
                    .insert(RERUN_HTTP_HEADER_CLIENT_ID, client_id);
                (name, RERUN_HTTP_HEADER_CLIENT_VERSION)
            }
            ResolvedRerunIdentity::Service { name } => (name, RERUN_HTTP_HEADER_SERVER_VERSION),
        };

        let version = format!("{name}/{version}");

        req.metadata_mut().insert(
            version_header,
            version
                .parse()
                .expect("cannot fail, checked in constructor"),
        );

        Ok(req)
    }
}

// ---

// NOTE: This is a fork of <https://docs.rs/tower-http/0.6.6/tower_http/propagate_header/struct.PropagateHeader.html>.
//
// It exists to prevent never-ending chains of generics when propagating multiple headers, e.g.:
// ```
// pub type RedapClientStack =
//     re_perf_telemetry::external::tower_http::propagate_header::PropagateHeader<
//         re_perf_telemetry::external::tower_http::propagate_header::PropagateHeader<
//             re_perf_telemetry::external::tower_http::propagate_header::PropagateHeader<
//                 re_perf_telemetry::external::tower_http::propagate_header::PropagateHeader<
//                     re_perf_telemetry::external::tower_http::trace::Trace<
//                         tonic::service::interceptor::InterceptedService<
//                             tonic::service::interceptor::InterceptedService<
//                                 tonic::transport::Channel,
//                                 re_auth::client::AuthDecorator,
//                             >,
//                             re_perf_telemetry::TracingInjectorInterceptor,
//                         >,
//                         re_perf_telemetry::external::tower_http::classify::SharedClassifier<
//                             re_perf_telemetry::external::tower_http::classify::GrpcErrorsAsFailures,
//                         >,
//                         re_perf_telemetry::GrpcMakeSpan,
//                     >,
//                 >,
//             >,
//         >,
//     >;
// ```
// which instead becomes this:
// ```
// pub type RedapClientStack =
//     PropagateHeaders<
//         re_perf_telemetry::external::tower_http::trace::Trace<
//             tonic::service::interceptor::InterceptedService<
//                 tonic::service::interceptor::InterceptedService<
//                     tonic::transport::Channel,
//                     re_auth::client::AuthDecorator,
//                 >,
//                 re_perf_telemetry::TracingInjectorInterceptor,
//             >,
//             re_perf_telemetry::external::tower_http::classify::SharedClassifier<
//                 re_perf_telemetry::external::tower_http::classify::GrpcErrorsAsFailures,
//             >,
//             re_perf_telemetry::GrpcMakeSpan,
//         >,
//     >;
// ```

use std::collections::HashSet;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use http::header::HeaderName;
use http::{HeaderValue, Request, Response};
use pin_project_lite::pin_project;
use re_tuid::Tuid;
use tower::Service;
use tower::layer::Layer;

/// Layer that applies [`PropagateHeaders`] which propagates multiple headers at once from requests to responses.
///
/// If the headers are present on the request they'll be applied to the response as well. This could
/// for example be used to propagate headers such as `x-rerun-entry-id`, `x-rerun-client-version`, etc.
#[derive(Clone, Debug)]
pub struct PropagateHeadersLayer {
    headers: HashSet<HeaderName>,
}

impl PropagateHeadersLayer {
    /// Create a new [`PropagateHeadersLayer`].
    pub fn new(headers: HashSet<HeaderName>) -> Self {
        Self { headers }
    }
}

impl<S> Layer<S> for PropagateHeadersLayer {
    type Service = PropagateHeaders<S>;

    fn layer(&self, inner: S) -> Self::Service {
        PropagateHeaders {
            inner,
            headers: self.headers.clone(),
        }
    }
}

/// Middleware that propagates multiple headers at once from requests to responses.
///
/// If the headers are present on the request they'll be applied to the response as well. This could
/// for example be used to propagate headers such as `x-rerun-entry-id`, `x-rerun-client-version`, etc.
#[derive(Clone, Debug)]
pub struct PropagateHeaders<S> {
    inner: S,
    headers: HashSet<HeaderName>,
}

impl<S> PropagateHeaders<S> {
    /// Create a new [`PropagateHeaders`] that propagates the given header.
    pub fn new(inner: S, headers: HashSet<HeaderName>) -> Self {
        Self { inner, headers }
    }

    /// Returns a new [`Layer`] that wraps services with a `PropagateHeaders` middleware.
    ///
    /// [`Layer`]: tower::layer::Layer
    pub fn layer(headers: HashSet<HeaderName>) -> PropagateHeadersLayer {
        PropagateHeadersLayer::new(headers)
    }
}

impl<ReqBody, ResBody, S> Service<Request<ReqBody>> for PropagateHeaders<S>
where
    S: Service<Request<ReqBody>, Response = Response<ResBody>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = ResponseFuture<S::Future>;

    #[inline]
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Request<ReqBody>) -> Self::Future {
        let headers_and_values = self
            .headers
            .iter()
            .filter_map(|name| {
                req.headers()
                    .get(name)
                    .cloned()
                    .map(|value| (name.clone(), value))
            })
            .collect();

        ResponseFuture {
            future: self.inner.call(req),
            headers_and_values,
        }
    }
}

pin_project! {
    /// Response future for [`PropagateHeaders`].
    #[derive(Debug)]
    pub struct ResponseFuture<F> {
        #[pin]
        future: F,
        headers_and_values: Vec<(HeaderName, HeaderValue)>,
    }
}

impl<F, ResBody, E> Future for ResponseFuture<F>
where
    F: Future<Output = Result<Response<ResBody>, E>>,
{
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let mut res = ready!(this.future.poll(cx)?);

        for (header, value) in std::mem::take(this.headers_and_values) {
            res.headers_mut().insert(header, value);
        }

        Poll::Ready(Ok(res))
    }
}

#[cfg(test)]
mod tests {
    use tonic::service::Interceptor as _;

    use super::*;

    #[test]
    fn client_version_header_is_name_slash_version() {
        let mut interceptor = RerunVersionInterceptor::new_client(
            Some("rerun-py-dataloader".to_owned()),
            Some("1.2.3".to_owned()),
        );
        let req = interceptor.call(tonic::Request::new(())).unwrap();

        assert_eq!(
            req.metadata()
                .get(RERUN_HTTP_HEADER_CLIENT_VERSION)
                .and_then(|v| v.to_str().ok()),
            Some("rerun-py-dataloader/1.2.3")
        );
    }
}
