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
        bind_ip: &str,
        web_port: WebViewerServerPort,
        assets_archive_path: Option<&std::path::Path>,
        grpc_port: u16,
        server_options: re_relay_server::ServerOptions,
    ) -> Result<Self, WebViewerSinkError> {
        let grpc_server =
            RelayServerSink::new(bind_ip, grpc_port, IfPortInUse::Fail, server_options)?;

        let webviewer_server = WebViewerConfig {
            bind_ip: bind_ip.parse().map_err(WebViewerServerError::from)?,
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
    /// Has no effect if [`Self::open_browser`] is false.
    pub connect_to: Vec<String>,

    /// If set, adjusts the browser url to force a specific backend, either `webgl` or `webgpu`.
    ///
    /// Has no effect if [`Self::open_browser`] is false.
    pub force_wgpu_backend: Option<String>,

    /// If set, adjusts the browser url to set the video decoder setting, either `auto`, `prefer_software`, or `prefer_hardware`.
    ///
    /// Has no effect if [`Self::open_browser`] is false.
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

        let web_server = WebViewerServer::with_archive(
            bind_ip,
            web_port,
            if_port_in_use,
            assets_archive_path.as_deref(),
        )?;
        let http_web_viewer_bound_url = web_server.bound_url();
        let http_web_viewer_url = web_server.server_url();

        let mut viewer_url = http_web_viewer_url;

        let mut first_arg = true;
        let mut append_argument = |arg| {
            let arg_delimiter = if first_arg {
                first_arg = false;
                "?"
            } else {
                "&"
            };
            viewer_url = format!("{viewer_url}{arg_delimiter}{arg}");
        };

        for source_url in connect_to {
            // TODO(jan): remove after we change from `rerun+http` to `rerun-http`
            let source_url = percent_encoding::utf8_percent_encode(
                &source_url,
                percent_encoding::NON_ALPHANUMERIC,
            );
            append_argument(format!("url={source_url}"));
        }
        if let Some(force_graphics) = force_wgpu_backend {
            append_argument(format!("renderer={force_graphics}"));
        }
        if let Some(video_decoder) = video_decoder {
            append_argument(format!("video_decoder={video_decoder}"));
        }

        re_log::info!(
            "Hosting a web-viewer at {http_web_viewer_bound_url} - connect at {viewer_url}"
        );
        if open_browser {
            webbrowser::open(&viewer_url).ok();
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
    bind_ip: &str,
    web_port: WebViewerServerPort,
    assets_archive_path: Option<&std::path::Path>,
    grpc_port: u16,
    server_options: re_relay_server::ServerOptions,
) -> Result<Box<dyn crate::sink::LogSink>, WebViewerSinkError> {
    Ok(Box::new(WebViewerSink::new(
        open_browser,
        bind_ip,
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
