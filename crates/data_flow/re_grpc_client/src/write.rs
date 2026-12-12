use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use re_chunk::external::crossbeam::atomic::AtomicCell;
use re_log_encoding::ToTransport as _;
use re_log_encoding::rrd::Compression;
use re_log_msg::LogMsg;
use re_protos::external::prost::Message as _;
use re_protos::sdk_comms::v1alpha1::WriteMessagesRequest;
use re_protos::sdk_comms::v1alpha1::message_proxy_service_client::MessageProxyServiceClient;
use re_quota_channel::async_mpsc_channel;
use re_uri::ProxyUri;
use tokio::runtime;
use tokio::sync::mpsc;
use tonic::transport::Endpoint;
use web_time::Instant;

use crate::TonicStatusError;

/// An error that can occur when flushing.
#[derive(Debug, thiserror::Error)]
pub enum GrpcFlushError {
    #[error("gRPC flush timed out after {num_sec:.0}s - not all messages were sent")]
    Timeout { num_sec: f32 },

    #[error("gRPC has been unable to connect for {duration_sec:.0}s, uri: {uri}")]
    FailedToConnect { uri: ProxyUri, duration_sec: f32 },

    #[error("gRPC connection gracefully disconnected, uri: {uri}")]
    GracefulDisconnect { uri: ProxyUri },

    #[error("{0}")]
    InternalError(String),

    #[error("gRPC connection severed: {err}, uri: {uri}")]
    ErrorDisconnect {
        uri: ProxyUri,
        err: ClientConnectionFailure,
    },
}

impl GrpcFlushError {
    pub fn from_status(uri: ProxyUri, status: ClientConnectionState) -> Self {
        match status {
            ClientConnectionState::Connecting { started } => Self::FailedToConnect {
                uri,
                duration_sec: started.elapsed().as_secs_f32(),
            },
            ClientConnectionState::Connected => Self::InternalError(
                "gRPC connection is open, but flush still failed. Probably a bug in the Rerun SDK"
                    .to_owned(),
            ),
            ClientConnectionState::Disconnected(Ok(())) => Self::GracefulDisconnect { uri },
            ClientConnectionState::Disconnected(Err(err)) => Self::ErrorDisconnect { uri, err },
        }
    }
}

#[derive(re_byte_size::SizeBytes)]
enum Cmd {
    LogMsg(LogMsg),
    Flush {
        #[size_bytes(ignore)]
        on_done: crossbeam::channel::Sender<()>,
    },
}

// `h2` refuses any write larger than the maximum HTTP/2 flow-control window
// (2³¹ − 1 bytes) with `PayloadTooBig`. set limit to it plus some margin (16 MiB, can be changed)
// for safety.
const MAX_SEND_MESSAGE_SIZE: usize = (1 << 31) - 1 - 16 * 1024 * 1024;

#[derive(Clone)]
pub struct Options {
    /// Requested compression for each message. The sink stores a message uncompressed when
    /// compressing it would not save enough, see [`Compression::LZ4`].
    pub compression: Compression,

    /// If we have not yet connected to the client, then
    /// do not block [`Client::flush_blocking`] for longer than this.
    ///
    /// We will still retry connecting for however long it takes.
    /// But blocking [`Client::flush_blocking`] forever when the
    /// server just isn't there is not a good idea.
    /// This also bounds the final connection attempt during shutdown.
    pub connect_timeout_on_flush: Duration,

    /// How many bytes of messages may wait to be sent before sending blocks.
    ///
    /// This is the in-memory size of the messages, before compression.
    /// A message larger than this is still sent, once the queue is empty.
    /// At most 4 GiB (less on 32-bit targets).
    ///
    /// This is separate from the batcher's own
    /// [`re_chunk::ChunkBatcherConfig::max_bytes_in_flight`], so the SDK can hold both at once.
    pub max_bytes_in_flight: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            compression: Compression::LZ4,
            connect_timeout_on_flush: Duration::from_secs(5),
            max_bytes_in_flight: 64 * 1024 * 1024, // 32 chunks at the batcher's default flush size of 2 MiB
        }
    }
}

/// Why a client was unintentionally disconnected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClientConnectionFailure {
    #[error("Invalid message proxy server endpoint")]
    InvalidEndpoint,

    #[error("Failed to encode message")]
    FailedToEncodeMessage,

    #[error("Message of {size} bytes exceeds the gRPC message size limit of {limit} bytes", limit = MAX_SEND_MESSAGE_SIZE)]
    MessageTooLarge { size: usize },

    #[error("Failed to send messages: {0}")]
    FailedToSendMessages(tonic::Code),
}

/// The connection state of a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientConnectionState {
    /// The client is connecting to the remote server.
    Connecting { started: Instant },

    /// The client is connected to the remote server.
    Connected,

    /// The client is disconnected from the remote server.
    ///
    /// No new connection attempts will be made.
    Disconnected(Result<(), ClientConnectionFailure>),
}

/// This is the gRPC client used for the SDK-side log-sink.
pub struct Client {
    uri: ProxyUri,
    options: Options,
    thread: Option<JoinHandle<()>>,

    /// This is the only command sender so dropping it closes the request stream after draining.
    cmd_tx: Option<async_mpsc_channel::Sender<Cmd>>,
    shutdown_tx: mpsc::Sender<()>,
    status: Arc<AtomicCell<ClientConnectionState>>,
}

impl Client {
    pub fn new(uri: ProxyUri, options: Options) -> Self {
        let (cmd_tx, cmd_rx) =
            async_mpsc_channel::channel("gRPC client commands", options.max_bytes_in_flight);
        let (shutdown_tx, shutdown_rx) = mpsc::channel(1);

        let status = Arc::new(AtomicCell::new(ClientConnectionState::Connecting {
            started: Instant::now(),
        }));
        let thread = {
            let uri = uri.clone();
            let status = status.clone();
            thread::Builder::new()
                .name("message_proxy_client".to_owned())
                .spawn(move || {
                    let mut runtime = runtime::Builder::new_current_thread(); // relint: allow(tokio_runtime): the synchronous client thread owns this runtime
                    runtime.enable_all();
                    runtime
                        .build()
                        .expect("Failed to build tokio runtime")
                        .block_on(message_proxy_client(
                            uri.clone(),
                            cmd_rx,
                            shutdown_rx,
                            options.compression,
                            options.connect_timeout_on_flush,
                            status,
                        ));
                })
                .expect("Failed to spawn message proxy client thread")
        };

        Self {
            uri,
            options,
            thread: Some(thread),
            cmd_tx: Some(cmd_tx),
            shutdown_tx,
            status,
        }
    }

    /// If still connecting, starts the final bounded connection attempt without waiting for the
    /// command queue.
    /// This has no effect after a connection is established.
    #[doc(hidden)]
    pub fn request_shutdown(&self) {
        self.shutdown_tx.try_send(()).ok();
    }

    /// Send a message asynchronously with backpressure.
    ///
    /// This will block (async) if the queue is full, see [`Options::max_bytes_in_flight`].
    ///
    /// # Panics
    ///
    /// Panics if polled outside of a tokio runtime with the time driver enabled.
    /// Use [`Self::send_blocking`] if there is no such runtime.
    pub async fn send_async(&self, msg: LogMsg) {
        if let Some(cmd_tx) = &self.cmd_tx {
            cmd_tx.send(Cmd::LogMsg(msg)).await.ok();
        } else {
            re_log::debug_panic!("Cannot send after gRPC client shutdown");
        }
    }

    /// Send a message with blocking backpressure.
    ///
    /// This will block the current thread if the queue is full, see [`Options::max_bytes_in_flight`].
    pub fn send_blocking(&self, msg: LogMsg) {
        self.send_cmd_blocking(Cmd::LogMsg(msg)).ok();
    }

    fn send_cmd_blocking(&self, cmd: Cmd) -> Result<(), ()> {
        re_tracing::profile_function!();

        let Some(cmd_tx) = &self.cmd_tx else {
            return Err(());
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            if handle.runtime_flavor() == runtime::RuntimeFlavor::MultiThread {
                tokio::task::block_in_place(|| cmd_tx.blocking_send(cmd).map_err(|_ignored_err| ()))
            } else {
                re_log::warn_once!(
                    "Single-threaded tokio runtime detected - please use a multi-threaded runtime for best performance with Rerun's gRPC client. Sending blocks the runtime while the send queue is full."
                );
                cmd_tx.blocking_send(cmd).map_err(|_ignored_err| ())
            }
        } else {
            cmd_tx.blocking_send(cmd).map_err(|_ignored_err| ())
        }
    }

    /// Whether the client is connected to a remote server.
    pub fn status(&self) -> ClientConnectionState {
        self.status.load()
    }

    /// Block until all messages are sent, or there is a failure.
    ///
    /// If the gRPC connection has not yet been established,
    /// this call will block for _at most_ [`Options::connect_timeout_on_flush`].
    /// This means this function will only block all the way to the given `timeout` argument
    /// IF there is some hope of progress being made - i.e. the connection open.
    ///
    /// If the gRPC connection was severed before all messages were sent,
    /// this function will return an error.
    ///
    /// If a timeout is provided, we will break when that timeout is received,
    /// returning an error.
    pub fn flush_blocking(&self, timeout: Duration) -> Result<(), GrpcFlushError> {
        re_tracing::profile_function!();

        let (flush_done_tx, flush_done_rx) = crossbeam::channel::bounded(1); // oneshot
        if self
            .send_cmd_blocking(Cmd::Flush {
                on_done: flush_done_tx,
            })
            .is_err()
        {
            return Err(GrpcFlushError::from_status(self.uri.clone(), self.status()));
        }

        let start = std::time::Instant::now();

        let very_slow = std::time::Duration::from_secs(10);
        let mut has_emitted_slow_warning = false;

        loop {
            // Check in if the connection status has changed every now and then.
            let interval = Duration::from_secs(1).min(timeout); // This could be better, but is good enough.
            match flush_done_rx.recv_timeout(interval) {
                Ok(()) => {
                    let elapsed = start.elapsed();
                    if has_emitted_slow_warning {
                        re_log::info!(
                            "gRPC flush completed in {:.1} seconds",
                            elapsed.as_secs_f32()
                        );
                    } else {
                        re_log::trace!(
                            "gRPC flush completed in {:.1} seconds",
                            elapsed.as_secs_f32()
                        );
                    }
                    return Ok(());
                }
                Err(crossbeam::channel::RecvTimeoutError::Timeout) => {
                    let elapsed = start.elapsed();

                    if timeout < elapsed {
                        return Err(GrpcFlushError::Timeout {
                            num_sec: elapsed.as_secs_f32(),
                        });
                    }

                    if !has_emitted_slow_warning && very_slow <= elapsed {
                        if timeout < Duration::from_secs(10_000) {
                            re_log::warn!(
                                "Flushing the gRPC stream has taken over {:.1}s seconds (timeout: {:.0}s); will keep waiting…",
                                elapsed.as_secs_f32(),
                                timeout.as_secs_f32(),
                            );
                        } else {
                            re_log::warn!(
                                "Flushing the gRPC stream has taken over {:.1}s seconds; will keep waiting…",
                                elapsed.as_secs_f32()
                            );
                        }
                        has_emitted_slow_warning = true;
                    }

                    match self.status() {
                        ClientConnectionState::Connecting { started } => {
                            // We check the time from when the connection initially started.
                            // This means the flush can return a failure quicker than its timeout.
                            // Otherwise a bad URL would always lead to a flush call blocking for `connect_timeout_on_flush`.
                            // That would also be fine 🤷
                            if self.options.connect_timeout_on_flush < started.elapsed() {
                                return Err(GrpcFlushError::FailedToConnect {
                                    uri: self.uri.clone(),
                                    duration_sec: started.elapsed().as_secs_f32(),
                                });
                            }
                        }
                        ClientConnectionState::Connected => {
                            // Keep waiting
                        }
                        ClientConnectionState::Disconnected(_) => {
                            return Err(GrpcFlushError::from_status(
                                self.uri.clone(),
                                self.status(),
                            ));
                        }
                    }
                }
                Err(crossbeam::channel::RecvTimeoutError::Disconnected) => {
                    return Err(GrpcFlushError::from_status(self.uri.clone(), self.status()));
                }
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        re_log::debug!("Shutting down message proxy client");

        self.request_shutdown();

        // Closing the sole sender drains queued commands and then ends the request stream.
        drop(self.cmd_tx.take());

        // Wait for the shutdown
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }

        re_log::debug!("Message proxy client has shut down");
    }
}

async fn message_proxy_client(
    uri: ProxyUri,
    mut cmd_rx: async_mpsc_channel::Receiver<Cmd>,
    mut shutdown_rx: mpsc::Receiver<()>,
    compression: Compression,
    connect_timeout_on_flush: Duration,
    status: Arc<AtomicCell<ClientConnectionState>>,
) {
    re_tls::install_default_crypto_provider();

    let endpoint = match Endpoint::from_shared(uri.origin.as_url()) {
        Ok(endpoint) => endpoint,
        Err(err) => {
            status.store(ClientConnectionState::Disconnected(Err(
                ClientConnectionFailure::InvalidEndpoint,
            )));
            re_log::error!("Invalid message proxy server endpoint: {err}");
            return;
        }
    };

    // Connect to the endpoint, retrying failures indefinitely.
    let connect = async {
        let mut last_connect_failure_log_time: Option<Instant> = None;
        // Retry quickly at first, then back off to avoid polling continuously.
        let mut backoff =
            re_backoff::BackoffGenerator::new(Duration::from_millis(100), Duration::from_secs(1))
                .expect("valid backoff bounds");
        loop {
            match endpoint.connect().await {
                Ok(channel) => break channel,
                Err(err) => {
                    let log_interval = Duration::from_secs(5);
                    if last_connect_failure_log_time
                        .is_none_or(|last_log_time| log_interval < last_log_time.elapsed())
                    {
                        re_log::debug!(?uri, "Failed to connect: {err}, retrying…");
                        last_connect_failure_log_time = Some(Instant::now());
                    }

                    backoff.gen_next().sleep().await;
                }
            }
        }
    };
    tokio::pin!(connect);

    let channel = tokio::select! {
        channel = &mut connect => channel,

        // If a shutdown was requested, limit the remaining retry time to
        // `connect_timeout_on_flush`.
        _ = shutdown_rx.recv() => {
            re_log::warn!(
                %uri,
                "Shutdown requested while connecting; waiting up to {:.1}s for a final connection attempt",
                connect_timeout_on_flush.as_secs_f32(),
            );
            tokio::select! {
                channel = &mut connect => channel,
                () = tokio::time::sleep(connect_timeout_on_flush) => {
                    // Returning drops `cmd_rx`, discarding its queue and waking blocked senders.
                    status.store(ClientConnectionState::Disconnected(Err(
                        ClientConnectionFailure::FailedToSendMessages(
                            tonic::Code::DeadlineExceeded,
                        ),
                    )));
                    re_log::error!(
                        %uri,
                        "Failed to connect within {:.1}s during shutdown; dropping all pending gRPC messages",
                        connect_timeout_on_flush.as_secs_f32(),
                    );
                    return;
                }
            }
        }
    };

    re_log::debug!(?uri, "Connected");
    status.store(ClientConnectionState::Connected);

    let mut client = MessageProxyServiceClient::new(channel)
        .max_decoding_message_size(crate::MAX_DECODING_MESSAGE_SIZE);

    let stream_status = status.clone();
    let stream = async_stream::stream! {
        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(Cmd::LogMsg(mut log_msg)) => {
                            // Insert the timestamp metadata into the Arrow message for accurate e2e latency measurements:
                            log_msg.track_latency(re_sorbet::LatencyLocation::IPCEncode);

                            let msg = match log_msg.to_transport(compression) {
                                Ok(msg) => msg,
                                Err(err) => {
                                    stream_status.store(ClientConnectionState::Disconnected(
                                        Err(ClientConnectionFailure::FailedToEncodeMessage),
                                    ));
                                    re_log::error!("Failed to encode message: {err}");
                                    break;
                                }
                            };

                            let msg = WriteMessagesRequest {
                                log_msg: Some(msg.into()),
                            };

                            let size = msg.encoded_len();
                            if size > MAX_SEND_MESSAGE_SIZE {
                                // Fail the whole upload: dropping the message would silently lose data.
                                stream_status.store(ClientConnectionState::Disconnected(
                                    Err(ClientConnectionFailure::MessageTooLarge { size }),
                                ));
                                re_log::error!(
                                    "Failed to send a message of {size} bytes: gRPC messages are \
                                    limited to {MAX_SEND_MESSAGE_SIZE} bytes. Split data."
                                );
                                break;
                            }

                            yield msg;
                        }

                        Some(Cmd::Flush { on_done }) => {
                            // Messages are received in order, so once we receive a `flush`
                            // we know we've sent all messages before that flush through already.
                            re_log::trace!("Flush requested");
                            if re_quota_channel::send_crossbeam(&on_done, ()).is_err() {
                                // The flusher stopped waiting (e.g. it timed out), so this isn't an error.
                                re_log::debug!("Failed to respond to flush: flush report channel was closed");
                            }
                        }

                        None => {
                            // The sole command sender is dropped after all producers are finished.
                            re_log::debug!("Command channel closed");
                            break;
                        }
                    }
                }

            }
        }
    };

    let disconnect_result = if let Err(err) = client.write_messages(stream).await {
        re_log::error!(
            "Write messages call failed: {}",
            TonicStatusError::from(err.clone())
        );

        Err(ClientConnectionFailure::FailedToSendMessages(err.code()))
    } else {
        Ok(())
    };

    // Don't set error status if we already did so in the stream.
    if !matches!(status.load(), ClientConnectionState::Disconnected(_)) {
        status.store(ClientConnectionState::Disconnected(disconnect_result));
    }
}

#[cfg(test)]
mod tests {
    use re_byte_size::SizeBytes as _;

    use re_chunk::external::re_log_types::{StoreId, StoreKind};
    use re_chunk::{Chunk, ChunkId, TimeColumn};
    use re_protos::sdk_comms::v1alpha1::message_proxy_service_server::{
        MessageProxyService, MessageProxyServiceServer,
    };
    use re_protos::sdk_comms::v1alpha1::{
        ReadMessagesRequest, ReadMessagesResponse, ReadTablesRequest, ReadTablesResponse,
        WriteMessagesResponse, WriteTableRequest, WriteTableResponse,
    };

    use super::*;

    /// A message proxy server that only reports how many messages each upload delivered.
    struct CountingServer {
        num_received_tx: crossbeam::channel::Sender<usize>,
    }

    #[tonic::async_trait]
    impl MessageProxyService for CountingServer {
        async fn write_messages(
            &self,
            request: tonic::Request<tonic::Streaming<WriteMessagesRequest>>,
            // relint: allow(tonic_result): it's a test which mocks MessageProxyService
        ) -> Result<tonic::Response<WriteMessagesResponse>, tonic::Status> {
            let mut stream = request.into_inner();
            let mut num_received = 0;
            while stream.message().await?.is_some() {
                num_received += 1;
            }
            re_quota_channel::send_crossbeam(&self.num_received_tx, num_received).ok();
            Ok(tonic::Response::new(WriteMessagesResponse {}))
        }

        // relint: allow(tonic_result): it's a test which mocks MessageProxyService
        type ReadMessagesStream = tokio_stream::Empty<Result<ReadMessagesResponse, tonic::Status>>;

        async fn read_messages(
            &self,
            _request: tonic::Request<ReadMessagesRequest>,
            // relint: allow(tonic_result): it's a test which mocks MessageProxyService
        ) -> Result<tonic::Response<Self::ReadMessagesStream>, tonic::Status> {
            Err(tonic::Status::unimplemented("not needed by this test"))
        }

        async fn write_table(
            &self,
            _request: tonic::Request<WriteTableRequest>,
            // relint: allow(tonic_result): it's a test which mocks MessageProxyService
        ) -> Result<tonic::Response<WriteTableResponse>, tonic::Status> {
            Err(tonic::Status::unimplemented("not needed by this test"))
        }

        // relint: allow(tonic_result): it's a test which mocks MessageProxyService
        type ReadTablesStream = tokio_stream::Empty<Result<ReadTablesResponse, tonic::Status>>;

        async fn read_tables(
            &self,
            _request: tonic::Request<ReadTablesRequest>,
            // relint: allow(tonic_result): it's a test which mocks MessageProxyService
        ) -> Result<tonic::Response<Self::ReadTablesStream>, tonic::Status> {
            Err(tonic::Status::unimplemented("not needed by this test"))
        }
    }

    #[test]
    /// Checks that a message over the size limit fails the upload with an error, instead of stalling it.
    #[ignore = "message is over 2 GiB — run explicitly with --run-ignored only"]
    fn oversized_message_fails_the_upload() {
        let server_runtime = runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let listener = server_runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let (num_received_tx, num_received_rx) = crossbeam::channel::bounded(1);
        let _server_task = server_runtime.spawn(
            tonic::transport::Server::builder()
                .add_service(MessageProxyServiceServer::new(CountingServer {
                    num_received_tx,
                }))
                .serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener)),
        );

        // The large message is over `MAX_SEND_MESSAGE_SIZE`, so the upload stops there.
        let uri = format!("rerun+http://{addr}/proxy").parse().unwrap();
        let client = Client::new(uri, Options::default());
        client.send_blocking(test_log_msg());
        client.send_blocking(test_large_log_msg());
        client.send_blocking(test_log_msg());
        client.send_blocking(test_log_msg());

        let err = client
            .flush_blocking(Duration::from_secs(600))
            .expect_err("flushing after an oversized message must fail");
        assert!(
            matches!(
                err,
                GrpcFlushError::ErrorDisconnect {
                    err: ClientConnectionFailure::MessageTooLarge { .. },
                    ..
                }
            ),
            "unexpected flush error: {err}"
        );

        // Ending the upload makes the server report what it received: only the message before the large one.
        drop(client);
        assert_eq!(num_received_rx.recv_timeout(Duration::from_secs(60)), Ok(1));
    }

    fn test_log_msg() -> LogMsg {
        LogMsg::SetStoreInfo(re_log_msg::SetStoreInfo {
            row_id: *re_chunk::RowId::ZERO,
            info: re_log_msg::StoreInfo::testing(),
        })
    }

    /// A chunk with about 2.25 GiB of Arrow data, more than [`MAX_SEND_MESSAGE_SIZE`].
    ///
    /// The values are pseudo-random, so LZ4 cannot shrink the encoded message below the limit.
    fn large_chunk() -> Chunk {
        use re_chunk::external::arrow::array::{ListArray, UInt64Array};
        use re_chunk::external::arrow::buffer::OffsetBuffer;
        use re_chunk::external::arrow::datatypes::{DataType, Field};
        use re_chunk::external::re_log_types::external::re_types_core::ComponentDescriptor;

        const NUM_ROWS: usize = 9;
        const VALUES_PER_ROW: usize = 32 * 1024 * 1024; // 256 MiB of `u64` per row

        // SplitMix64: cheap to compute, and its output does not compress.
        let mut state = 0_u64;
        let values: Vec<u64> = (0..NUM_ROWS * VALUES_PER_ROW)
            .map(|_| {
                state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^ (z >> 31)
            })
            .collect();

        let list_array = ListArray::new(
            Arc::new(Field::new_list_field(DataType::UInt64, true)),
            OffsetBuffer::from_lengths(std::iter::repeat_n(VALUES_PER_ROW, NUM_ROWS)),
            Arc::new(UInt64Array::from(values)),
            None,
        );

        let time_column = TimeColumn::new_sequence("frame", (0_i64..).take(NUM_ROWS));

        Chunk::from_auto_row_ids(
            ChunkId::new(),
            "two_gb".into(),
            std::iter::once((*time_column.timeline().name(), time_column)).collect(),
            std::iter::once((ComponentDescriptor::partial("values"), list_array)).collect(),
        )
        .unwrap()
    }

    fn test_large_log_msg() -> LogMsg {
        let arrow_msg = large_chunk().to_arrow_msg().unwrap();
        LogMsg::ArrowMsg(StoreId::random(StoreKind::Recording, "test_app"), arrow_msg)
    }

    /// Checks that a full queue preserves backpressure until shutdown times out while connecting.
    #[test]
    fn unconnected_full_queue_only_stops_blocking_after_shutdown() {
        // Port 0 cannot identify a listening service, so this endpoint is reliably unreachable.
        let uri = "rerun+http://127.0.0.1:0/proxy".parse().unwrap();
        let connect_timeout_on_flush = Duration::from_millis(50);
        let msg = test_log_msg();
        let options = Options {
            compression: Compression::LZ4,
            connect_timeout_on_flush,
            max_bytes_in_flight: 3 * Cmd::LogMsg(msg.clone()).total_size_bytes(),
        };
        let client = Arc::new(Client::new(uri, options));

        // Fill the command queue while the worker retries the unreachable endpoint.
        for _ in 0..3 {
            assert!(client.send_cmd_blocking(Cmd::LogMsg(msg.clone())).is_ok());
        }

        // One additional send must block instead of dropping data during normal operation.
        let (done_tx, done_rx) = crossbeam::channel::bounded(1);
        let blocked_client = client.clone();
        let sender = thread::Builder::new()
            .name("blocked_grpc_sender".to_owned())
            .spawn(move || {
                blocked_client.send_blocking(msg);
                re_quota_channel::send_crossbeam(&done_tx, ()).unwrap();
            })
            .unwrap();

        // Normal backpressure lasts beyond the configured shutdown timeout.
        assert_eq!(
            done_rx.recv_timeout(Duration::from_millis(100)),
            Err(crossbeam::channel::RecvTimeoutError::Timeout)
        );

        // Since the connection is not established, shutdown grants one final connection window.
        let shutdown_requested = Instant::now();
        client.request_shutdown();

        // Timing out drops the receiver, wakes the sender, and records a terminal failure.
        done_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let elapsed = shutdown_requested.elapsed();
        assert!(
            connect_timeout_on_flush <= elapsed,
            "sender unblocked {elapsed:?} after shutdown, before the {connect_timeout_on_flush:?} connection window ended"
        );
        assert_eq!(
            client.status(),
            ClientConnectionState::Disconnected(Err(
                ClientConnectionFailure::FailedToSendMessages(tonic::Code::DeadlineExceeded)
            ))
        );
        sender.join().unwrap();
    }

    /// Blocking sends from a single-threaded tokio runtime used to panic.
    ///
    /// See <https://github.com/ArthurBrussee/brush/issues/425>.
    #[test]
    fn blocking_send_from_current_thread_runtime() {
        let uri = "rerun+http://127.0.0.1:0/proxy".parse().unwrap();
        let msg = test_log_msg();
        let options = Options {
            compression: Compression::LZ4,
            connect_timeout_on_flush: Duration::from_millis(50),
            max_bytes_in_flight: 3 * Cmd::LogMsg(msg.clone()).total_size_bytes(),
        };
        let client = Client::new(uri, options);
        let runtime = runtime::Builder::new_current_thread().build().unwrap();

        thread::scope(|scope| {
            let sender = scope.spawn(|| {
                runtime.block_on(async {
                    // Fill the queue, so that the last send has to wait.
                    for _ in 0..3 {
                        client.send_blocking(msg.clone());
                    }
                    client.send_blocking(msg);
                });
            });

            thread::sleep(Duration::from_millis(100));
            assert!(
                !sender.is_finished(),
                "the last send should wait for space in the queue"
            );

            // Shutting down the unreachable client unblocks the send.
            client.request_shutdown();
            sender.join().unwrap();
        });
    }

    /// Checks that a flush whose caller stopped waiting (e.g. after a timeout) does not end the stream.
    #[tokio::test(flavor = "multi_thread")]
    async fn abandoned_flush_does_not_end_stream() {
        let listener = re_grpc_server::ServerListener::bind(
            "127.0.0.1:0".parse().unwrap(),
            re_grpc_server::IfPortInUse::Fail,
        )
        .unwrap();
        let addr = listener.local_addr();
        let uri = format!("rerun+http://{addr}/proxy").parse().unwrap();
        let (log_rx, _proxy) = re_grpc_server::spawn_with_recv(
            listener,
            re_grpc_server::ServerOptions::default(),
            re_grpc_server::shutdown::never(),
        );
        let client = Client::new(uri, Options::default());

        let (on_done, on_done_rx) = crossbeam::channel::bounded(1);
        drop(on_done_rx);
        client.send_cmd_blocking(Cmd::Flush { on_done }).unwrap();

        client.send_blocking(test_log_msg());
        client.flush_blocking(Duration::from_secs(10)).unwrap();
        let received = log_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(
            received.into_data(),
            Some(re_log_channel::DataSourceMessage::LogMsg(
                LogMsg::SetStoreInfo(_)
            ))
        ));
    }
}
