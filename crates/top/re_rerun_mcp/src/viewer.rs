//! The viewer toolset: drives a running Rerun Viewer over its `ViewerControlService`.
//!
//! It owns the connection to the viewer, which the egui toolset (see [`crate::egui`]) also runs
//! over: each of its `egui_inspection` request/response exchanges is one `EguiInspect` call.
//!
//! The viewer-control tools (`viewer_get_state`, `viewer_set_time_cursor`, `viewer_close`, …) are
//! generated from `viewer_control.proto`: one tool per operation in the request envelope's
//! `oneof`. `viewer_connect` and `viewer_disconnect` are hand-written, since they manage the connection itself
//! rather than driving the viewer.
//!
//! The agent never sees gRPC, but it does read the `.proto` documentation: `re_viewer_control_tools`
//! derives each viewer-control tool's schema and description from the descriptor set, which
//! carries the comments.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use rmcp::{
    ErrorData as McpError,
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext, wrapper::Parameters},
    model::{CallToolRequestParams, CallToolResult, ContentBlock, Tool},
    service::{Peer, RequestContext, RoleServer},
    tool, tool_router,
};
use serde::Deserialize;
use tower::ServiceExt as _;
use url::Url;

use egui_inspection::protocol::{self, PROTOCOL_VERSION, Request, Response};
use egui_inspection_tools::{BoxFuture, Transport};
use re_protos::viewer_control::v1alpha1::{
    EguiInspectRequest, GetLogsRequest, GetStateRequest, ListCommandsRequest, RunCommandRequest,
    SaveScreenshotResponse, UnexpectedResponseKind, ViewerControlOp, ViewerControlRequest,
    ViewerControlResponse, ViewerId, ViewerLogEntry, viewer_control_request,
    viewer_control_response, viewer_control_service_client::ViewerControlServiceClient,
};
use re_viewer_control_tools::ScreenshotDelivery;

use crate::reverse_viewer_control::SubscriptionId;
use crate::web_viewer::WebViewerListener;
use crate::{ToolResult, annotations, complete, text_error};

const DEFAULT_VIEWER_ENDPOINT: &str = "http://127.0.0.1:9876";

/// What a [`ViewerClient`] reaches a viewer over: a gRPC connection to a viewer that serves
/// `ViewerControlService`, or the in-process service of a web viewer that subscribed to this
/// server.
type ViewerChannel = tower::util::BoxCloneSyncService<
    http::Request<tonic::body::Body>,
    http::Response<tonic::body::Body>,
    ViewerChannelError,
>;

/// Why a [`ViewerChannel`] failed to carry a call.
///
/// A concrete type rather than a boxed error, which trips up the compiler's check that the
/// futures of a [`ViewerClient`] are `Send`.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
struct ViewerChannelError(#[from] tonic::transport::Error);

/// Controls one viewer, whichever way it is reached.
type ViewerClient = ViewerControlServiceClient<ViewerChannel>;

/// The viewer command that re-reads a Rerun DB server's entries ("Refresh server").
const REFRESH_SERVER_COMMAND: &str = "server.refresh";

/// Agents on MCP are coding agents that can read files. See [`ScreenshotDelivery::File`].
const SCREENSHOT_DELIVERY: ScreenshotDelivery = ScreenshotDelivery::File;

/// Appended to the description of every viewer-control tool, since they share one connection.
const REQUIRES_CONNECT: &str = "\n\nNeeds a connected viewer, see `viewer_connect`.";

/// Name of the hand-written connection tool, before [`VIEWER_PREFIX`] is added.
const CONNECT_TOOL: &str = "connect";

/// Name of the hand-written disconnection tool, before [`VIEWER_PREFIX`] is added.
const DISCONNECT_TOOL: &str = "disconnect";

/// Name of the hand-written tool that opens a web viewer, before [`VIEWER_PREFIX`] is added.
const OPEN_WEB_TOOL: &str = "open_web";

/// What `viewer_connect` says of itself in a server started for one viewer, where it takes no
/// endpoint. See [`ViewerToolset::is_started_for_one_viewer`].
const CONNECT_TO_OWN_VIEWER_DESCRIPTION: &str = "Connect to the Rerun viewer this server was started for.\n\n\
     The other tools will be available once the connection is established. \
     Connecting again is a no-op. Call `viewer_disconnect` to drop the connection.";

/// Deadline for one viewer-control operation.
///
/// Matches the viewer's own deadline for an answer, `re_log_channel::VIEWER_CONTROL_TIMEOUT`.
/// Slow work, like `open` waiting on a slow server, answers before that, so anything this
/// slow means the viewer is gone rather than busy.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Deadline for one `egui_inspection` exchange.
///
/// A UI request should be as quick as the interaction it stands for, so this allows only for
/// network hiccups and for the slow transfer of a screenshot. A viewer that takes longer is one
/// to fix rather than to wait for.
const UI_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Operating guidance for the viewer tools, part of the MCP `instructions`. The per-tool
/// descriptions cover each command in isolation; this establishes the cross-cutting workflow —
/// `viewer_connect` first — that an agent otherwise has to infer.
const INSTRUCTIONS: &str = include_str!("viewer_instructions.md");

/// Why the Rerun DB server of the connected viewer is unknown.
#[derive(Debug, thiserror::Error)]
pub enum ViewerCatalogError {
    #[error("Not connected to a viewer")]
    NotConnected,

    #[error("Failed to read the viewer's state: {source}")]
    ReadState { source: ExecuteError },

    #[error("The viewer reported an invalid catalog URL: {source}. URL: {input:?}")]
    InvalidUrl {
        source: re_uri::Error,

        /// The text that is not a valid URL.
        input: String,
    },
}

/// Why a viewer-control operation got no usable answer.
#[derive(Debug, thiserror::Error)]
pub enum ExecuteError {
    #[error("The viewer did not answer within {REQUEST_TIMEOUT:?}")]
    Timeout,

    #[error("The ViewerControl request failed ({:?}): {}", .source.code(), .source.message())]
    Rpc { source: tonic::Status },

    #[error("{source}")]
    UnexpectedResponse { source: UnexpectedResponseKind },
}

/// Send one viewer-control operation over `ViewerControlService::ViewerControl` and unwrap the
/// matching response, so callers name a request type rather than the `oneof` variants.
async fn execute<Op: ViewerControlOp>(
    client: &mut ViewerClient,
    request: Op,
) -> Result<Op::Response, ExecuteError> {
    let response = tokio::time::timeout(
        REQUEST_TIMEOUT,
        client.viewer_control(request.into_envelope()),
    )
    .await
    .map_err(|_elapsed| ExecuteError::Timeout)?
    .map_err(|source| ExecuteError::Rpc { source })?
    .into_inner();
    Op::from_envelope(response).map_err(|source| ExecuteError::UnexpectedResponse { source })
}

/// An [`egui_inspection_tools::Transport`] that carries each `egui_inspection` request/response
/// over a unary `EguiInspect` gRPC call to the running viewer.
#[derive(Clone)]
struct GrpcInspector {
    client: ViewerClient,
}

impl Transport for GrpcInspector {
    // relint: allow(string_error): the signature of `egui_inspection_tools::Transport::request`
    fn request(&self, req: Request) -> BoxFuture<'_, Result<Response, String>> {
        Box::pin(async move {
            let request = protocol::encode_body(&req).map_err(|err| err.to_string())?;
            let mut client = self.client.clone();
            let response = tokio::time::timeout(
                UI_REQUEST_TIMEOUT,
                client.egui_inspect(EguiInspectRequest { request }),
            )
            .await
            .map_err(|_elapsed| {
                format!(
                    "The viewer did not paint a frame within {UI_REQUEST_TIMEOUT:?}. \
                     Every UI tool waits on the frame loop, so a long import or an unresponsive \
                     window stalls all of them. `viewer_get_state` and \
                     `viewer_get_logs` are answered without a frame and still work: use \
                     them to see whether the viewer is busy loading, and retry once it is idle."
                )
            })?
            .map_err(|err| format!("egui_inspect rpc failed: {err}"))?
            .into_inner();
            protocol::decode_body(&response.response).map_err(|err| err.to_string())
        })
    }
}

/// Why dialing the viewer failed.
#[derive(Debug, thiserror::Error)]
enum ConnectError {
    #[error("Invalid viewer endpoint: {source}")]
    InvalidEndpoint { source: tonic::transport::Error },

    #[error("{}", unreachable_message(endpoint, source))]
    Unreachable {
        endpoint: Url,
        source: tonic::transport::Error,
    },

    #[error("{0}")]
    Inspect(String),

    #[error("{message}")]
    Peer { message: String },

    #[error("Failed to ask the viewer which viewer it is: {source}")]
    ReadViewerId { source: ExecuteError },

    #[error("unexpected response to GetInfo")]
    UnexpectedResponse,

    #[error("{}", wrong_viewer_message(endpoint, *fix))]
    WrongViewer { endpoint: Url, fix: WrongViewerFix },
}

/// What to do after dialing a viewer other than the one the server was started for.
#[derive(Clone, Copy, Debug)]
enum WrongViewerFix {
    /// The server knows where its own viewer listens, and that is not the endpoint dialed.
    ConnectWithoutEndpoint,

    /// The server does not know where its own viewer listens.
    ConnectWithRightEndpoint,

    /// The other viewer answers where the server's own viewer should.
    TellUser,
}

fn unreachable_message(endpoint: &Url, err: &tonic::transport::Error) -> re_error::StructuredError {
    re_error::StructuredError::from_summary(
        "Nothing serves ViewerControl at this endpoint. \
         Is a viewer started with the `rerun` command running there?",
    )
    .with_detail(re_error::format_ref(err))
    .with_detail(format!("Endpoint: {endpoint}"))
}

fn wrong_viewer_message(endpoint: &Url, fix: WrongViewerFix) -> re_error::StructuredError {
    let fix = match fix {
        WrongViewerFix::ConnectWithoutEndpoint => {
            "Call `viewer_connect` without an `endpoint` to connect to the right one."
        }
        WrongViewerFix::ConnectWithRightEndpoint => {
            "Call `viewer_connect` with the endpoint of the right one."
        }
        WrongViewerFix::TellUser => {
            "Tell the user that this agent cannot reach the viewer it belongs to."
        }
    };
    re_error::StructuredError::from_summary(format!(
        "Another Rerun viewer answers at this endpoint, not the one this server was started for, \
         so it was left alone. {fix}"
    ))
    .with_detail(format!("Endpoint: {endpoint}"))
}

/// Fails unless the viewer behind `client`, dialed at `endpoint`, is the viewer `expected`.
async fn verify_viewer_id(
    client: &mut ViewerClient,
    endpoint: &Url,
    own_endpoint: Option<&Url>,
    expected: &ViewerId,
) -> Result<(), ConnectError> {
    let state = execute(client, GetStateRequest {})
        .await
        .map_err(|source| ConnectError::ReadViewerId { source })?;
    if state.viewer_id.as_deref() == Some(expected.as_str()) {
        Ok(())
    } else {
        let fix = match own_endpoint {
            Some(own_endpoint) if own_endpoint != endpoint => {
                WrongViewerFix::ConnectWithoutEndpoint
            }
            Some(_) => WrongViewerFix::TellUser,
            None => WrongViewerFix::ConnectWithRightEndpoint,
        };
        Err(ConnectError::WrongViewer {
            endpoint: endpoint.clone(),
            fix,
        })
    }
}

/// Identity of the connected viewer, captured at connect time.
#[derive(Clone, Debug, serde::Serialize)]
struct PeerInfo {
    /// The gRPC endpoint dialed.
    endpoint: Url,

    /// The `egui_inspection` protocol version this server speaks.
    protocol_version: u32,

    /// The name the viewer gives itself, if any.
    label: Option<String>,
}

/// Dial the viewer and ask it who it is.
async fn connect_grpc(endpoint: &Url) -> Result<(PeerInfo, ViewerClient), ConnectError> {
    // No `Endpoint::timeout` here: that is one deadline for every RPC on the channel, and the
    // two kinds of call have very different expectations of how long the viewer may take.
    // Each call site applies its own instead.
    let channel = tonic::transport::Endpoint::from_shared(endpoint.to_string())
        .map_err(|source| ConnectError::InvalidEndpoint { source })?
        .connect_timeout(REQUEST_TIMEOUT)
        .connect()
        .await
        .map_err(|source| ConnectError::Unreachable {
            endpoint: endpoint.clone(),
            source,
        })?;
    introduce(
        endpoint,
        ViewerChannel::new(channel.map_err(ViewerChannelError)),
    )
    .await
}

/// Ask the viewer behind `channel`, reached at `endpoint`, who it is.
async fn introduce(
    endpoint: &Url,
    channel: ViewerChannel,
) -> Result<(PeerInfo, ViewerClient), ConnectError> {
    // An answer can carry a screenshot.
    let client = ViewerControlServiceClient::new(channel)
        .max_decoding_message_size(re_redap_client::MAX_DECODING_MESSAGE_SIZE);
    let inspector = GrpcInspector {
        client: client.clone(),
    };

    // Read the peer's label up front (also a liveness check), matching the TCP `attach` path.
    let label = match inspector
        .request(Request::GetInfo)
        .await
        .map_err(ConnectError::Inspect)?
    {
        Response::Info { label, .. } => label,
        Response::Error { message } => return Err(ConnectError::Peer { message }),
        _ => return Err(ConnectError::UnexpectedResponse),
    };

    let peer = PeerInfo {
        endpoint: endpoint.clone(),
        protocol_version: PROTOCOL_VERSION,
        label,
    };
    Ok((peer, client))
}

/// The live connection to the viewer, established on `viewer_connect` and dropped on
/// `viewer_disconnect`.
struct Connection {
    client: ViewerClient,

    /// The Viewer gRPC endpoint this connection was dialed with, or for a web viewer, the
    /// endpoint it subscribed at.
    viewer_endpoint: Url,

    /// For a web viewer, the subscription it is reached over.
    subscription_id: Option<SubscriptionId>,
    peer: PeerInfo,

    /// Sequence number of the last viewer log entry appended to a tool result.
    /// Starts at the newest entry at connect time, so old logs are not replayed.
    log_cursor: AtomicU64,

    /// Every command id the viewer knows, whether it can run right now or not.
    ///
    /// Asked for at connect time, so that `run_command` lists them. `None` if that request failed.
    command_ids: Option<Vec<String>>,
}

/// The viewer of a [`Connection`], for log messages.
fn viewer_name(viewer_endpoint: &Url, subscription_id: Option<SubscriptionId>) -> String {
    match subscription_id {
        None => format!("the viewer at {viewer_endpoint}"),
        Some(subscription_id) => {
            format!("the web viewer of ReverseViewerControlService subscription {subscription_id}")
        }
    }
}

/// Prefix on every tool this toolset defines.
const VIEWER_PREFIX: &str = re_viewer_control_tools::TOOL_NAME_PREFIX;

/// Tools whose results cannot include viewer log entries.
const TOOLS_WITHOUT_LOG: &[&str] = &["viewer_disconnect"];

/// What retrying the viewer connection before a tool call did, see
/// [`ViewerToolset::reconnect_before_call`].
#[derive(Debug, Default)]
pub struct Reconnect {
    /// Why the retry failed, to show the agent if the call then fails too.
    pub failure: Option<String>,

    /// How the connection changed without the agent asking, to show the agent in any case.
    pub notice: Option<String>,

    /// Whether the tool list changed, since `run_command` lists the connected viewer's commands.
    pub tools_changed: bool,
}

/// The viewer toolset: the connection tools and the viewer-control operations.
pub struct ViewerToolset {
    /// The active connection, `Some` while connected and `None` otherwise. Tool handlers clone
    /// the `Arc<Connection>` out of the lock (sync, so it can't be held across an await) and
    /// then use it freely.
    conn: Arc<Mutex<Option<Arc<Connection>>>>,

    /// Router for the hand-written tools.
    tool_router: ToolRouter<Self>,

    /// Set when the server was started for one specific viewer, which it connects to on startup.
    viewer_endpoint: Option<Url>,

    /// The only viewer this server may drive, if it was started for one.
    viewer_id: Option<ViewerId>,

    /// Set by `viewer_disconnect`, so that a tool call does not silently reconnect to
    /// `viewer_endpoint` behind the agent's back.
    disconnected_by_agent: AtomicBool,

    /// Where web viewers subscribe, once `viewer_open_web` has been called.
    web: tokio::sync::OnceCell<WebViewerListener>,

    /// The last subscription of a web viewer that the toolset connected to.
    ///
    /// Each new one replaces the connection once, so that the agent can still connect to
    /// another viewer afterwards.
    followed_subscription_id: Mutex<Option<SubscriptionId>>,
}

/// Arguments for the `viewer_connect` tool.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
struct ConnectArgs {
    /// gRPC endpoint of the running viewer's `ViewerControlService`.
    /// Defaults to the endpoint the server was started for, else `http://127.0.0.1:9876`.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    endpoint: Option<Url>,
}

/// Arguments for the tools that take none.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
struct EmptyArgs {}

#[tool_router]
impl ViewerToolset {
    pub fn new(viewer_endpoint: Option<Url>, viewer_id: Option<ViewerId>) -> Self {
        Self {
            conn: Arc::new(Mutex::new(None)),
            tool_router: Self::tool_router(),
            viewer_endpoint,
            viewer_id,
            disconnected_by_agent: AtomicBool::new(false),
            web: tokio::sync::OnceCell::new(),
            followed_subscription_id: Mutex::new(None),
        }
    }

    /// Whether the server knows both which viewer to drive and where it listens, so the agent
    /// has no endpoint to choose.
    fn is_started_for_one_viewer(&self) -> bool {
        self.viewer_endpoint.is_some() && self.viewer_id.is_some()
    }

    /// What the egui toolset drives the connected viewer's widgets over, `None` while
    /// disconnected.
    pub fn ui_transport(&self) -> Option<Arc<dyn Transport>> {
        self.conn.lock().as_ref().map(|conn| {
            Arc::new(GrpcInspector {
                client: conn.client.clone(),
            }) as Arc<dyn Transport>
        })
    }

    /// Dial `endpoint`, and fail if a viewer other than [`Self::viewer_id`] answers there.
    async fn dial(&self, endpoint: &Url) -> Result<(PeerInfo, ViewerClient), ConnectError> {
        let (peer, mut client) = connect_grpc(endpoint).await?;
        if let Some(viewer_id) = &self.viewer_id {
            verify_viewer_id(
                &mut client,
                endpoint,
                self.viewer_endpoint.as_ref(),
                viewer_id,
            )
            .await?;
        }
        Ok((peer, client))
    }

    /// Dial `endpoint` and install the connection.
    ///
    /// Connecting again to the endpoint already connected is a no-op. Connecting to a different
    /// endpoint replaces the old connection after the new one succeeds. A viewer other than
    /// [`Self::viewer_id`] is refused.
    async fn connect_to(&self, endpoint: &Url) -> ToolResult<PeerInfo> {
        if let Some(conn) = self.conn.lock().as_ref()
            && conn.viewer_endpoint == *endpoint
        {
            return Ok(conn.peer.clone());
        }
        let (peer, client) = self
            .dial(endpoint)
            .await
            .map_err(|err| format!("connect failed: {err}"))?;
        self.install(endpoint.clone(), None, peer.clone(), client)
            .await;
        Ok(peer)
    }

    /// Connect to the web viewer of `subscription_id`.
    async fn connect_to_web_viewer(
        &self,
        web: &WebViewerListener,
        subscription_id: SubscriptionId,
    ) -> ToolResult<()> {
        let service = web.handler.viewer_service();
        let channel = ViewerChannel::new(
            tower::ServiceExt::<http::Request<tonic::body::Body>>::map_err(service, |never| {
                match never {}
            }),
        );
        let (peer, client) = introduce(&web.endpoint, channel)
            .await
            .map_err(|err| format!("Failed to connect to the web viewer: {err}"))?;
        self.install(web.endpoint.clone(), Some(subscription_id), peer, client)
            .await;
        Ok(())
    }

    /// Make the viewer behind `client` the connected one.
    async fn install(
        &self,
        viewer_endpoint: Url,
        subscription_id: Option<SubscriptionId>,
        peer: PeerInfo,
        mut client: ViewerClient,
    ) {
        let newest_log = execute(
            &mut client,
            GetLogsRequest {
                after_sequence: None,
            },
        )
        .await
        .map_or_else(
            |err| {
                re_log::warn!("Failed to read the viewer log; new tool results may repeat old log entries: {err}");
                0
            },
            |response| response.entries.last().map_or(0, |entry| entry.sequence),
        );
        let command_ids = execute(
            &mut client,
            ListCommandsRequest {
                include_unavailable: Some(true),
                ..Default::default()
            },
        )
        .await
        .inspect_err(|err| re_log::warn!("Failed to list the viewer's commands: {err}"))
        .ok()
        .map(|response| {
            response
                .commands
                .into_iter()
                .map(|command| command.id)
                .collect()
        });
        re_log::info!(
            "Connected as a ViewerControlService client to {}",
            viewer_name(&viewer_endpoint, subscription_id)
        );
        *self.conn.lock() = Some(Arc::new(Connection {
            client,
            viewer_endpoint,
            subscription_id,
            peer,
            log_cursor: AtomicU64::new(newest_log),
            command_ids,
        }));
    }

    /// Connect to a web viewer that subscribed since the last call, or disconnect from one that
    /// went away.
    ///
    /// Returns what changed, or why connecting failed, to tell the agent.
    async fn follow_web_viewer(&self) -> Option<String> {
        let web = self.web.get()?;
        let subscription_id = web.handler.subscription_id();
        let went_away = {
            let mut conn = self.conn.lock();
            let went_away = conn
                .as_ref()
                .and_then(|conn| conn.subscription_id)
                .filter(|connected| Some(*connected) != subscription_id);
            if went_away.is_some() {
                *conn = None;
            }
            went_away
        };
        if let Some(gone) = went_away {
            re_log::info!(
                "Disconnected the ViewerControlService client from {}, which went away",
                viewer_name(&web.endpoint, Some(gone))
            );
        }

        let new_subscription_id =
            subscription_id.filter(|id| *self.followed_subscription_id.lock() != Some(*id));
        let Some(subscription_id) = new_subscription_id else {
            return went_away
                .map(|_| "The web viewer went away, so the tools no longer act on it.".to_owned());
        };
        match self.connect_to_web_viewer(web, subscription_id).await {
            Ok(()) => {
                *self.followed_subscription_id.lock() = Some(subscription_id);
                Some(
                    "The web viewer from `viewer_open_web` has loaded, so the tools now act on it."
                        .to_owned(),
                )
            }
            Err(err) => Some(err),
        }
    }

    /// The connected viewer's command ids, if known. See [`Connection::command_ids`].
    fn command_ids(&self) -> Option<Vec<String>> {
        self.conn
            .lock()
            .as_ref()
            .and_then(|conn| conn.command_ids.clone())
    }

    /// Connect to the endpoint the toolset was started for, if any.
    ///
    /// A failure is only logged: the viewer may come up later, and `viewer_connect` still works.
    pub async fn connect_on_startup(&self) {
        let Some(endpoint) = &self.viewer_endpoint else {
            return;
        };
        if let Err(err) = self.connect_to(endpoint).await {
            re_log::warn!("Failed to connect as a ViewerControlService client: {err}");
        }
    }

    /// Retry the connection to the endpoint the toolset was started for, if startup failed.
    ///
    /// The viewer may not have served requests yet when the server started, so without this the
    /// agent would have to call `viewer_connect` by hand.
    ///
    /// Returns why the retry failed, if it was tried and failed.
    async fn reconnect_if_needed(&self) -> Option<String> {
        let endpoint = self.viewer_endpoint.as_ref()?;
        if self.conn.lock().is_some() || self.disconnected_by_agent.load(Ordering::Relaxed) {
            return None;
        }
        let err = self.connect_to(endpoint).await.err()?;
        re_log::warn!("Failed to connect as a ViewerControlService client: {err}");
        Some(err)
    }

    /// Retry the connection to the viewer this toolset was started for before the tool `name`
    /// runs, if it is not connected. Any tool of the server may need the viewer, so this is for
    /// all of them, except the ones that manage the connection themselves.
    pub async fn reconnect_before_call(&self, name: &str) -> Reconnect {
        let manages_the_connection = [CONNECT_TOOL, DISCONNECT_TOOL, OPEN_WEB_TOOL]
            .iter()
            .any(|tool| name.strip_prefix(VIEWER_PREFIX) == Some(tool));
        if manages_the_connection {
            return Reconnect::default();
        }
        let command_ids_before = self.command_ids();
        let notice = self.follow_web_viewer().await;
        let failure = self.reconnect_if_needed().await;
        Reconnect {
            failure,
            notice,
            tools_changed: self.command_ids() != command_ids_before,
        }
    }

    /// Run one tool of this toolset, appending the viewer's new log entries to its result.
    pub async fn call(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let name = request.name.clone();
        let Some(ours) = name
            .strip_prefix(VIEWER_PREFIX)
            .filter(|name| {
                self.tool_router.has_route(name) || re_viewer_control_tools::is_operation(name)
            })
            .map(ToOwned::to_owned)
        else {
            return Ok(text_error(format!("unknown tool `{name}`")));
        };

        let mut result = if self.tool_router.has_route(&ours) {
            let mut request = request;
            request.name = std::borrow::Cow::Owned(ours);
            complete(
                self.tool_router
                    .call(ToolCallContext::new(self, request, context))
                    .await?,
            )
        } else {
            match self.call_operation(&ours, request.arguments).await {
                Ok(result) => result,
                Err(err) => text_error(err),
            }
        };

        if !TOOLS_WITHOUT_LOG.contains(&name.as_ref()) {
            self.append_new_logs(&mut result).await;
        }
        Ok(result)
    }

    /// The Rerun DB server the connected viewer serves, if it serves one.
    pub async fn catalog_url(&self) -> Result<Option<re_uri::Origin>, ViewerCatalogError> {
        let conn = self
            .conn
            .lock()
            .clone()
            .ok_or(ViewerCatalogError::NotConnected)?;
        let mut client = conn.client.clone();
        let state = execute(&mut client, GetStateRequest {})
            .await
            .map_err(|source| ViewerCatalogError::ReadState { source })?;
        state
            .catalog_url
            .map(|input| {
                input
                    .parse()
                    .map_err(|source| ViewerCatalogError::InvalidUrl { source, input })
            })
            .transpose()
    }

    // TODO(RR-4859, RR-4853): remove once the Rerun DB server sends an event for every change.
    /// Has the connected viewer refresh the Rerun DB server at `origin`, so that the user sees a
    /// change the agent made. Does nothing if the viewer is not connected to that server.
    pub async fn show_catalog_changes(&self, origin: &re_uri::Origin) {
        let Some(conn) = self.conn.lock().clone() else {
            return;
        };
        let mut client = conn.client.clone();
        let request = RunCommandRequest {
            id: REFRESH_SERVER_COMMAND.to_owned(),
            store_id: None,
            server_origin: Some(origin.to_string()),
            allow_blocking_native_modal: None,
        };
        if let Err(err) = execute(&mut client, request).await {
            re_log::debug!("Failed to refresh the changed catalog in the viewer: {err}");
        }
    }

    /// Whether the connected viewer runs on this machine.
    pub fn is_on_this_machine(&self) -> bool {
        self.conn
            .lock()
            .as_ref()
            .is_some_and(|conn| match conn.viewer_endpoint.host() {
                Some(url::Host::Domain(domain)) => domain == "localhost",
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            })
    }

    /// Appends the viewer log entries since the previous tool call to `result`,
    /// so the agent sees warnings and errors as they happen.
    pub async fn append_new_logs(&self, result: &mut CallToolResult) {
        let conn = self.conn.lock().clone();
        let Some(conn) = conn else {
            return;
        };
        let after_sequence = conn.log_cursor.load(Ordering::Relaxed);
        let mut client = conn.client.clone();
        let response = match execute(
            &mut client,
            GetLogsRequest {
                after_sequence: Some(after_sequence),
            },
        )
        .await
        {
            Ok(response) => response,
            Err(err) => {
                re_log::warn!("Failed to read the viewer log: {err}");
                result.content.push(ContentBlock::text(format!(
                    "Could not read the viewer log: {err}"
                )));
                return;
            }
        };
        let entries = response.entries;
        let Some(last) = entries.last() else {
            return;
        };
        conn.log_cursor.store(last.sequence, Ordering::Relaxed);
        result.content.push(ContentBlock::text(format!(
            "Viewer log since the previous tool call:\n{}",
            format_log_entries(&entries)
        )));
    }

    /// Every tool of this toolset: the connection tools, and the operations generated from
    /// `viewer_control.proto`.
    ///
    /// They stay listed even while disconnected. Only `run_command` depends on the connection:
    /// it lists the connected viewer's command ids.
    pub fn tools(&self) -> Vec<Tool> {
        let command_ids = self.command_ids();
        let mut tools = self.tool_router.list_all();
        if self.viewer_id.is_some() {
            tools.retain(|tool| tool.name != OPEN_WEB_TOOL);
        }
        if self.is_started_for_one_viewer()
            && let Some(connect) = tools.iter_mut().find(|tool| tool.name == CONNECT_TOOL)
        {
            connect.input_schema = rmcp::handler::server::common::schema_for_empty_input();
            connect.description = Some(CONNECT_TO_OWN_VIEWER_DESCRIPTION.into());
        }
        tools.extend(
            re_viewer_control_tools::tools(SCREENSHOT_DELIVERY, command_ids.as_deref())
                .into_iter()
                .map(
                    |re_agent_tools::ToolDefinition {
                         name,
                         description,
                         input_schema,
                         effect,
                         open_world,
                     }| {
                        Tool::new(
                            name,
                            format!("{description}{REQUIRES_CONNECT}"),
                            Arc::new(input_schema),
                        )
                        .with_annotations(annotations(effect, open_world))
                    },
                ),
        );
        for tool in &mut tools {
            tool.name = std::borrow::Cow::Owned(format!("{VIEWER_PREFIX}{}", tool.name));
        }
        tools
    }

    /// Run one operation generated from `viewer_control.proto`.
    ///
    /// The arguments are validated against the operation's descriptor, sent as the single
    /// `ViewerControl` RPC, and the response rendered back as canonical protobuf JSON, so nothing
    /// here names a specific operation.
    async fn call_operation(
        &self,
        name: &str,
        arguments: Option<serde_json::Map<String, serde_json::Value>>,
    ) -> ToolResult<CallToolResult> {
        let mut request =
            re_viewer_control_tools::build_request(name, arguments, SCREENSHOT_DELIVERY)
                // relint: allow(map_err_to_string): `ToolError` is a `String`, which `rmcp` shows to the agent
                .map_err(|err| err.to_string())?;
        let conn = self.connection()?;
        // A web viewer cannot write files, so this server writes its screenshots.
        let screenshot_path = if conn.subscription_id.is_some() {
            take_screenshot_file_path(&mut request)
        } else {
            None
        };
        let mut client = conn.client.clone();
        let mut response = client
            .viewer_control(request)
            .await
            .map_err(|err| format!("{name} failed: {err}"))?
            .into_inner();
        if let Some(path) = screenshot_path {
            save_screenshot(&path, &mut response).map_err(|err| format!("{name} failed: {err}"))?;
        }
        let json = re_viewer_control_tools::response_json(name, &response)
            .map_err(|err| format!("{name} failed: {err}"))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            json.to_string(),
        )]))
    }

    /// The viewer part of the MCP `instructions`: [`INSTRUCTIONS`], led by the configured viewer's
    /// connection state.
    pub fn instructions(&self) -> String {
        match &self.viewer_endpoint {
            Some(endpoint) if self.conn.lock().is_some() => format!(
                "This server was started for the Rerun viewer at `{endpoint}` and is already connected to it. \
                 Do not call `viewer_connect`; start using the other tools right away.\n\n{INSTRUCTIONS}"
            ),
            Some(endpoint) => format!(
                "This server was started for the Rerun viewer at `{endpoint}`, but it is not connected yet. \
                 The other tools retry the connection when called; if they still fail, call `viewer_connect`.\n\n{INSTRUCTIONS}"
            ),
            None => INSTRUCTIONS.to_owned(),
        }
    }

    /// The connection to the viewer, or why there is none.
    ///
    /// Returns a clone, so that the RPC runs without holding the lock.
    fn connection(&self) -> ToolResult<Arc<Connection>> {
        self.conn
            .lock()
            .clone()
            .ok_or_else(|| "not connected — call `viewer_connect` first".to_owned())
    }

    /// Connect to a running Rerun viewer over gRPC.
    ///
    /// The other tools will be available once the connection is established.
    /// `endpoint` defaults to the viewer this server was started for, else `http://127.0.0.1:9876`
    /// (the viewer's default gRPC address).
    /// Connecting again to the same endpoint is a no-op. Connecting to a different endpoint
    /// replaces the old connection once the new connection succeeds. Call `viewer_disconnect` to drop
    /// the connection without replacing it.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn connect(
        &self,
        Parameters(args): Parameters<ConnectArgs>,
        client: Peer<RoleServer>,
    ) -> ToolResult<CallToolResult> {
        let endpoint = args
            .endpoint
            .or_else(|| self.viewer_endpoint.clone())
            .map_or_else(
                // relint: allow(map_err_to_string): `ToolError` is a `String`, which `rmcp` shows to the agent
                || Url::parse(DEFAULT_VIEWER_ENDPOINT).map_err(|err| err.to_string()),
                Ok,
            )?;
        let command_ids_before = self.command_ids();
        let peer = self.connect_to(&endpoint).await?;
        self.disconnected_by_agent.store(false, Ordering::Relaxed);
        if self.command_ids() != command_ids_before {
            notify_tool_list_changed(&client).await;
        }
        Ok(CallToolResult::structured(serde_json::json!({
            "ok": true,
            "connected": endpoint,
            "peer": peer,
        })))
    }

    /// Disconnect from the viewer.
    /// The tools stop working until `viewer_connect` is called again.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn disconnect(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
        client: Peer<RoleServer>,
    ) -> ToolResult<CallToolResult> {
        self.disconnected_by_agent.store(true, Ordering::Relaxed);
        let conn = self.conn.lock().take();
        if let Some(conn) = conn {
            re_log::info!(
                "Disconnected the ViewerControlService client from {}",
                viewer_name(&conn.viewer_endpoint, conn.subscription_id)
            );
            if conn.command_ids.is_some() {
                notify_tool_list_changed(&client).await;
            }
            Ok(CallToolResult::structured(
                serde_json::json!({ "ok": true }),
            ))
        } else {
            Err("not connected".to_owned())
        }
    }

    /// Give the user a link to a Rerun web viewer, and control that viewer once they open it.
    ///
    /// This does not open a browser. The first call starts a gRPC-web server for
    /// `ReverseViewerControlService` on a free port of 127.0.0.1, in this `rerun mcp` process.
    /// The returned link opens the web viewer that app.rerun.io hosts for this version of Rerun,
    /// and holds the address of that server and a secret. When the user opens the link, the web
    /// viewer loads, connects to that server with the secret, and the other tools act on it in
    /// place of the connected viewer.
    ///
    /// Give the link only to the user. Ask them to open it in a browser on this machine, and to
    /// allow the page to access the local network if the browser asks. Calling this again returns
    /// the same link, and makes the other tools act on the web viewer again if you connected to
    /// another viewer since.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn open_web(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> ToolResult<CallToolResult> {
        if self.viewer_id.is_some() {
            return Err("This server only controls the viewer it was started for".to_owned());
        }
        let web = self
            .web
            .get_or_try_init(WebViewerListener::start)
            .await
            .map_err(|err| format!("Failed to listen for web viewers: {err}"))?;
        *self.followed_subscription_id.lock() = None;
        Ok(CallToolResult::structured(serde_json::json!({
            "link": web.link,
        })))
    }
}

/// Why the screenshot of a web viewer could not be saved, see [`save_screenshot`].
#[derive(Debug, thiserror::Error)]
enum SaveScreenshotError {
    #[error("the viewer sent no PNG")]
    NoPng,

    #[error("failed to convert the screenshot: {source}. Path: {path:?}")]
    Convert {
        path: PathBuf,
        source: image::ImageError,
    },

    #[error("failed to write the screenshot: {source}. Path: {path:?}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Take the `file_path` out of a `save_screenshot` request, so that the viewer sends the PNG back.
fn take_screenshot_file_path(request: &mut ViewerControlRequest) -> Option<PathBuf> {
    match &mut request.kind {
        Some(viewer_control_request::Kind::SaveScreenshot(screenshot)) => {
            screenshot.file_path.take().map(PathBuf::from)
        }
        _ => None,
    }
}

/// Save the PNG of a `save_screenshot` response to `path`, in the format that its extension names,
/// and leave the response as a viewer that saved it itself would have sent it.
fn save_screenshot(
    path: &Path,
    response: &mut ViewerControlResponse,
) -> Result<(), SaveScreenshotError> {
    // Another kind of answer is an error, which `response_json` reports.
    let Some(viewer_control_response::Kind::SaveScreenshot(SaveScreenshotResponse { png })) =
        &mut response.kind
    else {
        return Ok(());
    };
    let png = png.take().ok_or(SaveScreenshotError::NoPng)?;

    // Convert in memory, so that a failure leaves an existing file alone.
    let convert_error = |source| SaveScreenshotError::Convert {
        path: path.to_owned(),
        source,
    };
    let format = image::ImageFormat::from_path(path).map_err(convert_error)?;
    let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(convert_error)?;
    let mut encoded = std::io::Cursor::new(Vec::new());
    // Screenshots have no alpha channel.
    image
        .into_rgb8()
        .write_to(&mut encoded, format)
        .map_err(convert_error)?;
    let write_error = |source| SaveScreenshotError::Write {
        path: path.to_owned(),
        source,
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(write_error)?;
    }
    std::fs::write(path, encoded.into_inner()).map_err(write_error)
}

/// Tell the agent to list the tools again, since `run_command` now lists other command ids.
pub async fn notify_tool_list_changed(client: &Peer<RoleServer>) {
    client
        .notify_tool_list_changed()
        .await
        .inspect_err(|err| re_log::warn!("Failed to tell the agent its tools changed: {err}"))
        .ok();
}

/// One line per entry: `#sequence [LEVEL target] message`.
fn format_log_entries(entries: &[ViewerLogEntry]) -> String {
    entries
        .iter()
        .map(|entry| {
            let ViewerLogEntry {
                sequence,
                level,
                target,
                message,
            } = entry;
            format!("#{sequence} [{level} {target}] {message}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_viewer::FakeViewer;

    #[tokio::test]
    async fn only_the_viewer_the_server_was_started_for_is_connected_to() {
        let own_id = || Some(ViewerId::from("own".to_owned()));
        let own = FakeViewer::serve_on_free_port(Some("own".into())).await;
        let other = FakeViewer::serve_on_free_port(Some("other".into())).await;
        let without_id = FakeViewer::serve_on_free_port(None).await;

        // What the refusal tells the agent to do depends on what the server knows.
        let refusals = [
            (Some(&own), &other, "without an `endpoint`"),
            (Some(&own), &without_id, "without an `endpoint`"),
            (Some(&other), &other, "Tell the user"),
            (None, &other, "with the endpoint of the right one"),
        ];
        for (own_endpoint, dialed, fix) in refusals {
            let toolset = ViewerToolset::new(own_endpoint.cloned(), own_id());
            let err = toolset
                .connect_to(dialed)
                .await
                .expect_err("not the viewer the server was started for");
            assert!(err.contains(fix), "Expected {fix:?} in: {err}");
            assert!(
                toolset.connection().is_err(),
                "No connection is kept: {err}"
            );
        }

        ViewerToolset::new(Some(own.clone()), own_id())
            .connect_to(&own)
            .await
            .expect("its own viewer");

        // Without an id to check, any viewer is fine.
        ViewerToolset::new(None, None)
            .connect_to(&other)
            .await
            .expect("any viewer");
    }

    #[test]
    fn a_server_started_for_one_viewer_offers_no_endpoint_to_choose() {
        let endpoint = Url::parse("http://127.0.0.1:1234").ok();
        let takes_endpoint = |toolset: ViewerToolset| {
            let tools = toolset.tools();
            let connect = tools
                .iter()
                .find(|tool| tool.name == "viewer_connect")
                .expect("the connect tool");
            serde_json::Value::Object((*connect.input_schema).clone())
                .pointer("/properties/endpoint")
                .is_some()
        };
        assert!(takes_endpoint(ViewerToolset::new(None, None)));
        assert!(takes_endpoint(ViewerToolset::new(endpoint.clone(), None)));
        let own_id = || Some(ViewerId::from("own".to_owned()));
        assert!(takes_endpoint(ViewerToolset::new(None, own_id())));
        assert!(!takes_endpoint(ViewerToolset::new(endpoint, own_id())));
    }

    #[test]
    fn instructions_mention_the_viewer() {
        let viewer = ViewerToolset::new(Url::parse("http://127.0.0.1:1234").ok(), None);
        let instructions = viewer.instructions();
        assert!(instructions.starts_with(
            "This server was started for the Rerun viewer at `http://127.0.0.1:1234/`, but it is not connected yet"
        ));
        assert!(instructions.ends_with(INSTRUCTIONS));
        assert_eq!(ViewerToolset::new(None, None).instructions(), INSTRUCTIONS);
    }

    /// The viewer's gRPC server is not up when the toolset starts, and comes up later.
    #[tokio::test]
    async fn a_tool_call_connects_to_a_viewer_that_started_late() {
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port");
        let endpoint = Url::parse(&format!("http://{addr}")).expect("a valid URL");
        let viewer = ViewerToolset::new(Some(endpoint), Some(ViewerId::from("own".to_owned())));

        viewer.connect_on_startup().await;
        assert!(viewer.connection().is_err(), "Nothing listens yet");

        FakeViewer::serve(addr, Some("own".into()));

        // The server task needs a moment to bind.
        let mut tools_changed = false;
        for _ in 0..50 {
            tools_changed |= viewer
                .reconnect_before_call("viewer_get_state")
                .await
                .tools_changed;
            if viewer.connection().is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            tools_changed,
            "`run_command` now lists the viewer's commands"
        );
        viewer
            .call_operation("get_state", None)
            .await
            .expect("get_state works without `viewer_connect`");
    }

    /// Call `viewer_open_web`, and return its link.
    async fn open_web(viewer: &ViewerToolset) -> Url {
        let result = viewer
            .open_web(Parameters(EmptyArgs {}))
            .await
            .expect("listens for web viewers");
        let link = result.structured_content.expect("structured")["link"].clone();
        Url::parse(link.as_str().expect("a string")).expect("a valid link")
    }

    /// The id of the viewer that the tools act on.
    async fn controlled_viewer_id(viewer: &ViewerToolset) -> Option<String> {
        let state = execute(
            &mut viewer.connection().expect("connected").client.clone(),
            GetStateRequest {},
        )
        .await
        .expect("an answer");
        state.viewer_id
    }

    #[tokio::test]
    async fn the_newest_web_viewer_to_load_is_controlled() {
        let native = FakeViewer::serve_on_free_port(Some("native".into())).await;
        let viewer = ViewerToolset::new(None, None);
        viewer.connect_to(&native).await.expect("the native viewer");
        let link = open_web(&viewer).await;
        assert_eq!(open_web(&viewer).await, link, "one listener, one secret");

        let reconnect = viewer.reconnect_before_call("viewer_get_state").await;
        assert_eq!(reconnect.notice, None, "no web viewer has loaded yet");
        assert_eq!(
            controlled_viewer_id(&viewer).await.as_deref(),
            Some("native")
        );

        for id in ["web", "web again"] {
            let _web = FakeViewer::open_link_as_web_viewer(&link, Some(id.into())).await;
            let reconnect = viewer.reconnect_before_call("viewer_get_state").await;
            assert_eq!(reconnect.failure, None);
            assert!(reconnect.notice.is_some(), "the agent hears of the switch");
            assert_eq!(controlled_viewer_id(&viewer).await.as_deref(), Some(id));
            assert!(viewer.is_on_this_machine());
        }
    }

    #[tokio::test]
    async fn the_agent_may_leave_a_web_viewer_and_return_with_open_web() {
        let native = FakeViewer::serve_on_free_port(Some("native".into())).await;
        let viewer = ViewerToolset::new(None, None);
        let _web =
            FakeViewer::open_link_as_web_viewer(&open_web(&viewer).await, Some("web".into())).await;
        viewer.reconnect_before_call("viewer_get_state").await;

        viewer.connect_to(&native).await.expect("the native viewer");
        let reconnect = viewer.reconnect_before_call("viewer_get_state").await;
        assert_eq!(reconnect.notice, None);
        assert_eq!(
            controlled_viewer_id(&viewer).await.as_deref(),
            Some("native")
        );

        open_web(&viewer).await;
        viewer.reconnect_before_call("viewer_get_state").await;
        assert_eq!(controlled_viewer_id(&viewer).await.as_deref(), Some("web"));
    }

    #[tokio::test]
    async fn a_web_viewer_that_goes_away_is_no_longer_controlled() {
        let viewer = ViewerToolset::new(None, None);
        let web =
            FakeViewer::open_link_as_web_viewer(&open_web(&viewer).await, Some("web".into())).await;
        viewer.reconnect_before_call("viewer_get_state").await;
        assert_eq!(controlled_viewer_id(&viewer).await.as_deref(), Some("web"));

        web.abort();
        let handler = &viewer.web.get().expect("listening").handler;
        tokio::time::timeout(Duration::from_secs(10), async {
            while handler.subscription_id().is_some() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the subscription ends");
        let reconnect = viewer.reconnect_before_call("viewer_get_state").await;
        assert!(
            reconnect.notice.is_some(),
            "the agent hears that it went away"
        );
        assert!(viewer.connection().is_err());
    }

    /// Call `viewer_save_screenshot` with `file_path`.
    async fn save_screenshot_to(viewer: &ViewerToolset, file_path: &Path) -> ToolResult<String> {
        let arguments = serde_json::json!({ "file_path": file_path });
        let result = viewer
            .call_operation("save_screenshot", arguments.as_object().cloned())
            .await?;
        Ok(format!("{:?}", result.content))
    }

    #[tokio::test]
    async fn this_server_saves_the_screenshots_of_a_web_viewer() {
        let viewer = ViewerToolset::new(None, None);
        let _web =
            FakeViewer::open_link_as_web_viewer(&open_web(&viewer).await, Some("web".into())).await;
        viewer.reconnect_before_call("viewer_save_screenshot").await;

        // A JPEG, since the extension picks the format.
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("new_dir/screenshot.jpg");
        let result = save_screenshot_to(&viewer, &path).await.expect("saved");
        assert!(!result.contains("png"), "no PNG fills the agent's context");
        let image = image::open(&path).expect("a JPEG");
        assert_eq!((image.width(), image.height()), (2, 1));
    }

    #[tokio::test]
    async fn a_failed_save_leaves_an_existing_file_alone() {
        let viewer = ViewerToolset::new(None, None);
        let _web =
            FakeViewer::open_link_as_web_viewer(&open_web(&viewer).await, Some("web".into())).await;
        viewer.reconnect_before_call("viewer_save_screenshot").await;

        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("notes.md");
        std::fs::write(&path, "mine").expect("written");
        save_screenshot_to(&viewer, &path)
            .await
            .expect_err("not an image format");
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some("mine"));
    }

    #[tokio::test]
    async fn a_native_viewer_saves_its_own_screenshots() {
        let native = FakeViewer::serve_on_free_port(Some("native".into())).await;
        let viewer = ViewerToolset::new(None, None);
        viewer.connect_to(&native).await.expect("the native viewer");

        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("screenshot.png");
        save_screenshot_to(&viewer, &path).await.expect("saved");
        assert!(
            !path.exists(),
            "the fake viewer was asked to save it, and did not"
        );
    }

    #[tokio::test]
    async fn a_server_started_for_one_viewer_opens_no_web_viewer() {
        let viewer = ViewerToolset::new(None, Some(ViewerId::from("own".to_owned())));
        assert!(viewer.open_web(Parameters(EmptyArgs {})).await.is_err());
        assert!(
            !viewer
                .tools()
                .iter()
                .any(|tool| tool.name == format!("{VIEWER_PREFIX}{OPEN_WEB_TOOL}"))
        );
    }

    #[tokio::test]
    async fn a_failed_reconnect_says_why() {
        let other = FakeViewer::serve_on_free_port(Some("other".into())).await;
        let viewer = ViewerToolset::new(Some(other), Some(ViewerId::from("own".to_owned())));

        let reconnect = viewer.reconnect_before_call("ui_screenshot").await;
        let failure = reconnect.failure.expect("another viewer answers");
        assert!(failure.contains("Tell the user"), "{failure}");
        assert!(!reconnect.tools_changed);

        for tool in ["viewer_connect", "viewer_disconnect"] {
            let reconnect = viewer.reconnect_before_call(tool).await;
            assert!(reconnect.failure.is_none(), "`{tool}` connects by itself");
        }
    }

    #[tokio::test]
    async fn reconnect_respects_an_explicit_disconnect() {
        let endpoint = FakeViewer::serve_on_free_port(None).await;
        let viewer = ViewerToolset::new(Some(endpoint), None);
        viewer.disconnected_by_agent.store(true, Ordering::Relaxed);
        viewer.reconnect_if_needed().await;
        assert!(viewer.conn.lock().is_none());
    }

    #[tokio::test]
    async fn a_viewer_without_viewer_control_gets_an_actionable_error() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map(|addr| addr.port())
            .expect("a free port");
        let endpoint = Url::parse(&format!("http://127.0.0.1:{port}")).expect("a valid URL");

        let err = ViewerToolset::new(None, None)
            .connect_to(&endpoint)
            .await
            .expect_err("nothing listens on the port");
        assert!(
            err.contains("refused"),
            "The error keeps its root cause, not just \"transport error\": {err}"
        );
        assert!(
            err.contains("Is a viewer started with the `rerun` command running there?"),
            "The error says how to fix it: {err}"
        );
        assert!(
            err.ends_with(&format!("\n- Endpoint: {endpoint}")),
            "The endpoint is the last detail: {err}"
        );
    }

    #[test]
    fn instructions_name_available_tools() {
        let tools = ViewerToolset::new(None, None).tools();
        let names = crate::tests::backticked_names(INSTRUCTIONS)
            .filter(|name| name.starts_with(VIEWER_PREFIX));
        for name in names {
            assert!(
                tools.iter().any(|tool| tool.name == name),
                "unknown tool: {name}"
            );
        }
    }
}
