use std::net::{IpAddr, Ipv4Addr};

use re_chunk::ChunkBatcherConfig;
use re_log_msg::LogMsg;
use re_web_viewer_server::{WebViewerServer, WebViewerServerError, WebViewerServerPort};

use crate::IfPortInUse;
use crate::log_sink::SinkFlushError;
use crate::relay_server::{RelayServerSink, RelayServerSinkError};

// ----------------------------------------------------------------------------

/// Failure to host a web viewer and/or Rerun server.
#[derive(thiserror::Error, Debug)]
pub enum WebViewerSinkError {
    /// Failure to host the Rerun Relay.
    #[error(transparent)]
    GrpcServer(#[from] RelayServerSinkError),

    /// Failure to host the web viewer.
    #[error(transparent)]
    WebViewerServer(#[from] WebViewerServerError),
}

/// A [`crate::sink::LogSink`] tied to a hosted Rerun web viewer. This internally stores two servers:
/// * A Rerun Relay to relay messages from the sink to any connected web viewers
/// * A [`WebViewerServer`] to serve the Wasm+HTML
struct WebViewerSink {
    open_browser: bool,

    /// Relays messages from the sink to any connected web viewers.
    grpc_server: RelayServerSink,

    /// The http server serving wasm & html.
    _webviewer_server: WebViewerServer,
}

impl WebViewerSink {
    /// Use `127.0.0.1` to accept connections only from this machine, or `0.0.0.0` to also accept them from other machines.
    pub fn new(
        open_browser: bool,
        bind_ip: IpAddr,
        web_port: WebViewerServerPort,
        assets_archive_path: Option<&std::path::Path>,
        grpc_port: u16,
        server_options: re_relay_server::ServerOptions,
    ) -> Result<Self, WebViewerSinkError> {
        let grpc_server =
            RelayServerSink::new(bind_ip, grpc_port, IfPortInUse::Fail, server_options)?;

        let webviewer_server = WebViewerConfig {
            bind_ip,
            web_port,
            if_port_in_use: IfPortInUse::Fail,
            connect_to: vec![grpc_server.uri().to_string()],
            force_wgpu_backend: None,
            video_decoder: None,
            open_browser,
            assets_archive_path: assets_archive_path.map(std::path::Path::to_path_buf),
        }
        .host_web_viewer()?;

        Ok(Self {
            open_browser,
            grpc_server,
            _webviewer_server: webviewer_server,
        })
    }
}

impl crate::sink::LogSink for WebViewerSink {
    fn send(&self, msg: LogMsg) {
        self.grpc_server.send(msg);
    }

    #[inline]
    fn flush_blocking(&self, timeout: std::time::Duration) -> Result<(), SinkFlushError> {
        self.grpc_server.flush_blocking(timeout)
    }

    fn default_batcher_config(&self) -> ChunkBatcherConfig {
        self.grpc_server.default_batcher_config()
    }
}

impl Drop for WebViewerSink {
    fn drop(&mut self) {
        if self.open_browser {
            // For small scripts that execute fast we run the risk of finishing
            // before the browser has a chance to connect.
            // Let's give it a little more time:
            re_log::info!("Sleeping a short while to give the browser time to connect…");
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

// ----------------------------------------------------------------------------

/// A graphics backend that the web viewer can run on.
#[cfg(feature = "web_viewer")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebGraphicsBackend {
    /// `WebGL` 2.
    WebGl,

    /// `WebGPU`.
    WebGpu,
}

#[cfg(feature = "web_viewer")]
impl std::fmt::Display for WebGraphicsBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::WebGl => "WebGL",
            Self::WebGpu => "WebGPU",
        })
    }
}

#[cfg(feature = "web_viewer")]
impl std::str::FromStr for WebGraphicsBackend {
    type Err = InvalidWebGraphicsBackend;

    /// Takes the names that the web viewer takes for these backends in its `renderer` URL parameter.
    fn from_str(backend: &str) -> Result<Self, Self::Err> {
        match backend.to_lowercase().as_str() {
            "webgl2" | "webgl" | "opengl" | "gles" | "gles3" | "gl" => Ok(Self::WebGl),
            "browserwebgpu" | "webgpu" => Ok(Self::WebGpu),
            _ => Err(InvalidWebGraphicsBackend(backend.to_owned())),
        }
    }
}

/// The text does not name a graphics backend that the web viewer can run on.
#[cfg(feature = "web_viewer")]
#[derive(thiserror::Error, Debug)]
#[error("{0:?} is not a renderer of the web viewer. Use `WebGL` or `WebGPU`.")]
pub struct InvalidWebGraphicsBackend(String);

/// Helper to spawn an instance of the [`WebViewerServer`] and configure a webviewer url.
#[cfg(feature = "web_viewer")]
pub struct WebViewerConfig {
    /// Ip to which the http server is bound.
    ///
    /// Defaults to `127.0.0.1`, which only accepts connections from this machine.
    pub bind_ip: IpAddr,

    /// The port to which the webviewer should bind.
    ///
    /// Defaults to [`WebViewerServerPort::AUTO`].
    pub web_port: WebViewerServerPort,

    /// What to do if [`Self::web_port`] is already in use.
    ///
    /// Defaults to [`IfPortInUse::Fail`].
    pub if_port_in_use: IfPortInUse,

    /// The urls to which any spawned webviewer should connect.
    ///
    /// This url is a redap uri or a hosted RRD file that we retrieve via the Rerun Relay.
    /// Only affects [`WebViewerServer::viewer_url`].
    pub connect_to: Vec<String>,

    /// If set, adjusts the browser url to force a specific backend.
    ///
    /// Only affects [`WebViewerServer::viewer_url`].
    pub force_wgpu_backend: Option<WebGraphicsBackend>,

    /// If set, adjusts the browser url to set the video decoder setting, either `auto`, `prefer_software`, or `prefer_hardware`.
    ///
    /// Only affects [`WebViewerServer::viewer_url`].
    pub video_decoder: Option<String>,

    /// If set to `true`, opens the default browser after hosting the webviewer.
    ///
    /// Defaults to `true`.
    pub open_browser: bool,

    /// If set, the web viewer assets are served from this zip archive,
    /// instead of the assets built into the binary.
    ///
    /// Defaults to `None`.
    pub assets_archive_path: Option<std::path::PathBuf>,
}

#[cfg(feature = "web_viewer")]
impl Default for WebViewerConfig {
    fn default() -> Self {
        Self {
            bind_ip: Ipv4Addr::LOCALHOST.into(),
            web_port: WebViewerServerPort::AUTO,
            if_port_in_use: IfPortInUse::Fail,
            connect_to: Vec::new(),
            force_wgpu_backend: None,
            video_decoder: None,
            open_browser: true,
            assets_archive_path: None,
        }
    }
}

#[cfg(feature = "web_viewer")]
impl WebViewerConfig {
    /// Helper to spawn an instance of the [`WebViewerServer`].
    /// This serves the HTTP+Wasm+JS files that make up the web-viewer.
    ///
    /// The server will immediately start listening for incoming connections
    /// and stop doing so when the returned [`WebViewerServer`] is dropped.
    ///
    /// Note: this does not include the Rerun Relay.
    pub fn host_web_viewer(self) -> Result<WebViewerServer, WebViewerServerError> {
        let Self {
            bind_ip,
            connect_to,
            web_port,
            if_port_in_use,
            force_wgpu_backend,
            video_decoder,
            open_browser,
            assets_archive_path,
        } = self;

        let mut web_server = WebViewerServer::with_archive(
            bind_ip,
            web_port,
            if_port_in_use,
            assets_archive_path.as_deref(),
        )?;

        for source_url in &connect_to {
            web_server.add_viewer_url_param("url", source_url);
        }
        if let Some(force_graphics) = force_wgpu_backend {
            web_server.add_viewer_url_param("renderer", &force_graphics.to_string());
        }
        if let Some(video_decoder) = &video_decoder {
            web_server.add_viewer_url_param("video_decoder", video_decoder);
        }

        let viewer_url = web_server.viewer_url();
        re_log::info!(
            "Hosting a web-viewer at {} - connect at {viewer_url}",
            web_server.bound_url()
        );
        if open_browser {
            webbrowser::open(viewer_url.as_str()).ok();
        }

        Ok(web_server)
    }
}

// ----------------------------------------------------------------------------

/// Serve log-data over gRPC and serve a Rerun web viewer over HTTP.
///
/// If the `open_browser` argument is `true`, your default browser
/// will be opened with a connected web-viewer.
///
/// If not, you can connect to this server using the `rerun` binary (`cargo install rerun-cli --locked`).
///
/// NOTE: you can not connect one `Session` to another.
///
/// This function returns immediately.
#[must_use = "the sink must be kept around to keep the servers running"]
pub fn new_sink(
    open_browser: bool,
    bind_ip: impl Into<IpAddr>,
    web_port: WebViewerServerPort,
    assets_archive_path: Option<&std::path::Path>,
    grpc_port: u16,
    server_options: re_relay_server::ServerOptions,
) -> Result<Box<dyn crate::sink::LogSink>, WebViewerSinkError> {
    Ok(Box::new(WebViewerSink::new(
        open_browser,
        bind_ip.into(),
        web_port,
        assets_archive_path,
        grpc_port,
        server_options,
    )?))
}

/// Serves the Rerun Web Viewer (HTML+JS+Wasm) over http.
///
/// The server will immediately start listening for incoming connections
/// and stop doing so when the returned [`WebViewerServer`] is dropped.
///
/// Note: this does NOT start a Rerun Relay.
/// To start a Rerun Relay, use [`crate::RecordingStreamBuilder::serve_relay`] and connect to it
/// by setting [`WebViewerConfig::connect_to`] to `rerun+http://localhost/relay`.
///
/// Note: this function just calls [`WebViewerConfig::host_web_viewer`] and is here only
/// for convenience, visibility, and for symmetry with our Python SDK.
pub fn serve_web_viewer(config: WebViewerConfig) -> Result<WebViewerServer, WebViewerServerError> {
    config.host_web_viewer()
}

#[cfg(all(test, feature = "web_viewer"))]
mod tests {
    use super::{WebGraphicsBackend, WebViewerConfig, WebViewerServerPort};

    #[test]
    fn viewer_url_has_the_port_of_the_server_and_what_to_connect_to() {
        let server = WebViewerConfig {
            web_port: WebViewerServerPort(0),
            connect_to: vec!["rerun+http://127.0.0.1:9876/relay".to_owned()],
            open_browser: false,
            ..Default::default()
        }
        .host_web_viewer()
        .unwrap();

        let server_url = server.server_url();
        assert_ne!(server_url.port(), Some(0));
        assert_eq!(
            server.viewer_url().as_str(),
            format!("{server_url}?url=rerun%2Bhttp%3A%2F%2F127.0.0.1%3A9876%2Frelay")
        );
    }

    #[test]
    fn web_graphics_backend_takes_the_names_of_the_url_parameter() {
        for (name, expected) in [
            ("WebGL", Some(WebGraphicsBackend::WebGl)),
            ("gles3", Some(WebGraphicsBackend::WebGl)),
            ("browserwebgpu", Some(WebGraphicsBackend::WebGpu)),
            ("webgl1", None),
            ("vulkan", None),
            ("", None),
        ] {
            assert_eq!(name.parse().ok(), expected, "{name:?}");
        }

        // The displayed name goes into the URL, so the web viewer must be able to read it back.
        for (backend, name) in [
            (WebGraphicsBackend::WebGl, "WebGL"),
            (WebGraphicsBackend::WebGpu, "WebGPU"),
        ] {
            assert_eq!(backend.to_string(), name);
            assert_eq!(name.parse().ok(), Some(backend));
        }
    }
}
