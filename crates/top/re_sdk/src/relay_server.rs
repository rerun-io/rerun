use std::net::SocketAddr;
use std::time::Duration;

use re_chunk::ChunkBatcherConfig;
use re_log_msg::LogMsg;
use re_relay_server::{IfPortInUse, ServerListener};

use crate::sink::SinkFlushError;

/// Failure to host a Rerun Relay.
#[derive(thiserror::Error, Debug)]
pub enum RelayServerSinkError {
    /// Invalid bind IP.
    #[error(transparent)]
    InvalidAddress(#[from] std::net::AddrParseError),

    /// Failure to listen on the address, e.g. because its port is already in use.
    #[error("Failed to listen: {err}. Address: {addr}")]
    Listen {
        /// The address we tried to listen on.
        addr: SocketAddr,

        /// Why we could not listen on it.
        err: std::io::Error,
    },
}

/// A [`crate::sink::LogSink`] that hosts a Rerun Relay.
///
/// The Rerun Relay is a gRPC server: SDKs and Viewers connect to it.
/// To connect as a client to an existing server, use [`crate::sink::GrpcSink`] instead.
///
/// All data sent through this sink is immediately redirected to the hosted server.
///
/// NOTE: When the `RelayServerSink` is dropped, it will shut down the Rerun Relay.
/// If this sink has been passed to a `RecordingStream`, dropping, or disconnecting
/// the `RecordingStream` will indirectly drop this sink and shut down the server.
pub struct RelayServerSink {
    uri: re_uri::RelayUri,

    /// Sender to send messages to the Rerun Relay.
    sender: re_log_channel::LogSender,

    /// The Rerun Relay thread.
    _server_handle: std::thread::JoinHandle<()>,

    /// Shuts down the Rerun Relay.
    server_shutdown_signal: re_relay_server::shutdown::Signal,
}

impl RelayServerSink {
    /// Hosts a Rerun Relay on `bind_ip:grpc_port`.
    ///
    /// Use `127.0.0.1` to accept connections only from this machine, or `0.0.0.0` to also accept them from other machines.
    ///
    /// A `grpc_port` of zero uses any free port.
    /// In that case, and with [`IfPortInUse::UseFreePort`],
    /// use [`Self::uri`] to find out which port the server uses.
    pub fn new(
        bind_ip: &str,
        grpc_port: u16,
        if_port_in_use: IfPortInUse,
        server_options: re_relay_server::ServerOptions,
    ) -> Result<Self, RelayServerSinkError> {
        let addr = SocketAddr::new(bind_ip.parse()?, grpc_port);
        let listener = ServerListener::bind(addr, if_port_in_use)
            .map_err(|err| RelayServerSinkError::Listen { addr, err })?;

        let (server_shutdown_signal, shutdown) = re_relay_server::shutdown::shutdown();

        let uri = re_uri::RelayUri::new(re_uri::Origin::from_scheme_and_socket_addr(
            re_uri::Scheme::RerunHttp,
            listener.connect_addr(),
        ));
        let (channel_tx, channel_rx) = re_log_channel::log_channel(re_log_channel::LogSource::Sdk);
        let server_handle = std::thread::Builder::new()
            .name("relay_server".to_owned())
            .spawn(move || {
                let mut builder = tokio::runtime::Builder::new_current_thread(); // relint: allow(tokio_runtime): the synchronous server thread owns this runtime
                builder.enable_all();
                let rt = builder.build().expect("failed to build tokio runtime");

                rt.block_on(re_relay_server::serve_from_channel(
                    listener,
                    server_options,
                    shutdown,
                    channel_rx,
                ));
            })
            .expect("failed to spawn thread for the Rerun Relay");

        Ok(Self {
            uri,
            sender: channel_tx,
            _server_handle: server_handle,
            server_shutdown_signal,
        })
    }

    /// What to connect the viewer to
    pub fn uri(&self) -> re_uri::RelayUri {
        self.uri.clone()
    }
}

impl crate::sink::LogSink for RelayServerSink {
    fn send(&self, msg: LogMsg) {
        if let Err(err) = self.sender.send(msg.into()) {
            re_log::error_once!("Failed to send log message to the Rerun Relay: {err}");
        }
    }

    #[inline]
    fn flush_blocking(&self, timeout: Duration) -> Result<(), SinkFlushError> {
        self.sender
            .flush_blocking(timeout)
            .map_err(|err| match err {
                re_log_channel::FlushError::Closed => {
                    SinkFlushError::failed("Rerun Relay thread shut down")
                }
                re_log_channel::FlushError::Timeout => SinkFlushError::Timeout,
            })
    }

    fn default_batcher_config(&self) -> ChunkBatcherConfig {
        // The Rerun Relay is typically used for live streams.
        ChunkBatcherConfig::LOW_LATENCY
    }
}

impl Drop for RelayServerSink {
    fn drop(&mut self) {
        if let Err(err) = self.sender.flush_blocking(Duration::MAX) {
            re_log::error!("Failed to flush the Rerun Relay queue: {err}");
        }
        self.server_shutdown_signal.stop();
    }
}
