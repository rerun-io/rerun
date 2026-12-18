//! Lets a web viewer that the user opens subscribe to this server, see `viewer_open_web`.

use http::{HeaderName, HeaderValue};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use url::Url;

use re_protos::reverse_viewer_control::{LINK_ENDPOINT_PARAMETER, LINK_SECRET_KEY, Secret};

use crate::reverse_viewer_control::ReverseViewerControlHandler;

/// The response headers that a gRPC-web client in a browser needs to read.
const GRPC_WEB_EXPOSED_HEADERS: [HeaderName; 3] = [
    HeaderName::from_static("grpc-status"),
    HeaderName::from_static("grpc-message"),
    HeaderName::from_static("grpc-status-details-bin"),
];

/// Serves `ReverseViewerControlService` on a loopback port, for web viewers.
pub struct WebViewerListener {
    /// Serves the subscribed web viewer.
    pub handler: ReverseViewerControlHandler,

    /// Where web viewers call [`Self::handler`].
    pub endpoint: Url,

    /// Opens the hosted web viewer, and has it subscribe to [`Self::endpoint`].
    pub link: Url,
}

impl WebViewerListener {
    /// Serve on a free loopback port, until the process ends.
    pub async fn start() -> std::io::Result<Self> {
        let handler = ReverseViewerControlHandler::new();

        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let endpoint = Url::parse(&format!("http://{}", listener.local_addr()?))
            .map_err(std::io::Error::other)?;
        let link = link(&endpoint, handler.secret()).map_err(std::io::Error::other)?;

        // The web viewer runs on another origin, like `https://app.rerun.io`. The secret keeps out
        // the pages that should not control it, and CORS also keeps out the pages that are neither
        // the hosted web viewer nor served from this machine.
        let cors = CorsLayer::new()
            .allow_origin(AllowOrigin::predicate(|origin, _| {
                is_web_viewer_origin(origin)
            }))
            .allow_headers(Any)
            .allow_methods(Any)
            .expose_headers(GRPC_WEB_EXPOSED_HEADERS)
            .allow_private_network(true);
        let server = tonic::transport::Server::builder()
            .accept_http1(true) // gRPC-web
            .layer(cors)
            .layer(tonic_web::GrpcWebLayer::new())
            .add_service(handler.reverse_service())
            .serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener));
        re_log::info!("Serving ReverseViewerControlService for web viewers at {endpoint}");
        let served_at = endpoint.clone();
        tokio::spawn(async move {
            if let Err(err) = server.await {
                re_log::error!("Stopped serving ReverseViewerControlService at {served_at}: {err}");
            }
        });

        Ok(Self {
            handler,
            endpoint,
            link,
        })
    }
}

/// Whether a page from `origin` may be a web viewer: the hosted one, or one served from this
/// machine. The same origins as the Rerun Relay allows by default.
fn is_web_viewer_origin(origin: &HeaderValue) -> bool {
    let Some(url) = origin
        .to_str()
        .ok()
        .and_then(|origin| Url::parse(origin).ok())
    else {
        return false;
    };
    match url.host_str() {
        Some(host) => {
            ["localhost", "127.0.0.1", "[::1]", "rerun.com", "rerun.io"].contains(&host)
                || host.ends_with(".rerun.com")
                || host.ends_with(".rerun.io")
        }
        None => false,
    }
}

/// A link that opens the hosted web viewer, and has it subscribe to `endpoint` with `secret`.
///
/// The hosted web viewer is the one of this version, or the nightly one for a build between
/// releases.
fn link(endpoint: &Url, secret: &Secret) -> Result<Url, url::ParseError> {
    let version = re_build_info::CrateVersion::LOCAL;
    let version = if version.is_rc() || version.is_release() {
        version.to_string()
    } else {
        "nightly".to_owned()
    };
    let mut link = Url::parse(&format!("https://app.rerun.io/version/{version}/"))?;
    link.query_pairs_mut()
        .append_pair(LINK_ENDPOINT_PARAMETER, endpoint.as_str());
    link.set_fragment(Some(&format!("{LINK_SECRET_KEY}={secret}")));
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Send `request` to `endpoint` over HTTP/1.1, as a browser would, and read the whole
    /// response.
    async fn http1(endpoint: &Url, request: &str) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let addr = endpoint.socket_addrs(|| None).expect("an address")[0];
        let mut stream = tokio::net::TcpStream::connect(addr)
            .await
            .expect("listening");
        stream.write_all(request.as_bytes()).await.expect("sent");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.expect("a response");
        String::from_utf8_lossy(&response).to_lowercase()
    }

    #[tokio::test]
    async fn a_browser_on_app_rerun_io_may_call_over_grpc_web() {
        let listener = WebViewerListener::start().await.expect("listening");
        const PATH: &str =
            "/rerun.reverse_viewer_control.v1alpha1.ReverseViewerControlService/Subscribe";

        let preflight = |origin: &str| {
            format!(
                "OPTIONS {PATH} HTTP/1.1\r\nHost: localhost\r\nOrigin: {origin}\r\n\
                 Access-Control-Request-Method: POST\r\n\
                 Access-Control-Request-Headers: content-type,x-grpc-web,x-rerun-viewer-control-secret\r\n\
                 Access-Control-Request-Private-Network: true\r\nConnection: close\r\n\r\n"
            )
        };
        let response = http1(&listener.endpoint, &preflight("https://app.rerun.io")).await;
        assert!(response.starts_with("http/1.1 200"), "{response}");
        assert!(response.contains("access-control-allow-origin: https://app.rerun.io"));
        assert!(response.contains("access-control-allow-private-network: true"));
        let response = http1(&listener.endpoint, &preflight("https://example.com")).await;
        assert!(
            !response.contains("access-control-allow-origin"),
            "{response}"
        );

        // An empty `SubscribeRequest`, without the secret.
        let call = format!(
            "POST {PATH} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://app.rerun.io\r\n\
             Content-Type: application/grpc-web+proto\r\nX-Grpc-Web: 1\r\n\
             Content-Length: 5\r\nConnection: close\r\n\r\n\0\0\0\0\0"
        );
        let response = http1(&listener.endpoint, &call).await;
        assert!(response.contains("grpc-status: 16"), "{response}");
        assert!(
            response.contains("access-control-expose-headers"),
            "{response}"
        );
    }

    #[test]
    fn only_web_viewer_origins_are_allowed() {
        for domain in ["rerun.io", "rerun.com"] {
            for (host, allowed) in [
                (domain.to_owned(), true),
                (format!("app.{domain}"), true),
                (format!("evil{domain}"), false),
                (format!("{domain}.evil.com"), false),
            ] {
                let origin = HeaderValue::from_str(&format!("https://{host}")).unwrap();
                assert_eq!(is_web_viewer_origin(&origin), allowed, "{origin:?}");
            }
        }

        for (origin, allowed) in [
            ("http://localhost:9090", true),
            ("http://127.0.0.1:9090", true),
            ("http://[::1]:9090", true),
            ("http://[::2]:9090", false),
            ("https://example.com", false),
            ("null", false),
        ] {
            let origin = HeaderValue::from_static(origin);
            assert_eq!(is_web_viewer_origin(&origin), allowed, "{origin:?}");
        }
    }
}
