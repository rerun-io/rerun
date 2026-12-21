//! The Rerun Relay server: buffers log data from SDKs, and relays it to Viewers.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

pub mod shutdown;

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::ops::ControlFlow;
use std::pin::Pin;

use re_byte_size::{MemUsageNode, MemUsageTree, SizeBytes};
use re_log_channel::DataSourceMessage;
use re_log_encoding::ToApplication as _;
use re_log_msg::TableMsg;
use re_protos::common::v1alpha1::{
    DataframePart as DataframePartProto, StoreKind as StoreKindProto, TableId as TableIdProto,
};
use re_protos::log_msg::v1alpha1::LogMsg as LogMsgProto;
use re_protos::sdk_comms::v1alpha1::message_proxy_service_server::MessageProxyServiceServer;
use re_protos::sdk_comms::v1alpha1::message_relay_service_server::MessageRelayServiceServer;
use re_protos::sdk_comms::v1alpha1::{
    ReadMessagesRequest, ReadMessagesResponse, ReadTablesRequest, ReadTablesResponse,
    WriteMessagesRequest, WriteMessagesResponse, WriteTableRequest, WriteTableResponse,
    message_proxy_service_server, message_relay_service_server,
};
use re_quota_channel::{async_broadcast_channel, async_mpsc_channel};
use re_tcp::DualStackListener;
use std::task::{Context, Poll};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_stream::{Stream, StreamExt as _};
use tonic::server::NamedService as _;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::priority_stream::PriorityMerge;

mod priority_stream;

pub use re_memory::MemoryLimit;
pub use re_tcp::IfPortInUse;

/// Default port of the Rerun Relay.
pub const DEFAULT_SERVER_PORT: u16 = 9876;

pub const MAX_DECODING_MESSAGE_SIZE: usize = u32::MAX as usize;

/// The largest response we let `tonic` encode. Larger responses fail with an error.
///
/// `h2` refuses any write larger than 2³¹ − 1 bytes, and the stream then stalls forever.
/// `tonic` can put up to 32 KiB of earlier messages and a 5-byte header into the same write.
pub const MAX_ENCODING_MESSAGE_SIZE: usize = (1 << 31) - 1 - 64 * 1024;

/// Maximum number of messages in the input queue.
const CHANNEL_SIZE_MESSAGES: usize = 1024; // TODO(emilk): move into `ServerOptions` after the patch release.

/// Make sure we can handle a quick burst of messages without blocking,
/// even if the server has a [`ServerOptions::memory_limit`] of zero.
const CHANNEL_SIZE_BYTES: u64 = 128 * 1024 * 1024; // TODO(emilk): move into `ServerOptions` after the patch release.

/// Maximum number of bytes waiting to be handled by the event loop.
///
/// Small, so that we apply backpressure early.
const EVENT_QUEUE_SIZE_BYTES: u64 = 64 * 1024 * 1024; // 32 chunks at the batcher's default flush size of 2 MiB

/// How often the server sends HTTP/2 keepalive pings to idle clients.
const HTTP2_KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

/// How long the server waits for a keepalive ping response before
/// considering the connection dead and closing it.
const HTTP2_KEEPALIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Options for the Rerun Relay.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    /// When a client connect, should they be sent the oldest data first, or the newest?
    pub playback_behavior: PlaybackBehavior,

    /// Limit on how much history the server saves.
    ///
    /// It will start garbage collecting old data when we reach this.
    pub memory_limit: MemoryLimit, // TODO(emilk): rename `history_limit`

    /// Additional origin patterns allowed to make cross-origin requests to the server.
    ///
    /// By default, only `localhost`, `127.0.0.1`, `[::1]`, `rerun.com`, `rerun.io`, and their subdomains are allowed.
    /// Patterns are matched against the full `Origin` header value (e.g. `https://example.com:8080`),
    /// using glob-style matching where `*` matches any sequence of characters.
    ///
    /// Examples:
    /// - `"https://*.example.com"` — all subdomains on the default port (443)
    /// - `"https://example.com:8080"` — exact origin with a specific port
    /// - `"https://example.com:*"` — any port on example.com
    pub cors_allowed_origins: Vec<String>,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            playback_behavior: PlaybackBehavior::OldestFirst,
            memory_limit: MemoryLimit::from_bytes(1024 * 1024 * 1024), // Be very conservative by default
            cors_allowed_origins: Vec::new(),
        }
    }
}

/// What happens when a client connects to a gRPC server?
#[derive(Clone, Copy, Debug)]
pub enum PlaybackBehavior {
    /// Start playing back all the old data first,
    /// and only after start sending anything that happened since.
    OldestFirst,

    /// Prioritize the newest arriving messages,
    /// replaying the history later, starting with the newest.
    NewestFirst,
}

impl PlaybackBehavior {
    pub fn from_newest_first(newest_first: bool) -> Self {
        if newest_first {
            Self::NewestFirst
        } else {
            Self::OldestFirst
        }
    }
}

/// Wrapper with a nicer error message
#[derive(Debug)]
pub struct TonicStatusError(pub tonic::Status);

impl std::fmt::Display for TonicStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // NOTE: duplicated in `re_relay_client` and `re_redap_client`
        fmt_tonic_status(f, &self.0)
    }
}

fn fmt_tonic_status(f: &mut std::fmt::Formatter<'_>, status: &tonic::Status) -> std::fmt::Result {
    // The server message may come with details of its own, which must stay details:
    // the status code belongs on the summary.
    let mut error = re_error::StructuredError::parse(status.message());

    if error.summary.is_empty() {
        error.summary = "gRPC error".to_owned();
    }

    let code = status.code();
    if code != tonic::Code::Unknown {
        // The `Debug` name ("NotFound"), not tonic's long `Display` prose.
        error.summary = format!("{} ({code:?})", error.summary);
    }

    if !status.metadata().is_empty() {
        error.add_detail(format!("metadata: {:?}", status.metadata().as_ref()));
    }

    write!(f, "{error}")
}

impl From<tonic::Status> for TonicStatusError {
    fn from(value: tonic::Status) -> Self {
        Self(value)
    }
}

const DEFAULT_CORS_PATTERNS: &[&str] = &[
    "*://localhost",
    "*://localhost:*",
    "*://127.0.0.1",
    "*://127.0.0.1:*",
    "*://[::1]",
    "*://[::1]:*",
    "*://rerun.com",
    "*://rerun.com:*",
    "*://*.rerun.com",
    "*://*.rerun.com:*",
    "*://rerun.io",
    "*://rerun.io:*",
    "*://*.rerun.io",
    "*://*.rerun.io:*",
];

/// Returns true if the value of the `Origin` header is allowed by the given patterns.
fn is_origin_allowed(origin: &axum::http::HeaderValue, patterns: &[wildmatch::WildMatch]) -> bool {
    origin
        .to_str()
        .is_ok_and(|origin| patterns.iter().any(|pat| pat.matches(origin)))
}

/// Build a CORS layer that allows only localhost, 127.0.0.1, `[::1]`, rerun.com, rerun.io, and their subdomains,
/// and any additional user-specified origin patterns.
///
/// Patterns are matched against the full `Origin` header value,
/// using glob-style matching where `*` matches any sequence of characters.
pub fn cors_layer(extra_allowed_origins: &[String]) -> CorsLayer {
    let allowed_origin_patterns: Vec<wildmatch::WildMatch> = std::iter::chain(
        DEFAULT_CORS_PATTERNS.iter().copied(),
        extra_allowed_origins.iter().map(String::as_str),
    )
    .map(wildmatch::WildMatch::new)
    .collect();
    CorsLayer::very_permissive().allow_origin(AllowOrigin::predicate(
        move |origin, _request_parts| is_origin_allowed(origin, &allowed_origin_patterns),
    ))
}

/// Interceptor that rejects any request whose peer is not on the local machine.
#[derive(Clone, Copy, Default)]
pub struct LoopbackOnly;

impl tonic::service::Interceptor for LoopbackOnly {
    fn call(&mut self, request: tonic::Request<()>) -> tonic::Result<tonic::Request<()>> {
        if request
            .remote_addr()
            .is_some_and(|addr| addr.ip().is_loopback())
        {
            Ok(request)
        } else {
            Err(tonic::Status::permission_denied(
                "Only connections from the local machine are allowed",
            ))
        }
    }
}

/// HTTP counterpart of [`LoopbackOnly`], which reject requests whose peer is not on the local machine.
async fn loopback_only_http(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, axum::http::StatusCode> {
    let is_loopback = request
        .extensions()
        .get::<tonic::transport::server::TcpConnectInfo>()
        .and_then(tonic::transport::server::TcpConnectInfo::remote_addr)
        .is_some_and(|addr| addr.ip().is_loopback());
    if !is_loopback {
        return Err(axum::http::StatusCode::FORBIDDEN);
    }

    Ok(next.run(request).await)
}

/// Services to serve alongside the relay, each restricted to connections from the local machine.
///
/// Pass to [`spawn_with_services`]. Every added gRPC service is wrapped with
/// [`LoopbackOnly`].
#[derive(Default)]
pub struct LoopbackServices {
    builder: tonic::service::RoutesBuilder,
    http_routes: Vec<(String, axum::routing::MethodRouter)>,
    service_names: Vec<&'static str>,
}

impl LoopbackServices {
    /// Add a gRPC service that may only be reached from the local machine.
    pub fn add_service<S>(&mut self, svc: S) -> &mut Self
    where
        S: tonic::codegen::Service<
                tonic::codegen::http::Request<tonic::body::Body>,
                Response = tonic::codegen::http::Response<tonic::body::Body>,
                Error = std::convert::Infallible,
            > + tonic::server::NamedService
            + Clone
            + Send
            + Sync
            + 'static,
        S::Future: Send + 'static,
    {
        self.builder
            .add_service(tonic::service::interceptor::InterceptedService::new(
                svc,
                LoopbackOnly,
            ));
        self.service_names.push(S::NAME);
        self
    }

    /// Add an HTTP route that may only be reached from the local machine.
    pub fn add_http_route(
        &mut self,
        route: impl Into<String>,
        handler: axum::routing::MethodRouter,
    ) -> &mut Self {
        self.http_routes.push((route.into(), handler));
        self
    }
}

// TODO(jan): Refactor `serve`/`spawn` variants into a builder?

/// Starts a Rerun server using `listener`.
///
/// A Rerun server is an in-memory implementation of a Storage Node.
///
/// The returned future must be polled for the server to make progress.
///
/// Currently, the only RPCs supported by the server are `WriteMessages` and `ReadMessages`.
///
/// Clients send data to the server via `WriteMessages`. Any sent messages will be stored
/// in the server's message queue. Messages are only removed if the server hits its configured
/// memory limit.
///
/// Clients receive data from the server via `ReadMessages`. Upon establishing the stream,
/// the server sends all messages stored in its message queue, and subscribes the client
/// to the queue. Any messages sent to the server through `WriteMessages` will be proxied
/// to the open `ReadMessages` stream.
pub async fn serve(
    listener: ServerListener,
    options: ServerOptions,
    shutdown: shutdown::Shutdown,
) -> anyhow::Result<()> {
    let message_relay = MessageRelay::new(options);
    serve_impl(
        listener,
        message_relay,
        shutdown,
        LoopbackServices::default(),
    )
    .await
}

/// Owns the sockets that reserve a Rerun server's address.
pub struct ServerListener(DualStackListener);

/// A stream of connections accepted from a [`ServerListener`].
pub type IncomingConnections =
    Pin<Box<dyn Stream<Item = std::io::Result<tokio::net::TcpStream>> + Send>>;

impl ServerListener {
    /// Binds `addr` and retains ownership of the resulting socket.
    ///
    /// If the requested port is zero, [`Self::local_addr`] returns the OS-assigned port.
    ///
    /// With [`IfPortInUse::UseFreePort`], a port that is already in use is replaced
    /// by a free port on the same IP.
    pub fn bind(addr: SocketAddr, if_port_in_use: IfPortInUse) -> std::io::Result<Self> {
        DualStackListener::bind("gRPC server", addr, if_port_in_use).map(Self)
    }

    /// Returns the reserved address.
    pub fn local_addr(&self) -> SocketAddr {
        self.0.local_addr()
    }

    /// The address at which a client on this machine reaches the server.
    pub fn connect_addr(&self) -> SocketAddr {
        re_tcp::connect_addr(self.local_addr())
    }

    /// The source of the messages that a server on this listener forwards to a log channel.
    pub fn log_source(&self) -> re_log_channel::LogSource {
        re_log_channel::LogSource::MessageRelay(re_uri::RelayUri::new(
            re_uri::Origin::from_scheme_and_socket_addr(
                re_uri::Scheme::RerunHttp,
                self.local_addr(),
            ),
        ))
    }

    /// Tells the user where the server listens and how to connect a Viewer to it.
    pub fn connect_hint(&self) -> String {
        let connect_addr = self.connect_addr();
        format!(
            "Listening for gRPC connections on {self}. Connect by running `rerun --connect rerun+http://{connect_addr}/relay`"
        )
    }

    /// Returns streams of incoming connections from all reserved sockets.
    pub fn into_incoming(self) -> std::io::Result<IncomingConnections> {
        fn incoming(listener: std::net::TcpListener) -> std::io::Result<TcpIncoming> {
            listener.set_nonblocking(true)?;
            Ok(TcpIncoming::from(TcpListener::from_std(listener)?).with_nodelay(Some(true)))
        }

        let (listener, ipv4_fallback) = self.0.into_std();

        let incoming_primary = incoming(listener)?;
        let incoming: IncomingConnections = match ipv4_fallback {
            Some(fallback) => Box::pin(incoming_primary.merge(incoming(fallback)?)),
            None => Box::pin(incoming_primary),
        };
        Ok(incoming)
    }
}

impl std::fmt::Display for ServerListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The relay under its current service name, and under its deprecated old name.
///
/// Both serve the same buffer, so clients of either name see each other's messages.
fn relay_services(
    message_relay: MessageRelay,
) -> (
    MessageRelayServiceServer<MessageRelay>,
    MessageProxyServiceServer<MessageRelay>,
) {
    let message_relay = std::sync::Arc::new(message_relay);
    (
        MessageRelayServiceServer::from_arc(message_relay.clone())
            .max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
            .max_encoding_message_size(MAX_ENCODING_MESSAGE_SIZE),
        MessageProxyServiceServer::from_arc(message_relay)
            .max_decoding_message_size(MAX_DECODING_MESSAGE_SIZE)
            .max_encoding_message_size(MAX_ENCODING_MESSAGE_SIZE),
    )
}

async fn serve_impl(
    listener: ServerListener,
    message_relay: MessageRelay,
    shutdown: shutdown::Shutdown,
    extra_services: LoopbackServices,
) -> anyhow::Result<()> {
    let connect_hint = listener.connect_hint();
    // We decide elsewhere whether there should be a UI notification for this, but logging it is always useful.
    re_log::info!(gui_notification = false, "{connect_hint}");
    let incoming = listener.into_incoming()?;

    re_log::debug!(
        "Server memory limit set at {}",
        message_relay.options.memory_limit
    );

    let cors = cors_layer(&message_relay.options.cors_allowed_origins);
    let grpc_web = tonic_web::GrpcWebLayer::new();

    let LoopbackServices {
        mut builder,
        http_routes,
        mut service_names,
    } = extra_services;
    let (relay_service, proxy_service) = relay_services(message_relay);
    builder.add_service(relay_service);
    builder.add_service(proxy_service);
    service_names.push(MessageRelayServiceServer::<MessageRelay>::NAME);
    service_names.push(MessageProxyServiceServer::<MessageRelay>::NAME);
    let mut routes = re_protos::reflection::with_reflection(builder.routes(), service_names)?;
    for (route, handler) in http_routes {
        let router = std::mem::take(routes.axum_router_mut()).route(
            &route,
            handler.layer(axum::middleware::from_fn(loopback_only_http)),
        );
        *routes.axum_router_mut() = router;
    }

    Server::builder()
        .accept_http1(true) // Support `grpc-web` clients
        // Ping clients so silently dropped connections (no TCP RST, e.g. cable pull
        // or dead NAT entry) are detected and torn down instead of lingering forever:
        .http2_keepalive_interval(Some(HTTP2_KEEPALIVE_INTERVAL))
        .http2_keepalive_timeout(Some(HTTP2_KEEPALIVE_TIMEOUT))
        .layer(cors) // Allow CORS requests from web clients
        .layer(grpc_web) // Support `grpc-web` clients
        .add_routes(routes)
        .serve_with_incoming_shutdown(incoming, shutdown.wait())
        .await?;

    Ok(())
}

fn spawn_server(
    listener: ServerListener,
    message_relay: MessageRelay,
    shutdown: shutdown::Shutdown,
    extra_services: LoopbackServices,
) {
    tokio::spawn(async move {
        if let Err(err) = serve_impl(listener, message_relay, shutdown, extra_services).await {
            re_log::error!("Rerun Relay crashed: {err}");
        }
    });
}

/// Encodes `msg` for gRPC, and sends the pieces to the relay.
///
/// Breaks once the relay has shut down.
fn forward_log_msg(
    event_tx: &async_mpsc_channel::Sender<Event>,
    msg: &re_log_msg::LogMsg,
) -> ControlFlow<()> {
    match re_log_encoding::to_grpc_transport(msg, re_log_encoding::rrd::Compression::LZ4) {
        Ok(msgs) => {
            for msg in msgs {
                let event = Event::Message(LogOrTableMsgProto::LogMsg(msg));
                if event_tx.blocking_send(event).is_err() {
                    return ControlFlow::Break(());
                }
            }
        }
        Err(err) => re_log::error!("failed to encode message: {err}"),
    }
    ControlFlow::Continue(())
}

/// Starts a Rerun server using `listener`.
///
/// The returned future must be polled for the server to make progress.
///
/// This function additionally accepts a smart channel, through which messages
/// can be sent to the server directly. It is similar to creating a client
/// and sending messages through `WriteMessages`, but without the overhead
/// of a localhost connection.
///
/// See [`serve`] for more information about what a Rerun server is.
pub async fn serve_from_channel(
    listener: ServerListener,
    options: ServerOptions,
    shutdown: shutdown::Shutdown,
    channel_rx: re_log_channel::LogReceiver,
) {
    let message_relay = MessageRelay::new(options);
    let event_tx = message_relay.event_tx.clone();

    tokio::task::spawn_blocking(move || {
        use re_log_channel::SmartMessagePayload;

        loop {
            let msg = if let Ok(msg) = channel_rx.recv() {
                match msg.payload {
                    SmartMessagePayload::Msg(msg) => msg,
                    SmartMessagePayload::Flush { on_flush_done } => {
                        on_flush_done(); // we don't buffer
                        continue;
                    }
                    SmartMessagePayload::Quit(err) => {
                        if let Some(err) = err {
                            re_log::debug!("smart channel sender quit: {err}");
                        } else {
                            re_log::debug!("smart channel sender quit");
                        }
                        break;
                    }
                }
            } else {
                re_log::debug!("smart channel sender closed, closing receiver");
                break;
            };

            match msg {
                DataSourceMessage::LogMsg(msg) => {
                    if forward_log_msg(&event_tx, &msg).is_break() {
                        re_log::debug!("shut down, closing sender");
                        break;
                    }
                }
                unsupported => {
                    re_log::error_once!(
                        "Not implemented: re_relay_server support for {}",
                        unsupported.variant_name()
                    );
                }
            }
        }
    });

    if let Err(err) = serve_impl(
        listener,
        message_relay,
        shutdown,
        LoopbackServices::default(),
    )
    .await
    {
        re_log::error!("Rerun Relay crashed: {err}");
    }
}

/// Starts a Rerun server using `listener`.
///
/// This function additionally accepts a [`re_log_channel::LogReceiverSet`], from which the
/// server will read all messages. It is similar to creating a client
/// and sending messages through `WriteMessages`, but without the overhead
/// of a localhost connection.
///
/// See [`serve`] for more information about what a Rerun server is.
pub fn spawn_from_rx_set(
    listener: ServerListener,
    options: ServerOptions,
    shutdown: shutdown::Shutdown,
    rxs: re_log_channel::LogReceiverSet,
) -> MessageRelayHandle {
    let message_relay = MessageRelay::new(options);
    let handle = message_relay.handle();
    let event_tx = handle.event_tx.clone();

    spawn_server(
        listener,
        message_relay,
        shutdown,
        LoopbackServices::default(),
    );

    tokio::task::spawn_blocking(move || {
        use re_log_channel::SmartMessagePayload;

        loop {
            let msg = if let Ok(msg) = rxs.recv() {
                match msg.payload {
                    SmartMessagePayload::Msg(msg) => msg,
                    SmartMessagePayload::Flush { on_flush_done } => {
                        on_flush_done(); // we don't buffer
                        continue;
                    }
                    SmartMessagePayload::Quit(err) => {
                        if let Some(err) = err {
                            re_log::debug!("smart channel sender quit: {err}");
                        } else {
                            re_log::debug!("smart channel sender quit");
                        }
                        if rxs.is_empty() {
                            // We won't ever receive more data:
                            break;
                        }
                        continue;
                    }
                }
            } else {
                if rxs.is_empty() {
                    // We won't ever receive more data:
                    break;
                }
                continue;
            };

            match msg {
                DataSourceMessage::LogMsg(msg) => {
                    if forward_log_msg(&event_tx, &msg).is_break() {
                        re_log::debug!("shut down, closing sender");
                        break;
                    }
                }
                unsupported => {
                    re_log::error_once!(
                        "Rerun Relay cannot forward {}",
                        unsupported.variant_name()
                    );
                }
            }
        }
    });

    handle
}

/// Starts a Rerun server using `listener`.
///
/// This function additionally creates a smart channel, and returns its receiving end.
/// Any messages received by the server are sent through the channel. This is similar
/// to creating a client and calling `ReadMessages`, but without the overhead of a
/// localhost connection.
///
/// The server is spawned as a task on a `tokio` runtime. This function panics if the
/// runtime is not available.
///
/// See [`serve`] for more information about what a Rerun server is.
pub fn spawn_with_recv(
    listener: ServerListener,
    options: ServerOptions,
    shutdown: shutdown::Shutdown,
) -> (re_log_channel::LogReceiver, MessageRelayHandle) {
    let (channel_log_tx, channel_log_rx) = re_log_channel::log_channel(listener.log_source());
    let handle = spawn_with_services(
        listener,
        options,
        shutdown,
        LoopbackServices::default(),
        channel_log_tx,
    );
    (channel_log_rx, handle)
}

/// Like [`spawn_with_recv`], but sends to `channel_log_tx`, and also serves `loopback_services`
/// on the same port.
///
/// Those services are restricted to connections from the local machine (see
/// [`LoopbackServices`]). The relay remains reachable according to the bound address.
///
/// Create `channel_log_tx` with the source [`ServerListener::log_source`], so the viewer knows
/// where the data came from (e.g. to close it by URL).
pub fn spawn_with_services(
    listener: ServerListener,
    options: ServerOptions,
    shutdown: shutdown::Shutdown,
    loopback_services: LoopbackServices,
    channel_log_tx: re_log_channel::LogSender,
) -> MessageRelayHandle {
    let (message_relay, mut broadcast_log_rx) = MessageRelay::new_with_recv(options);
    let handle = message_relay.handle();

    spawn_server(listener, message_relay, shutdown, loopback_services);

    tokio::spawn(async move {
        let mut app_id_cache = re_log_encoding::CachingApplicationIdInjector::default();

        loop {
            let msg: anyhow::Result<DataSourceMessage> = match broadcast_log_rx.recv().await {
                Ok(inner) => match inner {
                    LogOrTableMsgProto::LogMsg(msg) => match msg.msg {
                        Some(mut msg) => {
                            msg.unshare_payload();
                            msg.to_application((&mut app_id_cache, None))
                                .map(DataSourceMessage::LogMsg)
                                .map_err(|err| err.into())
                        }
                        None => Err(re_protos::missing_field!(
                            re_protos::log_msg::v1alpha1::LogMsg,
                            "msg"
                        )
                        .into()),
                    },

                    LogOrTableMsgProto::Table(msg) => match msg.data.try_into() {
                        Ok(data) => Ok(DataSourceMessage::TableMsg(TableMsg {
                            id: msg.id.into(),
                            data,
                        })),
                        Err(err) => {
                            re_log::error!("Dropping LogMsg::Table due to failed decode: {err}");
                            continue;
                        }
                    },
                },

                Err(async_broadcast_channel::RecvError::Closed) => {
                    re_log::debug!("Rerun Relay shut down, closing receiver");
                    channel_log_tx.quit(None).ok();
                    break;
                }
            };
            match msg {
                Ok(mut log_msg) => {
                    // Insert the timestamp metadata into the Arrow message for accurate e2e latency measurements.
                    // Note that this function is only called by the viewer
                    // (that's what the message-receiver is connected to).
                    log_msg.track_latency(re_sorbet::LatencyLocation::IPCDecode);

                    if channel_log_tx.send(log_msg).is_err() {
                        re_log::debug!("Rerun Relay smart channel receiver closed, closing sender");
                        break;
                    }
                }
                Err(err) => {
                    re_log::error!("dropping LogMsg due to failed decode: {err}");
                }
            }
        }
    });

    handle
}

enum Event {
    /// New client connected, requesting full history and subscribing to new messages.
    NewClient(
        oneshot::Sender<(
            Vec<LogOrTableMsgProto>,
            async_broadcast_channel::Receiver<LogOrTableMsgProto>,
        )>,
    ),

    /// A client sent a message.
    Message(LogOrTableMsgProto),

    /// Request that the event loop refresh the cached `MemUsageTree` snapshot.
    ///
    /// The result is written to the shared `MemorySnapshot` held by every
    /// [`MessageRelayHandle`]; the requester reads it from there.
    CaptureMemory,
}

impl re_byte_size::SizeBytes for Event {
    fn heap_size_bytes(&self) -> u64 {
        match self {
            Self::NewClient(_) | Self::CaptureMemory => 0,
            Self::Message(msg) => msg.heap_size_bytes(),
        }
    }
}

#[derive(Clone, re_byte_size::SizeBytes)]
struct TableMsgProto {
    id: TableIdProto,
    data: DataframePartProto,
}
// -----------------------------------------------------------------------------------

#[derive(Clone, re_byte_size::SizeBytes)]
enum LogOrTableMsgProto {
    LogMsg(LogMsgProto),
    Table(TableMsgProto),
}

impl From<LogMsgProto> for LogOrTableMsgProto {
    fn from(value: LogMsgProto) -> Self {
        Self::LogMsg(value)
    }
}

impl From<TableMsgProto> for LogOrTableMsgProto {
    fn from(value: TableMsgProto) -> Self {
        Self::Table(value)
    }
}

// -----------------------------------------------------------------------------------

#[derive(Default)]
struct MsgQueue {
    /// Messages stored in order of arrival, and garbage collected if the server hits the memory limit.
    queue: VecDeque<LogOrTableMsgProto>,

    /// Total size of [`Self::queue`] in bytes.
    size_bytes: u64,
}

impl MsgQueue {
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &LogOrTableMsgProto> {
        self.queue.iter()
    }

    pub fn push_back(&mut self, msg: LogOrTableMsgProto) {
        self.size_bytes += msg.total_size_bytes();
        self.queue.push_back(msg);
    }

    pub fn pop_front(&mut self) -> Option<LogOrTableMsgProto> {
        if let Some(msg) = self.queue.pop_front() {
            self.size_bytes -= msg.total_size_bytes();
            Some(msg)
        } else {
            None
        }
    }
}

// -----------------------------------------------------------------------------------

/// Contains all messages received so far,
/// minus some that are garbage collected when needed.
#[derive(Default)]
struct MessageBuffer {
    /// Normal data messages.
    ///
    /// First to be garbage collected if we run into the memory limit.
    disposable: MsgQueue,

    /// "Static" (non-temporal) data messages.
    ///
    /// Our chunk-store already keeps static messages forever,
    /// and it makes sense: you usually log them once,
    /// and then expect them to stay around.
    ///
    /// We keep the static messages for as long as we can, but if [`Self::disposable`]
    /// is empty and we're still over our memory budget, we start throwing
    /// away the oldest messages from here too.
    /// This is because some users use static logging for camera images,
    /// which adds up very quickly.
    ///
    /// Ideally we would keep exactly one static message per entity/component stream
    /// (like the `ChunkStore` does), but we'll save that for:
    /// TODO(#5531): replace this with `ChunkStore`
    static_: MsgQueue,

    /// These are never garbage collected.
    persistent: MsgQueue,
}

impl MessageBuffer {
    fn size_bytes(&self) -> u64 {
        let Self {
            disposable,
            static_,
            persistent,
        } = self;
        disposable.size_bytes + static_.size_bytes + persistent.size_bytes
    }

    fn all(&self, playback_behavior: PlaybackBehavior) -> Vec<LogOrTableMsgProto> {
        re_tracing::profile_function!();

        let Self {
            disposable,
            static_,
            persistent,
        } = self;

        // Note: we ALWAYS send the persistent and static data before the disposable,
        // regardless of PlaybackBehavior!

        match playback_behavior {
            PlaybackBehavior::OldestFirst => {
                itertools::chain!(persistent.iter(), static_.iter(), disposable.iter())
                    .cloned()
                    .collect()
            }
            PlaybackBehavior::NewestFirst => itertools::chain!(
                persistent.iter(),
                static_.iter().rev(),
                disposable.iter().rev()
            )
            .cloned()
            .collect(),
        }
    }

    fn add_msg(&mut self, msg: LogOrTableMsgProto) {
        match msg {
            LogOrTableMsgProto::LogMsg(msg) => self.add_log_msg(msg),
            LogOrTableMsgProto::Table(msg) => {
                self.disposable.push_back(msg.into());
            }
        }
    }

    fn add_log_msg(&mut self, msg: LogMsgProto) {
        let Some(inner) = &msg.msg else {
            re_log::error!(
                "{}",
                re_protos::missing_field!(re_protos::log_msg::v1alpha1::LogMsg, "msg")
            );
            return;
        };

        // We put store info, blueprint data, and blueprint activation commands
        // in a separate queue that does *not* get garbage collected.
        use re_protos::log_msg::v1alpha1::log_msg::Msg;
        match inner {
            // Store info, blueprint activation commands
            Msg::SetStoreInfo(..) | Msg::BlueprintActivationCommand(..) => {
                self.persistent.push_back(msg.into());
            }

            Msg::ArrowMsg(inner) => {
                let is_blueprint = inner
                    .store_id
                    .as_ref()
                    .is_some_and(|id| id.kind() == StoreKindProto::Blueprint);

                if is_blueprint {
                    // Persist blueprint messages forever.
                    self.persistent.push_back(msg.into());
                } else if inner.is_static == Some(true) {
                    self.static_.push_back(msg.into());
                } else {
                    // Recording data
                    self.disposable.push_back(msg.into());
                }
            }
        }
    }

    pub fn gc(&mut self, max_bytes: u64) {
        if self.size_bytes() <= max_bytes {
            // We're not using too much memory.
            return;
        }

        re_tracing::profile_scope!("Drop messages");
        re_log::info_once!(
            "Exceeded Rerun Relay memory limit ({}). Dropping the oldest log messages. Clients connecting after this will not see the full history.",
            re_format::format_bytes(max_bytes as _)
        );

        let start_size = self.size_bytes();
        let mut messages_dropped = 0;

        while self.disposable.pop_front().is_some() {
            messages_dropped += 1;
            if self.size_bytes() < max_bytes {
                break;
            }
        }

        if max_bytes < self.size_bytes() {
            re_log::info_once!(
                "Exceeded Rerun Relay memory limit ({}). Dropping old *static* log messages as well. Clients connecting after this will no longer see the complete set of static data.",
                re_format::format_bytes(max_bytes as _)
            );
            while self.static_.pop_front().is_some() {
                messages_dropped += 1;
                if self.size_bytes() < max_bytes {
                    break;
                }
            }
        }

        let bytes_dropped = start_size - self.size_bytes();

        re_log::trace!(
            "Dropped {} bytes in {messages_dropped} message(s)",
            re_format::format_bytes(bytes_dropped as _)
        );

        if max_bytes < self.size_bytes() {
            re_log::warn_once!(
                "The gRPC server is using more memory than the given memory limit ({}), despite having garbage-collected all non-persistent messages.",
                re_format::format_bytes(max_bytes as _)
            );
        }
    }
}

// -----------------------------------------------------------------------------------

/// A wrapper that converts an `async_broadcast_channel::Receiver` into a `Stream`.
///
/// This uses `async_stream` internally to bridge the async recv method to Stream.
/// The stream yields the inner value (unwrapped from `Tracked`).
struct BackPressureReceiverStream<T: Clone + SizeBytes + Send + Sync + 'static> {
    inner: Pin<Box<dyn Stream<Item = Result<T, async_broadcast_channel::RecvError>> + Send>>,
}

impl<T: Clone + SizeBytes + Send + Sync + 'static> BackPressureReceiverStream<T> {
    fn new(mut receiver: async_broadcast_channel::Receiver<T>) -> Self {
        let stream = async_stream::stream! {
            while let Ok(value) = receiver.recv().await {
                yield Ok(value);
            }
        };
        Self {
            inner: Box::pin(stream),
        }
    }
}

impl<T: Clone + SizeBytes + Send + Sync + 'static> Stream for BackPressureReceiverStream<T> {
    type Item = Result<T, async_broadcast_channel::RecvError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

// -----------------------------------------------------------------------------------

/// Main event loop for the server, which runs in its own task.
///
/// Handles message history, and broadcasts messages to clients.
/// Shared cell that holds the latest memory snapshot the event loop has produced.
///
/// Written by `EventLoop` when it handles [`Event::CaptureMemory`], read by
/// [`MessageRelayHandle::capture_memory`]. `None` until the loop has produced
/// at least one snapshot.
type MemorySnapshot = std::sync::Arc<parking_lot::Mutex<Option<MemUsageTree>>>;

struct EventLoop {
    options: ServerOptions,

    /// New log messages are broadcast to all clients.
    /// Uses a back-pressure channel that blocks senders when the byte limit is exceeded.
    broadcast_log_tx: async_broadcast_channel::Sender<LogOrTableMsgProto>,

    /// Channel for incoming events.
    event_rx: async_mpsc_channel::Receiver<Event>,

    /// All messages received so far, minus those that have been garbage collected.
    history: MessageBuffer,

    /// Latest memory snapshot, refreshed on `Event::CaptureMemory`.
    memory_snapshot: MemorySnapshot,
}

impl EventLoop {
    fn new(
        options: ServerOptions,
        event_rx: async_mpsc_channel::Receiver<Event>,
        broadcast_log_tx: async_broadcast_channel::Sender<LogOrTableMsgProto>,
        memory_snapshot: MemorySnapshot,
    ) -> Self {
        Self {
            options,
            broadcast_log_tx,
            event_rx,
            history: Default::default(),
            memory_snapshot,
        }
    }

    async fn run_in_place(mut self) {
        loop {
            let Some(event) = self.event_rx.recv().await else {
                break;
            };

            match event {
                Event::NewClient(channel) => {
                    channel
                        .send((
                            self.history.all(self.options.playback_behavior),
                            self.broadcast_log_tx.subscribe(),
                        ))
                        .ok();
                }
                Event::Message(msg) => self.handle_msg(msg).await,
                Event::CaptureMemory => {
                    *self.memory_snapshot.lock() = Some(self.capture_mem_usage_tree());
                }
            }
        }
    }

    /// Snapshot the relay's history and broadcast queue sizes as a `MemUsageTree`.
    ///
    /// Cheap: reads the already-maintained `MsgQueue::size_bytes` counters and the
    /// broadcast channel's atomic byte counter — no traversal.
    fn capture_mem_usage_tree(&self) -> MemUsageTree {
        MemUsageTree::Node(
            MemUsageNode::new()
                .with_child("disposable", self.history.disposable.size_bytes)
                .with_child("static", self.history.static_.size_bytes)
                .with_child("persistent", self.history.persistent.size_bytes)
                .with_child("broadcast", self.broadcast_log_tx.bytes_in_flight()),
        )
    }

    async fn handle_msg(&mut self, msg: LogOrTableMsgProto) {
        // This will block if the broadcast channel is full, applying back-pressure
        self.broadcast_log_tx.send_async(msg.clone()).await.ok();

        if !self.is_history_enabled() {
            // no need to gc or maintain history
            return;
        }

        self.gc_if_using_too_much_ram();

        self.history.add_msg(msg);
    }

    fn is_history_enabled(&self) -> bool {
        self.options.memory_limit != MemoryLimit::ZERO
    }

    fn gc_if_using_too_much_ram(&mut self) {
        if self.options.memory_limit.is_limited() {
            self.history.gc(self.options.memory_limit.as_bytes());
        }
    }
}

/// A cloneable handle to a running [`MessageRelay`].
///
/// Used to read the relay's most recent memory snapshot from outside the tokio
/// runtime (e.g. from the viewer's UI thread).
#[derive(Clone)]
pub struct MessageRelayHandle {
    event_tx: async_mpsc_channel::Sender<Event>,
    memory_snapshot: MemorySnapshot,
}

impl MessageRelayHandle {
    /// Return the latest recent memory snapshot the relay has produced.
    pub fn capture_memory(&self) -> Option<MemUsageTree> {
        let res = self.event_tx.try_send(Event::CaptureMemory);

        match res {
            Err(async_mpsc_channel::TrySendError::Full(_)) | Ok(()) => {
                Some(self.memory_snapshot.lock().clone().unwrap_or_default())
            }
            Err(async_mpsc_channel::TrySendError::Disconnected(_)) => None,
        }
    }
}

pub struct MessageRelay {
    options: ServerOptions,
    _queue_task_handle: tokio::task::JoinHandle<()>,
    event_tx: async_mpsc_channel::Sender<Event>,
    memory_snapshot: MemorySnapshot,
}

impl MessageRelay {
    pub fn new(options: ServerOptions) -> Self {
        Self::new_with_recv(options).0
    }

    fn new_with_recv(
        options: ServerOptions,
    ) -> (Self, async_broadcast_channel::Receiver<LogOrTableMsgProto>) {
        let (broadcast_log_tx, broadcast_log_rx) = async_broadcast_channel::channel(
            "re_relay_server broadcast",
            CHANNEL_SIZE_MESSAGES,
            CHANNEL_SIZE_BYTES,
        );

        let (event_tx, event_rx) =
            async_mpsc_channel::channel("re_relay_server events", EVENT_QUEUE_SIZE_BYTES);

        let memory_snapshot: MemorySnapshot = Default::default();

        let task_handle = tokio::spawn({
            let options = options.clone();
            let memory_snapshot = memory_snapshot.clone();
            async move {
                EventLoop::new(options, event_rx, broadcast_log_tx, memory_snapshot)
                    .run_in_place()
                    .await;
            }
        });

        (
            Self {
                options,
                _queue_task_handle: task_handle,
                event_tx,
                memory_snapshot,
            },
            broadcast_log_rx,
        )
    }

    pub fn handle(&self) -> MessageRelayHandle {
        MessageRelayHandle {
            event_tx: self.event_tx.clone(),
            memory_snapshot: self.memory_snapshot.clone(),
        }
    }

    async fn push_message(&self, message: impl Into<LogOrTableMsgProto>) {
        let message = message.into();
        self.event_tx.send(Event::Message(message)).await.ok();
    }

    async fn new_client_message_stream(&self) -> ReadMsgStream {
        let (sender, receiver) = oneshot::channel();
        if let Err(err) = self.event_tx.send(Event::NewClient(sender)).await {
            re_log::error!("Error accepting new client: {err}");
            return Box::pin(tokio_stream::empty());
        }
        let (history, msg_channel) = match receiver.await {
            Ok(v) => v,
            Err(err) => {
                re_log::error!("Error accepting new client: {err}");
                return Box::pin(tokio_stream::empty());
            }
        };

        let history = tokio_stream::iter(
            history
                .into_iter()
                .map(ReadLogOrTableMsgResponse::from)
                .map(Ok),
        );

        // Convert our backpressure receiver into a Stream
        let channel = BackPressureReceiverStream::new(msg_channel).map(|result| {
            result.map(ReadLogOrTableMsgResponse::from).map_err(|err| {
                re_log::error!("Error reading message from broadcast channel: {err}");
                tonic::Status::internal(format!("internal channel error: {err}"))
            })
        });

        match self.options.playback_behavior {
            PlaybackBehavior::OldestFirst => Box::pin(history.chain(channel)), // relint: allow(zip_chain_method): Stream::chain
            PlaybackBehavior::NewestFirst => Box::pin(PriorityMerge::new(channel, history)),
        }
    }

    async fn new_client_log_stream(&self) -> ReadLogStream {
        Box::pin(
            self.new_client_message_stream()
                .await
                .filter_map(|msg| match msg {
                    Ok(ReadLogOrTableMsgResponse::LogMsg(msg)) => Some(Ok(msg)),
                    Ok(ReadLogOrTableMsgResponse::TableMsg(_)) => {
                        re_log::warn_once!("A log stream got a TableMsg");
                        None
                    }
                    Err(err) => Some(Err(err)),
                }),
        )
    }

    async fn new_client_table_stream(&self) -> ReadTablesStream {
        Box::pin(
            self.new_client_message_stream()
                .await
                .filter_map(|msg| match msg {
                    Ok(ReadLogOrTableMsgResponse::LogMsg(_)) => {
                        re_log::warn_once!("A table stream got a LogMsg");
                        None
                    }
                    Ok(ReadLogOrTableMsgResponse::TableMsg(msg)) => Some(Ok(msg)),
                    Err(err) => Some(Err(err)),
                }),
        )
    }
}

enum ReadLogOrTableMsgResponse {
    LogMsg(ReadMessagesResponse),
    TableMsg(ReadTablesResponse),
}

impl From<LogOrTableMsgProto> for ReadLogOrTableMsgResponse {
    fn from(proto: LogOrTableMsgProto) -> Self {
        match proto {
            LogOrTableMsgProto::LogMsg(log_msg) => Self::LogMsg(ReadMessagesResponse {
                log_msg: Some(log_msg),
            }),
            LogOrTableMsgProto::Table(table_msg) => Self::TableMsg(ReadTablesResponse {
                id: Some(table_msg.id),
                data: Some(table_msg.data),
            }),
        }
    }
}

type ReadLogStream = Pin<Box<dyn Stream<Item = tonic::Result<ReadMessagesResponse>> + Send>>;
type ReadTablesStream = Pin<Box<dyn Stream<Item = tonic::Result<ReadTablesResponse>> + Send>>;

type ReadMsgStream = Pin<Box<dyn Stream<Item = tonic::Result<ReadLogOrTableMsgResponse>> + Send>>;

#[tonic::async_trait]
impl message_relay_service_server::MessageRelayService for MessageRelay {
    async fn write_messages(
        &self,
        request: tonic::Request<tonic::Streaming<WriteMessagesRequest>>,
    ) -> tonic::Result<tonic::Response<WriteMessagesResponse>> {
        let mut stream = request.into_inner();
        loop {
            match stream.message().await {
                Ok(Some(WriteMessagesRequest {
                    log_msg: Some(log_msg),
                })) => {
                    if log_msg.msg.is_some() {
                        self.push_message(log_msg).await;
                    } else {
                        // Reject at ingress, so that live and replayed streams see the same messages.
                        return Err(tonic::Status::invalid_argument(
                            "missing `msg` in `log_msg` in `WriteMessagesRequest`",
                        ));
                    }
                }

                Ok(Some(WriteMessagesRequest { log_msg: None })) => {
                    return Err(tonic::Status::invalid_argument(
                        "missing `log_msg` in `WriteMessagesRequest`",
                    ));
                }

                Ok(None) => {
                    // Connection was closed
                    break;
                }

                Err(err) => {
                    let err = TonicStatusError(err);
                    re_log::error!("Error while receiving messages: {err}");
                    return Err(err.0);
                }
            }
        }

        Ok(tonic::Response::new(WriteMessagesResponse {}))
    }

    type ReadMessagesStream = ReadLogStream;

    async fn read_messages(
        &self,
        _: tonic::Request<ReadMessagesRequest>,
    ) -> tonic::Result<tonic::Response<Self::ReadMessagesStream>> {
        Ok(tonic::Response::new(self.new_client_log_stream().await))
    }

    type ReadTablesStream = ReadTablesStream;

    async fn write_table(
        &self,
        request: tonic::Request<WriteTableRequest>,
    ) -> tonic::Result<tonic::Response<WriteTableResponse>> {
        let WriteTableRequest { id, data } = request.into_inner();

        let Some(id) = id else {
            return Err(tonic::Status::invalid_argument(
                "missing `id` in `WriteTableRequest`",
            ));
        };
        let Some(data) = data else {
            return Err(tonic::Status::invalid_argument(
                "missing `data` in `WriteTableRequest`",
            ));
        };

        self.push_message(TableMsgProto { id, data }).await;

        Ok(tonic::Response::new(WriteTableResponse {}))
    }

    async fn read_tables(
        &self,
        _: tonic::Request<ReadTablesRequest>,
    ) -> tonic::Result<tonic::Response<Self::ReadTablesStream>> {
        Ok(tonic::Response::new(self.new_client_table_stream().await))
    }
}

// TODO(RR-6696): remove once no supported client calls the old service name.
#[tonic::async_trait]
impl message_proxy_service_server::MessageProxyService for MessageRelay {
    async fn write_messages(
        &self,
        request: tonic::Request<tonic::Streaming<WriteMessagesRequest>>,
    ) -> tonic::Result<tonic::Response<WriteMessagesResponse>> {
        message_relay_service_server::MessageRelayService::write_messages(self, request).await
    }

    type ReadMessagesStream = ReadLogStream;

    async fn read_messages(
        &self,
        request: tonic::Request<ReadMessagesRequest>,
    ) -> tonic::Result<tonic::Response<Self::ReadMessagesStream>> {
        message_relay_service_server::MessageRelayService::read_messages(self, request).await
    }

    type ReadTablesStream = ReadTablesStream;

    async fn write_table(
        &self,
        request: tonic::Request<WriteTableRequest>,
    ) -> tonic::Result<tonic::Response<WriteTableResponse>> {
        message_relay_service_server::MessageRelayService::write_table(self, request).await
    }

    async fn read_tables(
        &self,
        request: tonic::Request<ReadTablesRequest>,
    ) -> tonic::Result<tonic::Response<Self::ReadTablesStream>> {
        message_relay_service_server::MessageRelayService::read_tables(self, request).await
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::sync::Arc;
    use std::time::Duration;

    use itertools::{Itertools as _, chain};
    use re_chunk::RowId;
    use re_log_encoding::ToTransport as _;
    use re_log_encoding::rrd::Compression;
    use re_log_msg::{LogMsg, SetStoreInfo, StoreInfo, StoreSource};
    use re_log_types::{StoreId, StoreKind};
    use re_protos::sdk_comms::v1alpha1::message_proxy_service_client::MessageProxyServiceClient;
    use re_protos::sdk_comms::v1alpha1::message_relay_service_client::MessageRelayServiceClient;
    use similar_asserts::assert_eq;
    use tokio_util::sync::CancellationToken;
    use tonic::transport::{Channel, Endpoint};

    use super::*;

    #[test]
    fn loopback_only_rejects_non_loopback_peers() {
        use tonic::service::Interceptor as _;
        use tonic::transport::server::TcpConnectInfo;

        fn request_from(remote_addr: Option<SocketAddr>) -> tonic::Request<()> {
            let mut request = tonic::Request::new(());
            if let Some(remote_addr) = remote_addr {
                request.extensions_mut().insert(TcpConnectInfo {
                    local_addr: None,
                    remote_addr: Some(remote_addr),
                });
            }
            request
        }

        let mut interceptor = LoopbackOnly;

        assert!(
            interceptor
                .call(request_from(Some("127.0.0.1:5000".parse().unwrap())))
                .is_ok()
        );
        assert!(
            interceptor
                .call(request_from(Some("[::1]:5000".parse().unwrap())))
                .is_ok()
        );

        assert_eq!(
            interceptor
                .call(request_from(Some("10.0.0.1:5000".parse().unwrap())))
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
        assert_eq!(
            interceptor.call(request_from(None)).unwrap_err().code(),
            tonic::Code::PermissionDenied
        );
    }

    #[derive(Clone)]
    struct Completion(Arc<CancellationToken>);

    impl Drop for Completion {
        fn drop(&mut self) {
            self.finish();
        }
    }

    impl Completion {
        fn new() -> Self {
            Self(Arc::new(CancellationToken::new()))
        }

        fn finish(&self) {
            self.0.cancel();
        }

        async fn wait(&self) {
            self.0.cancelled().await;
        }
    }

    fn set_store_info_msg(store_id: &StoreId) -> LogMsg {
        LogMsg::SetStoreInfo(SetStoreInfo {
            row_id: *RowId::new(),
            info: StoreInfo::new(store_id.clone(), StoreSource::RustSdk),
        })
    }

    /// Generates `n` log messages wrapped in a `SetStoreInfo` at the start and `BlueprintActivationCommand` at the end,
    /// to exercise message ordering.
    fn fake_log_stream_blueprint(store_id: &StoreId, n: usize) -> Vec<LogMsg> {
        let mut messages = Vec::new();
        messages.push(set_store_info_msg(store_id));
        for _ in 0..n {
            messages.push(LogMsg::ArrowMsg(
                store_id.clone(),
                re_chunk::Chunk::builder("test_entity")
                    .with_archetype(
                        re_chunk::RowId::new(),
                        re_log_types::TimePoint::STATIC.with(
                            re_log_types::Timeline::new_sequence("blueprint"),
                            re_log_types::TimeInt::from_millis(re_log_types::NonMinI64::MIN),
                        ),
                        &re_sdk_types::blueprint::archetypes::Background::new(
                            re_sdk_types::blueprint::components::BackgroundKind::SolidColor,
                        )
                        .with_color([255, 0, 0]),
                    )
                    .build()
                    .unwrap()
                    .to_arrow_msg()
                    .unwrap(),
            ));
        }
        messages.push(LogMsg::BlueprintActivationCommand(
            re_log_msg::BlueprintActivationCommand {
                blueprint_id: store_id.clone(),
                make_active: true,
                make_default: true,
            },
        ));

        messages
    }

    #[derive(Clone, Copy)]
    enum Temporalness {
        Static,
        Temporal,
    }

    fn fake_log_stream_recording(n: usize) -> Vec<LogMsg> {
        let store_id = StoreId::random(StoreKind::Recording, "test_app");

        chain!(
            [set_store_info_msg(&store_id)],
            generate_log_messages(&store_id, n, Temporalness::Temporal)
        )
        .collect()
    }

    fn generate_log_messages(
        store_id: &StoreId,
        n: usize,
        temporalness: Temporalness,
    ) -> Vec<LogMsg> {
        let mut messages = Vec::new();
        for _ in 0..n {
            let timepoint = match temporalness {
                Temporalness::Static => re_log_types::TimePoint::STATIC,
                Temporalness::Temporal => re_log_types::TimePoint::STATIC.with(
                    re_log_types::Timeline::new_sequence("log_time"),
                    re_log_types::TimeInt::from_millis(re_log_types::NonMinI64::MIN),
                ),
            };

            messages.push(LogMsg::ArrowMsg(
                store_id.clone(),
                re_chunk::Chunk::builder("test_entity")
                    .with_archetype(
                        re_chunk::RowId::new(),
                        timepoint,
                        &re_sdk_types::archetypes::Points2D::new([
                            (0.0, 0.0),
                            (1.0, 1.0),
                            (2.0, 2.0),
                        ]),
                    )
                    .build()
                    .unwrap()
                    .to_arrow_msg()
                    .unwrap(),
            ));
        }
        messages
    }

    async fn setup() -> (Completion, SocketAddr) {
        setup_opt(ServerOptions {
            playback_behavior: PlaybackBehavior::OldestFirst,
            memory_limit: MemoryLimit::UNLIMITED,
            cors_allowed_origins: vec![],
        })
        .await
    }

    async fn setup_with_memory_limit(memory_limit: MemoryLimit) -> (Completion, SocketAddr) {
        setup_opt(ServerOptions {
            playback_behavior: PlaybackBehavior::OldestFirst,
            memory_limit,
            cors_allowed_origins: vec![],
        })
        .await
    }

    async fn setup_opt(options: ServerOptions) -> (Completion, SocketAddr) {
        let completion = Completion::new();

        let tcp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp_listener.local_addr().unwrap();
        let (relay_service, proxy_service) =
            super::relay_services(super::MessageRelay::new(options));

        tokio::spawn({
            let completion = completion.clone();
            async move {
                tonic::transport::Server::builder()
                    // NOTE: This NODELAY very likely does nothing because of the call to
                    // `serve_with_incoming_shutdown` below, but we better be on the defensive here so
                    // we don't get surprised when things inevitably change.
                    .tcp_nodelay(true)
                    .accept_http1(true)
                    .http2_adaptive_window(Some(true)) // Optimize for throughput
                    .add_service(relay_service)
                    .add_service(proxy_service)
                    .serve_with_incoming_shutdown(
                        TcpIncoming::from(tcp_listener).with_nodelay(Some(true)),
                        completion.wait(),
                    )
                    .await
                    .unwrap();
            }
        });

        (completion, addr)
    }

    async fn connect(addr: SocketAddr) -> Channel {
        Endpoint::from_shared(format!("http://{addr}"))
            .unwrap()
            .connect()
            .await
            .unwrap()
    }

    async fn make_client(addr: SocketAddr) -> MessageRelayServiceClient<Channel> {
        MessageRelayServiceClient::new(connect(addr).await)
            .max_decoding_message_size(crate::MAX_DECODING_MESSAGE_SIZE)
    }

    fn write_requests(messages: Vec<LogMsg>) -> impl Stream<Item = WriteMessagesRequest> {
        tokio_stream::iter(
            messages
                .into_iter()
                .map(|msg| msg.to_transport(Compression::Off).unwrap())
                .map(|msg| WriteMessagesRequest {
                    log_msg: Some(msg.into()),
                }),
        )
    }

    async fn write_messages(
        client: &mut MessageRelayServiceClient<Channel>,
        messages: Vec<LogMsg>,
    ) {
        client
            .write_messages(write_requests(messages))
            .await
            .unwrap();
    }

    async fn read_log_stream(
        log_stream: &mut tonic::Response<tonic::Streaming<ReadMessagesResponse>>,
        n: usize,
    ) -> Vec<LogMsg> {
        let mut app_id_cache = re_log_encoding::CachingApplicationIdInjector::default();

        let mut stream_ref = log_stream.get_mut().map(|result| {
            let msg = result.unwrap().log_msg.unwrap().msg.unwrap();
            msg.to_application((&mut app_id_cache, None)).unwrap()
        });

        let mut messages = Vec::new();
        for _ in 0..n {
            messages.push(stream_ref.next().await.unwrap());
        }
        messages
    }

    #[tokio::test]
    async fn pubsub_basic() {
        let (completion, addr) = setup().await;
        let mut client = make_client(addr).await; // We use the same client for both producing and consuming

        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 3);

        // start reading
        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();

        write_messages(&mut client, messages.clone()).await;

        // the messages should be echoed to us
        let actual = read_log_stream(&mut log_stream, messages.len()).await;

        assert_eq!(messages, actual);

        // While `SetStoreInfo` is sent first in `fake_log_stream`,
        // we can observe that it's also received first,
        // even though it is actually stored out of order in `persistent_message_queue`.
        assert_matches!(messages[0], LogMsg::SetStoreInfo(..));
        assert_matches!(actual[0], LogMsg::SetStoreInfo(..));

        completion.finish();
    }

    #[tokio::test]
    async fn deprecated_service_name_shares_the_buffer() {
        let (completion, addr) = setup().await;
        let mut client = make_client(addr).await;
        let mut deprecated_client = MessageProxyServiceClient::new(connect(addr).await);

        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 3);

        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();
        let mut deprecated_log_stream = deprecated_client
            .read_messages(ReadMessagesRequest {})
            .await
            .unwrap();
        deprecated_client
            .write_messages(write_requests(messages.clone()))
            .await
            .unwrap();

        assert_eq!(
            messages,
            read_log_stream(&mut log_stream, messages.len()).await
        );
        assert_eq!(
            messages,
            read_log_stream(&mut deprecated_log_stream, messages.len()).await
        );

        completion.finish();
    }

    #[tokio::test]
    async fn pubsub_history() {
        let (completion, addr) = setup().await;
        let mut client = make_client(addr).await; // We use the same client for both producing and consuming
        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 3);

        // don't read anything yet - these messages should be sent to us as part of history when we call `read_messages` later

        write_messages(&mut client, messages.clone()).await;

        // Start reading now - we should receive full history at this point:
        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();

        let actual = read_log_stream(&mut log_stream, messages.len()).await;
        assert_eq!(messages, actual);

        completion.finish();
    }

    #[tokio::test]
    async fn one_producer_many_consumers() {
        let (completion, addr) = setup().await;
        let mut producer = make_client(addr).await; // We use separate clients for producing and consuming
        let mut consumers = vec![make_client(addr).await, make_client(addr).await];
        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 3);

        // Initialize multiple read streams:
        let mut log_streams = vec![];
        for consumer in &mut consumers {
            log_streams.push(
                consumer
                    .read_messages(ReadMessagesRequest {})
                    .await
                    .unwrap(),
            );
        }

        write_messages(&mut producer, messages.clone()).await;

        // Each consumer should've received them:
        for log_stream in &mut log_streams {
            let actual = read_log_stream(log_stream, messages.len()).await;
            assert_eq!(messages, actual);
        }

        completion.finish();
    }

    #[tokio::test]
    async fn many_producers_many_consumers() {
        let (completion, addr) = setup().await;
        let mut producers = vec![make_client(addr).await, make_client(addr).await];
        let mut consumers = vec![make_client(addr).await, make_client(addr).await];
        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 3);

        // Initialize multiple read streams:
        let mut log_streams = vec![];
        for consumer in &mut consumers {
            log_streams.push(
                consumer
                    .read_messages(ReadMessagesRequest {})
                    .await
                    .unwrap(),
            );
        }

        // Write a few messages using each producer:
        for producer in &mut producers {
            write_messages(producer, messages.clone()).await;
        }

        let expected = [messages.clone(), messages.clone()].concat();

        // Each consumer should've received one set of messages from each producer.
        // Note that in this test we also guarantee the order of messages across producers,
        // due to the `write_messages` calls being sequential.

        for log_stream in &mut log_streams {
            let actual = read_log_stream(log_stream, expected.len()).await;
            assert_eq!(actual, expected);
        }

        completion.finish();
    }

    #[tokio::test]
    async fn memory_limit_drops_messages() {
        // Use an absurdly low memory limit to force all messages to be dropped immediately from history
        let (completion, addr) = setup_with_memory_limit(MemoryLimit::from_bytes(1)).await;
        let mut client = make_client(addr).await;
        let messages = fake_log_stream_recording(3);

        write_messages(&mut client, messages.clone()).await;

        // Start reading
        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();
        let mut actual = vec![];
        loop {
            let timeout_stream = log_stream.get_mut().timeout(Duration::from_millis(100));
            tokio::pin!(timeout_stream);
            let timeout_result = timeout_stream.try_next().await;
            let mut app_id_cache = re_log_encoding::CachingApplicationIdInjector::default();
            match timeout_result {
                Ok(Some(value)) => {
                    let msg = value.unwrap().log_msg.unwrap().msg.unwrap();
                    actual.push(msg.to_application((&mut app_id_cache, None)).unwrap());
                }

                // Stream closed | Timed out
                Ok(None) | Err(_) => break,
            }
        }

        // The GC runs _before_ a message is stored, so we should see the persistent message, and the last message sent.
        assert_eq!(actual.len(), 2);
        assert_eq!(&actual[0], &messages[0]);
        assert_eq!(&actual[1], messages.last().unwrap());

        completion.finish();
    }

    #[tokio::test]
    async fn memory_limit_does_not_drop_blueprint() {
        // Use an absurdly low memory limit to force all messages to be dropped immediately from history
        let (completion, addr) = setup_with_memory_limit(MemoryLimit::from_bytes(1)).await;
        let mut client = make_client(addr).await;
        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 3);

        // Write some messages
        write_messages(&mut client, messages.clone()).await;

        // Start reading
        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();
        let mut actual = vec![];
        loop {
            let timeout_stream = log_stream.get_mut().timeout(Duration::from_millis(100));
            tokio::pin!(timeout_stream);
            let timeout_result = timeout_stream.try_next().await;
            let mut app_id_cache = re_log_encoding::CachingApplicationIdInjector::default();
            match timeout_result {
                Ok(Some(value)) => {
                    let msg = value.unwrap().log_msg.unwrap().msg.unwrap();
                    actual.push(msg.to_application((&mut app_id_cache, None)).unwrap());
                }

                // Stream closed | Timed out
                Ok(None) | Err(_) => break,
            }
        }

        // The stream in this case only contains SetStoreInfo, ArrowMsg with StoreKind::Blueprint,
        // and BlueprintActivationCommand. None of these things should be GC'd:
        assert_eq!(messages, actual);

        completion.finish();
    }

    #[tokio::test]
    async fn memory_limit_does_not_interrupt_stream() {
        let memory_limits = [
            0, // Will actually disable the message buffer and GC logic. Good to test that!
            1, // An absurdly low memory limit to force all messages to be dropped immediately from history
        ];

        for memory_limit in memory_limits {
            let (completion, addr) =
                setup_with_memory_limit(MemoryLimit::from_bytes(memory_limit)).await;
            let mut client = make_client(addr).await; // We use the same client for both producing and consuming
            let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
            let messages = fake_log_stream_blueprint(&blueprint_id, 3);

            // Start reading
            let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();

            write_messages(&mut client, messages.clone()).await;

            // The messages should be echoed to us, even though none of them will be stored in history
            let actual = read_log_stream(&mut log_stream, messages.len()).await;
            assert_eq!(messages, actual);

            completion.finish();
        }
    }

    #[tokio::test]
    async fn static_data_is_returned_first() {
        let (completion, addr) = setup_with_memory_limit(MemoryLimit::UNLIMITED).await;
        let mut client = make_client(addr).await;

        let store_id = StoreId::random(StoreKind::Recording, "test_app");

        let set_store_info = vec![set_store_info_msg(&store_id)];
        let first_static = generate_log_messages(&store_id, 3, Temporalness::Static);
        let first_temporal = generate_log_messages(&store_id, 3, Temporalness::Temporal);
        let second_static = generate_log_messages(&store_id, 3, Temporalness::Static);

        write_messages(&mut client, set_store_info.clone()).await;
        write_messages(&mut client, first_static.clone()).await;
        write_messages(&mut client, first_temporal.clone()).await;
        write_messages(&mut client, second_static.clone()).await;

        // All static data should always come before temporal data:
        let expected =
            itertools::chain!(set_store_info, first_static, second_static, first_temporal)
                .collect_vec();

        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();
        let actual = read_log_stream(&mut log_stream, expected.len()).await;

        assert_eq!(actual, expected);

        completion.finish();
    }

    #[tokio::test]
    async fn playback_newest_first() {
        let (completion, addr) = setup_opt(ServerOptions {
            playback_behavior: PlaybackBehavior::NewestFirst, // this is what we want to test
            memory_limit: MemoryLimit::UNLIMITED,
            cors_allowed_origins: vec![],
        })
        .await;
        let mut client = make_client(addr).await;

        let application_id = "test_app";
        let store_id = StoreId::random(StoreKind::Recording, application_id);
        let blueprint_id = StoreId::random(StoreKind::Blueprint, application_id);

        let blueprints = fake_log_stream_blueprint(&blueprint_id, 3);
        let set_store_info = vec![set_store_info_msg(&store_id)];
        let first_statics = generate_log_messages(&store_id, 3, Temporalness::Static);
        let temporals = generate_log_messages(&store_id, 3, Temporalness::Temporal);
        let second_statics = generate_log_messages(&store_id, 3, Temporalness::Static);

        write_messages(&mut client, blueprints.clone()).await;
        write_messages(&mut client, set_store_info.clone()).await;
        write_messages(&mut client, first_statics.clone()).await;
        write_messages(&mut client, temporals.clone()).await;
        write_messages(&mut client, second_statics.clone()).await;

        // All static data should always come before temporal data:
        let expected = itertools::chain!(
            // `BlueprintActivationCommand` has to follow the blueprint data,
            // so it's crucial that these are not reversed, in contrast to the others:
            blueprints.into_iter(),
            set_store_info.into_iter().rev(),
            second_statics.into_iter().rev(),
            first_statics.into_iter().rev(),
            temporals.into_iter().rev()
        )
        .collect_vec();

        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();
        let actual = read_log_stream(&mut log_stream, expected.len()).await;

        assert_eq!(actual, expected);

        completion.finish();
    }

    #[tokio::test]
    async fn write_messages_half_close_returns_ok() {
        let (completion, addr) = setup().await;
        let mut client = make_client(addr).await;

        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 1);

        let requests = messages
            .into_iter()
            .map(|msg| WriteMessagesRequest {
                log_msg: Some(msg.to_transport(Compression::Off).unwrap().into()),
            })
            .collect_vec();

        // The client half-closing the stream after sending is the normal end of a write:
        let response = client.write_messages(tokio_stream::iter(requests)).await;
        assert!(response.is_ok());

        completion.finish();
    }

    #[tokio::test]
    async fn write_table_missing_fields_are_invalid_argument() {
        let (completion, addr) = setup().await;
        let mut client = make_client(addr).await;

        let status = client
            .write_table(WriteTableRequest {
                id: None,
                data: None,
            })
            .await
            .unwrap_err();
        assert_eq!(status.code(), tonic::Code::InvalidArgument);
        assert!(status.message().contains("`id`"));

        let status = client
            .write_table(WriteTableRequest {
                id: Some(TableIdProto {
                    id: "some_table".to_owned(),
                }),
                data: None,
            })
            .await
            .unwrap_err();
        assert_eq!(status.code(), tonic::Code::InvalidArgument);
        assert!(status.message().contains("`data`"));

        completion.finish();
    }

    #[tokio::test]
    async fn write_messages_rejects_log_msg_with_unset_oneof() {
        let (completion, addr) = setup().await;
        let mut client = make_client(addr).await;

        let blueprint_id = StoreId::random(StoreKind::Blueprint, "test_app");
        let messages = fake_log_stream_blueprint(&blueprint_id, 1);

        // Start reading before writing, so the malformed message would reach us if it were broadcast:
        let mut log_stream = client.read_messages(ReadMessagesRequest {}).await.unwrap();

        let valid = messages
            .clone()
            .into_iter()
            .map(|msg| WriteMessagesRequest {
                log_msg: Some(msg.to_transport(Compression::Off).unwrap().into()),
            });
        let malformed = WriteMessagesRequest {
            log_msg: Some(LogMsgProto { msg: None }),
        };
        let requests = chain!(valid, [malformed]).collect_vec();

        // A `log_msg` with an unset `msg` oneof is rejected at ingress:
        let status = client
            .write_messages(tokio_stream::iter(requests))
            .await
            .unwrap_err();
        assert_eq!(status.code(), tonic::Code::InvalidArgument);
        assert!(status.message().contains("`msg`"));

        // The valid messages preceding it should still be broadcast:
        let actual = read_log_stream(&mut log_stream, messages.len()).await;
        assert_eq!(messages, actual);

        completion.finish();
    }

    mod cors_tests {
        use super::super::{DEFAULT_CORS_PATTERNS, is_origin_allowed};

        fn check(origin: &'static str, extra: &[&str]) -> bool {
            let patterns: Vec<wildmatch::WildMatch> =
                std::iter::chain(DEFAULT_CORS_PATTERNS.iter().copied(), extra.iter().copied())
                    .map(wildmatch::WildMatch::new)
                    .collect();
            is_origin_allowed(&axum::http::HeaderValue::from_static(origin), &patterns)
        }

        #[test]
        fn non_utf8_origin_is_rejected() {
            let origin = axum::http::HeaderValue::from_bytes(b"\xff").unwrap();
            assert!(!is_origin_allowed(
                &origin,
                &[wildmatch::WildMatch::new("*")]
            ));
        }

        #[test]
        fn default_allowed_origins() {
            assert!(check("http://localhost", &[]));
            assert!(check("http://localhost:8080", &[]));
            assert!(check("https://127.0.0.1", &[]));
            assert!(check("https://127.0.0.1:9090", &[]));
            assert!(check("http://[::1]", &[]));
            assert!(check("http://[::1]:9090", &[]));
            assert!(check("https://rerun.com", &[]));
            assert!(check("https://rerun.com:443", &[]));
            assert!(check("https://app.rerun.com", &[]));
            assert!(check("https://app.rerun.com:443", &[]));
            assert!(check("https://rerun.io", &[]));
            assert!(check("https://rerun.io:443", &[]));
            assert!(check("https://app.rerun.io", &[]));
            assert!(check("https://app.rerun.io:443", &[]));
        }

        #[test]
        fn default_rejected_origins() {
            assert!(!check("https://evil.com", &[]));
            assert!(!check("https://notlocalhost.com", &[]));
            assert!(!check("https://localhost.evil.com", &[]));
            assert!(!check("http://[::2]:9090", &[]));
            assert!(!check("https://evilrerun.com", &[]));
            assert!(!check("https://rerun.com.evil.com", &[]));
            assert!(!check("https://evilrerun.io", &[]));
            assert!(!check("https://rerun.io.evil.com", &[]));
        }

        #[test]
        fn extra_patterns() {
            assert!(check("https://app.example.com", &["https://*.example.com"]));
            assert!(!check("https://evil.com", &["https://*.example.com"]));

            // `?` is a bit of a footgun, you might think this could work but it doesn't:
            assert!(check("https://example.com", &["http?://example.com"]));
            assert!(!check("http://example.com", &["http?://example.com"]));

            // Port wildcard
            assert!(check(
                "https://example.com:8080",
                &["https://example.com:*"]
            ));
        }

        #[test]
        fn edge_cases() {
            assert!(!check("", &[]));
            assert!(!check("localhost", &[]));
            assert!(!check("evil.com", &[]));
        }
    }
}
