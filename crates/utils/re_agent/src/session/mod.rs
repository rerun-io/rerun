//! The state of one agent session: the connection, the transcript, and whatever the agent
//! is currently waiting on (a permission answer, structured user input, a login).
//!
//! No egui in here, so a host can drive it from any UI or from a headless test.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use agent_client_protocol_schema::v1::{
    AuthMethod, AuthMethodId, ContentBlock, CreateElicitationRequest, CreateElicitationResponse,
    ElicitationAction, ElicitationMode, ElicitationScope, ImageContent, PermissionOption,
    PermissionOptionId, PermissionOptionKind, PromptCapabilities, RequestPermissionOutcome,
    RequestPermissionRequest, RequestPermissionResponse, SelectedPermissionOutcome,
    SessionConfigId, SessionConfigOptionValue, SessionId, SessionUpdate, StopReason, TextContent,
    ToolCallId, ToolCallStatus, ToolKind,
};

use re_agent_tools::AgentToolbox;
use re_async::{AsyncRuntimeHandle, UiWaker};
use web_time::Instant;

use crate::agent_harness::McpStdioServer;
use crate::backend::{AgentCommand, AgentConnection, AgentEvent, LineDirection, SessionOrigin};
use crate::elicitation::response_note;
use crate::error::{AgentError, AgentErrorSource, FailedRequest, McpStartupFailure};
use crate::reports::{McpStartupReport, SessionReports};
use crate::responder::{AgentStoppedWaiting, Responder};
use crate::settings::AgentLaunch;
use crate::startup::{AgentBackendKind, StartupOutcome, StartupStart};
use crate::transcript::{ToolCallState, Transcript, TranscriptItem, message_text, truncate_bytes};
use crate::turn::{TurnOutcome, TurnReport, TurnStart, describe_failed_tool_call};

const MAX_LOG_LINES: usize = 500;

/// How many of the last stderr lines may explain why the agent exited.
const EXIT_REASON_STDERR_LINES: usize = 10;

/// A stderr line can be huge (e.g. minified JSON), but the exit reason is shown in a narrow panel.
const MAX_EXIT_REASON_DETAIL_BYTES: usize = 300;

/// Why [`AgentSession::start`] could not start an agent.
#[derive(Debug, thiserror::Error)]
enum StartError {
    #[cfg(not(agent_harness_backend))]
    #[error("Agent subprocesses are not supported on this platform")]
    HarnessUnsupported,

    #[error(transparent)]
    ModelApi(crate::ModelApiError),

    #[error("This host cannot run a model-API agent: it has no async runtime")]
    NoAsyncRuntime,
}

/// An image the user attached to a prompt, already encoded as `mime_type`.
#[derive(Clone, Debug)]
pub struct PromptImage {
    /// The encoded image, as `mime_type` describes it.
    ///
    /// Shared, because the transcript, the queue and the renderer all hold the same image, and
    /// a screenshot runs to megabytes.
    pub bytes: Arc<[u8]>,

    /// The MIME type of `bytes`, e.g. `image/png`.
    pub mime_type: re_media_type::MediaType,

    /// Width and height of the encoded image, in pixels.
    pub resolution: [usize; 2],
}

/// What a single prompt carries: the text as typed, and any images attached to it.
#[derive(Clone, Debug, Default)]
pub struct Prompt {
    /// The prompt as typed.
    pub text: String,

    /// Images attached to it.
    pub images: Vec<PromptImage>,
}

impl From<String> for Prompt {
    fn from(text: String) -> Self {
        Self {
            text,
            images: Vec::new(),
        }
    }
}

impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

/// Where we are in the lifetime of an agent connection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// No agent running.
    #[default]
    Idle,

    /// Agent spawned, waiting for initialize and session start.
    Connecting {
        /// What the agent is doing, as text to show to the user.
        status_text: String,
    },

    /// Session open. Prompts can be sent.
    Ready,

    /// The agent went away. The transcript stays until the next start.
    Disconnected { reason: String },
}

/// A permission request the user has not answered yet. The agent is blocked until they do.
pub struct PendingPermission {
    /// What the agent wants to do, and the options the user can pick from.
    pub request: RequestPermissionRequest,

    /// `None` for requests injected by tests; answering them is a no-op.
    responder: Option<Responder<RequestPermissionResponse>>,
}

impl PendingPermission {
    fn answer(self, option_id: Option<PermissionOptionId>) -> Result<(), AgentStoppedWaiting> {
        let Self {
            request: _,
            responder,
        } = self;
        let outcome = match option_id {
            Some(option_id) => {
                RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option_id))
            }
            None => RequestPermissionOutcome::Cancelled,
        };
        match responder {
            Some(responder) => responder.respond(RequestPermissionResponse::new(outcome)),
            None => Ok(()),
        }
    }
}

/// Identifies a [`PendingElicitation`], for the UI to key its drafts by.
///
/// Distinct from the JSON-RPC request ID, and unique across sessions, so a cached draft cannot
/// attach to a question of another session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElicitationId(u64);

impl ElicitationId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A structured question awaiting an explicit user answer, independent of tool permissions.
///
/// Questions are never auto-approved. Dropping an unanswered request responds with cancellation.
pub struct PendingElicitation {
    pub id: ElicitationId,

    /// The agent's question message and requested input schema.
    pub request: CreateElicitationRequest,

    /// Absent for injected UI fixtures or after the response has been consumed.
    responder: Option<Responder<CreateElicitationResponse>>,
}

impl PendingElicitation {
    fn answer(mut self, response: CreateElicitationResponse) -> Result<(), AgentStoppedWaiting> {
        // Consume the responder before sending so that Drop cannot send a second response on error.
        match self.responder.take() {
            Some(responder) => responder.respond(response),
            None => Ok(()),
        }
    }
}

impl Drop for PendingElicitation {
    fn drop(&mut self) {
        if let Some(responder) = self.responder.take()
            && let Err(err) =
                responder.respond(CreateElicitationResponse::new(ElicitationAction::Cancel))
        {
            re_log::debug!("Failed to cancel elicitation request: {err}");
        }
    }
}

/// The agent refused to open a session until the user logs in.
pub struct AuthPrompt {
    /// Ways to log in, as offered by the agent. Empty if the agent offered none.
    pub methods: Vec<AuthMethod>,

    /// The agent's own explanation of why login is needed.
    pub message: String,
}

/// One line the agent wrote to stderr, or one JSON-RPC line when protocol logging is on.
pub struct LogLine {
    /// Whether the line went to the agent or came from it.
    pub direction: LineDirection,

    /// The raw line, without its trailing newline.
    pub line: String,
}

/// What the host started the agent with.
#[derive(Default)]
struct LaunchContext {
    /// MCP definitions supplied by the host when this session was started.
    mcp_servers: Vec<McpStdioServer>,

    /// Markdown sent ahead of the first prompt, so the agent knows where it is running.
    preamble: Option<String>,

    /// Read-only tool calls that stay inside these directories are allowed without asking.
    /// The host put them there for the agent to read, e.g. skills.
    readable_directories: Vec<PathBuf>,

    /// Directories the preamble asked the agent to stay out of. Touching them is reported in
    /// [`TurnReport::off_limits_paths`], never blocked.
    off_limits_directories: Vec<PathBuf>,

    /// Working directory the agent process was started in, which its relative paths are against.
    cwd: PathBuf,

    /// The host's tools. Calls that reach them through [`AgentToolbox::mcp_server_name`] and that
    /// need no approval there are allowed without asking.
    toolbox: Option<Arc<dyn AgentToolbox>>,
}

/// How [`LaunchContext::preamble`] reaches the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PreambleDelivery {
    /// Sent as an extra text block before the user's first prompt.
    #[default]
    FirstPrompt,

    /// Delivered via ACP `session/new` / `session/load` `systemPrompt` (`append` mode).
    SessionSystemPrompt,
}

/// What the agent reported about itself, and what was asked of it.
#[derive(Default)]
struct AgentInfo {
    /// Whose API a model-API agent calls. `None` for an agent harness.
    model_api_provider: Option<crate::ModelApiProvider>,

    /// The session the agent opened, once it has.
    session_id: Option<SessionId>,

    name: Option<String>,
    implementation_id: Option<String>,

    /// The version the agent reported, which is ours for a model-API agent.
    version: Option<String>,

    auth: Option<AuthPrompt>,

    /// What the agent accepts in a prompt, as it reported on initialization. An agent that takes
    /// no images gets the paths of files instead — see [`AgentSession::send_prompt`].
    prompt_capabilities: PromptCapabilities,

    /// Whether the harness already received [`LaunchContext::preamble`] via `systemPrompt`.
    preamble_delivery: PreambleDelivery,
}

/// Questions from the agent that wait on the user.
#[derive(Default)]
struct PendingRequests {
    permissions: Vec<PendingPermission>,
    elicitations: Vec<PendingElicitation>,

    /// Reject questions racing with cancellation until another prompt or session starts.
    cancel_requested: bool,
}

/// Prompts, and the turns they start.
#[derive(Default)]
struct Turns {
    /// Prompts typed while a turn was running. Sent one per turn, in order.
    queue: VecDeque<Prompt>,

    prompts_sent: usize,

    /// The turn started by the last prompt, until the agent finishes it.
    current: Option<TurnStart>,
}

/// Images written out for an agent that cannot take them inline.
#[cfg(agent_harness_backend)]
#[derive(Default)]
struct ImageFiles {
    /// Deleting it with the session is the point: the files are only meant to outlive the prompt
    /// that names them.
    dir: Option<tempfile::TempDir>,

    /// Images written to [`Self::dir`] so far, so their file names stay unique.
    written: usize,
}

/// What a loaded session replayed of its history.
#[derive(Default)]
struct History {
    /// The agent is replaying it, so its prompts must be added to the transcript.
    replaying: bool,

    /// How many transcript items it filled, at the start of the transcript.
    len: usize,
}

/// Everything the UI needs to know about the running agent, updated by [`Self::poll_events`].
#[derive(Default)]
pub struct AgentSession {
    connection: Option<AgentConnection>,
    phase: Phase,
    transcript: Transcript,
    log: VecDeque<LogLine>,
    auto_approve: bool,
    launch: LaunchContext,
    agent: AgentInfo,
    requests: PendingRequests,
    turns: Turns,

    /// The start of the agent, until the session opens or the agent goes away.
    startup: Option<StartupStart>,

    /// The history of an earlier session that is being loaded.
    history: History,

    /// Since the host last called [`Self::take_reports`].
    reports: SessionReports,

    #[cfg(agent_harness_backend)]
    images: ImageFiles,
}

impl Drop for AgentSession {
    fn drop(&mut self) {
        // Pending elicitations cancel themselves on drop, and the connection shuts the agent down.
        for pending in self.requests.permissions.drain(..) {
            pending.answer(None).ok();
        }
    }
}

impl AgentSession {
    /// Starts whichever kind of agent `launch` describes.
    ///
    /// A model-API agent runs on `async_runtime`, and fails to start without one.
    /// `waker` is woken whenever new events arrive, so that the UI can
    /// call [`Self::poll_events`].
    ///
    /// Dropping the session shuts the agent down and cancels its pending requests.
    pub fn start(
        launch: AgentLaunch,
        async_runtime: Option<&AsyncRuntimeHandle>,
        waker: UiWaker,
    ) -> Self {
        let mut session = Self::default();
        let connection = match launch {
            AgentLaunch::AgentHarness(config) => {
                session.startup = Some(StartupStart::new(AgentBackendKind::AgentHarness));
                session.phase = Phase::Connecting {
                    status_text: format!("Starting {}…", config.command.display()),
                };
                session.launch.mcp_servers = config.mcp_servers.clone();
                session.launch.preamble = config.preamble.clone();
                session.launch.readable_directories = config.additional_directories.clone();
                session.launch.off_limits_directories = config.off_limits_directories.clone();
                session.launch.cwd = config.cwd.clone();
                cfg_select! {
                    agent_harness_backend => Ok(crate::agent_harness::spawn(*config, waker)),
                    _ => {{
                        drop((config, waker));
                        Err(StartError::HarnessUnsupported)
                    }}
                }
            }
            AgentLaunch::ModelApi(config) => {
                session.startup = Some(StartupStart::new(AgentBackendKind::ModelApi));
                session.agent.model_api_provider = Some(config.provider);
                session.phase = Phase::Connecting {
                    status_text: format!("Connecting to {}…", config.model),
                };
                match async_runtime {
                    Some(async_runtime) => {
                        crate::model_api_backend::spawn(config, async_runtime, waker)
                            .map_err(StartError::ModelApi)
                    }
                    None => Err(StartError::NoAsyncRuntime),
                }
            }
        };
        match connection {
            Ok(connection) => session.connection = Some(connection),
            Err(err) => {
                let reason = err.to_string();
                session.report_error(reason.clone());
                session.phase = Phase::Disconnected { reason };
                session.finish_startup(StartupOutcome::Failed);
            }
        }
        session
    }

    /// Ends the session and returns every report that the host has not taken yet,
    /// including the running turn, reported as aborted.
    pub fn into_reports(mut self) -> SessionReports {
        self.finish_turn(TurnOutcome::Aborted, "Stopped");
        self.finish_startup(StartupOutcome::Stopped);
        std::mem::take(&mut self.reports)
    }

    /// Answer every permission request with the first "allow" option, without asking.
    /// Meant for unattended runs; the agent gets to do anything it asks for.
    pub fn set_auto_approve(&mut self, auto_approve: bool) {
        self.auto_approve = auto_approve;
    }

    /// The host's tools, for judging an agent harness' permission requests to call them over MCP.
    /// See [`AgentToolbox::mcp_server_name`].
    pub fn set_toolbox(&mut self, toolbox: Option<Arc<dyn AgentToolbox>>) {
        self.launch.toolbox = toolbox;
    }

    /// See [`Self::set_auto_approve`].
    pub fn auto_approve(&self) -> bool {
        self.auto_approve
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn is_connected(&self) -> bool {
        self.connection.is_some()
    }

    /// A session is open and the agent is idle.
    pub fn is_ready(&self) -> bool {
        self.phase == Phase::Ready && self.turns.current.is_none()
    }

    pub fn turn_in_progress(&self) -> bool {
        self.turns.current.is_some()
    }

    /// Whether the user has sent a prompt and no turn is running.
    ///
    /// A cancelled or failed turn counts as finished.
    pub fn has_finished_turn(&self) -> bool {
        !self.turn_in_progress()
            && self
                .transcript
                .items
                .iter()
                .any(|entry| matches!(entry.item, TranscriptItem::User(_)))
    }

    /// Whether a replayed prompt block is the preamble we sent ahead of the first prompt.
    ///
    /// Compared by its first line only, since the rest can differ between viewer runs, e.g. the
    /// viewer's address.
    ///
    /// Whitespace is collapsed first, since some agents (e.g. Codex) do that to the prompt they
    /// derive a session title from.
    fn is_preamble(&self, text: &str) -> bool {
        let collapse = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        self.launch
            .preamble
            .as_deref()
            .and_then(|preamble| preamble.lines().next())
            .map(collapse)
            .is_some_and(|first_line| {
                !first_line.is_empty() && collapse(text).starts_with(&first_line)
            })
    }

    fn push_agent_error(
        &mut self,
        request: FailedRequest,
        message: String,
        api_key_rejected: bool,
    ) {
        let AgentInfo {
            model_api_provider,
            name,
            version,
            ..
        } = &self.agent;
        let source = match *model_api_provider {
            Some(provider) => AgentErrorSource::ModelApi { provider },
            None => AgentErrorSource::Agent {
                name: name.clone(),
                version: version.clone(),
            },
        };
        self.transcript.push_agent_error(AgentError {
            source,
            request,
            message,
            api_key_rejected,
        });
    }

    /// The prompt to send again after it failed, and the transcript index of its error.
    ///
    /// Only the error that ended the last turn qualifies: an earlier prompt has been superseded,
    /// and only an idle session can take the prompt again.
    pub fn retryable_prompt(&self) -> Option<(usize, &Prompt)> {
        if !self.is_ready() {
            return None;
        }
        let items = &self.transcript.items;
        let error_index = items.iter().rposition(|entry| {
            matches!(
                &entry.item,
                TranscriptItem::AgentError(error) if error.request == FailedRequest::Prompt
            )
        })?;
        let user_index = items
            .iter()
            .rposition(|entry| matches!(entry.item, TranscriptItem::User(_)))?;
        if error_index < user_index {
            return None;
        }
        Some((error_index, items.get(user_index)?.item.user_prompt()?))
    }

    /// What the agent calls itself, once it has told us.
    pub fn agent_name(&self) -> Option<&str> {
        self.agent.name.as_deref()
    }

    /// The implementation identifier from the ACP handshake, independent of its display title.
    pub fn agent_implementation_id(&self) -> Option<&str> {
        self.agent.implementation_id.as_deref()
    }

    /// The running agent's self-reported version, rather than a separately installed CLI's version.
    pub fn agent_version(&self) -> Option<&str> {
        self.agent.version.as_deref()
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    /// The id the agent gave the session, once it is open.
    ///
    /// Pass it as [`crate::AgentHarnessConfig::session_to_load`] to continue the session later.
    pub fn session_id(&self) -> Option<&SessionId> {
        self.agent.session_id.as_ref()
    }

    /// The working directory of an agent harness. Agents find a session to load by it.
    pub fn cwd(&self) -> &Path {
        &self.launch.cwd
    }

    /// Directories the host put there for the agent to read, e.g. skills.
    pub fn readable_directories(&self) -> &[PathBuf] {
        &self.launch.readable_directories
    }

    /// How many items at the start of the transcript were replayed from a loaded session.
    ///
    /// They carry the time of the replay, not of the original messages.
    pub fn history_len(&self) -> usize {
        self.history.len
    }

    pub fn auth(&self) -> Option<&AuthPrompt> {
        self.agent.auth.as_ref()
    }

    pub fn pending_permissions(&self) -> &[PendingPermission] {
        &self.requests.permissions
    }

    /// Questions awaiting a response, in arrival order.
    ///
    /// Polling removes requests withdrawn by the agent.
    pub fn pending_elicitations(&self) -> &[PendingElicitation] {
        &self.requests.elicitations
    }

    /// The agent is blocked on the user: a login, a permission request, or a question.
    pub fn is_waiting_on_user(&self) -> bool {
        self.agent.auth.is_some()
            || !self.requests.permissions.is_empty()
            || !self.requests.elicitations.is_empty()
    }

    /// The tool call is blocked on the user: a permission request or a question names it.
    ///
    /// A login, or a question that names no tool call, could belong to any running call, so
    /// those count for all of them.
    pub fn is_tool_call_waiting_on_user(&self, id: &ToolCallId) -> bool {
        let permission = self
            .requests
            .permissions
            .iter()
            .any(|pending| pending.request.tool_call.tool_call_id == *id);
        let question = self.requests.elicitations.iter().any(|pending| {
            elicitation_tool_call(&pending.request).is_none_or(|tool_call| tool_call == id)
        });
        self.agent.auth.is_some() || permission || question
    }

    pub fn log(&self) -> &VecDeque<LogLine> {
        &self.log
    }

    /// Why the agent exited.
    ///
    /// The agent usually explains it on stderr, so that is quoted as a detail.
    fn exit_reason(&self) -> re_error::StructuredError {
        let last_lines: Vec<String> = self
            .log
            .iter()
            .rev()
            .filter(|log_line| log_line.direction == LineDirection::Stderr)
            .map(|log_line| strip_ansi_escapes(&log_line.line).trim().to_owned())
            .filter(|line| !line.is_empty())
            .take(EXIT_REASON_STDERR_LINES)
            .collect();
        // Agents often print warnings after the error, e.g. Node's deprecation warnings.
        // Errors from long before the exit are not why it exited, hence only the last few lines.
        let explanation = last_lines
            .iter()
            .find(|line| reports_failure(line))
            .or_else(|| last_lines.first());

        let mut reason = re_error::StructuredError::from_summary("The agent exited");
        if let Some(explanation) = explanation {
            reason.add_detail(truncate_bytes(explanation, MAX_EXIT_REASON_DETAIL_BYTES));
        }
        reason
    }

    /// Shows an error inline in the transcript.
    pub fn report_error(&mut self, message: impl Into<String>) {
        self.transcript.push_note(message, true);
    }

    /// Whether the agent takes images in a prompt, as it reported on initialization.
    ///
    /// It is not a precondition of [`Self::send_prompt`]: an agent that says no gets
    /// file paths instead. A UI can still use it to say which of the two will happen.
    pub fn accepts_images(&self) -> bool {
        self.agent.prompt_capabilities.image
    }

    /// Sends `prompt`, or queues it if a turn is running.
    ///
    /// An agent that reported no image support gets each image written to a temporary directory
    /// and named in the prompt text instead, because a stray `ContentBlock::Image` is a protocol
    /// violation, while a path costs the agent one read.
    ///
    /// Returns `false` if the prompt was not sent because the agent is not ready.
    #[must_use]
    pub fn send_prompt(&mut self, prompt: Prompt) -> bool {
        if (prompt.text.trim().is_empty() && prompt.images.is_empty()) || self.phase != Phase::Ready
        {
            return false;
        }
        if self.turns.current.is_some() {
            self.turns.queue.push_back(prompt);
            return true;
        }
        if self.connection.is_none() {
            return false;
        }

        let (prompt_text, image_blocks, unsaved) = self.attach_images(&prompt.text, &prompt.images);
        // The transcript shows the prompt as typed, not `prompt_text`: the file paths appended
        // for an agent that cannot take images inline are plumbing, and the images themselves
        // are in the transcript entry.
        self.begin_turn(prompt);
        self.requests.cancel_requested = false;
        if 0 < unsaved {
            // The image is in the transcript either way, so without this the user would think
            // the agent got something it never did.
            let what = if unsaved == 1 {
                "An image".to_owned()
            } else {
                format!("{unsaved} images")
            };
            self.transcript.push_note(
                format!("{what} could not be saved for the agent to read"),
                true,
            );
        }

        // Fall back to prepending the preamble to the first prompt when the backend has not
        // already received it as a session system prompt.
        let mut blocks = Vec::new();
        if self.turns.prompts_sent == 0
            && self.agent.preamble_delivery == PreambleDelivery::FirstPrompt
            && let Some(preamble) = &self.launch.preamble
            && !preamble.is_empty()
        {
            blocks.push(ContentBlock::Text(TextContent::new(preamble.clone())));
        }
        if !prompt_text.is_empty() {
            blocks.push(ContentBlock::Text(TextContent::new(prompt_text)));
        }
        blocks.extend(image_blocks);
        self.turns.prompts_sent += 1;

        if let Some(connection) = &self.connection {
            connection.send(AgentCommand::Prompt(blocks));
        }
        true
    }

    /// Turns `images` into what the prompt carries: the text to send, the blocks to append, and
    /// how many images never reached the agent because they could not be written to disk.
    #[cfg_attr(
        not(agent_harness_backend),
        expect(
            clippy::needless_pass_by_ref_mut,
            reason = "only an agent harness takes images as files, which needs `&mut self`"
        )
    )]
    fn attach_images(
        &mut self,
        text: &str,
        images: &[PromptImage],
    ) -> (String, Vec<ContentBlock>, usize) {
        use std::fmt::Write as _;

        let mut prompt_text = text.to_owned();
        let mut blocks = Vec::new();
        let mut for_files = Vec::new();

        for image in images {
            if self.agent.prompt_capabilities.image {
                let data = base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    &image.bytes,
                );
                blocks.push(ContentBlock::Image(ImageContent::new(
                    data,
                    image.mime_type.to_string(),
                )));
            } else {
                for_files.push(image);
            }
        }

        let (paths, unsaved) = cfg_select! {
            agent_harness_backend => {{
                let mut paths = Vec::new();
                let mut unsaved = 0;
                for image in for_files {
                    match self.write_image(image) {
                        Some(path) => paths.push(path),
                        None => unsaved += 1,
                    }
                }
                (paths, unsaved)
            }}
            // The web has no file system to hand images over through.
            _ => (Vec::<PathBuf>::new(), for_files.len()),
        };

        if !paths.is_empty() {
            prompt_text
                .push_str("\n\nThe user pasted the following image(s). Read them if they matter:");
            for path in paths {
                _ = write!(prompt_text, "\n- `{}`", path.display());
            }
        }

        (prompt_text, blocks, unsaved)
    }

    /// Writes `image` into the session's image directory, for an agent that cannot take it inline.
    ///
    /// The directory is added to the readable ones, so reading back what the user just pasted
    /// does not raise a permission prompt.
    #[cfg(agent_harness_backend)]
    fn write_image(&mut self, image: &PromptImage) -> Option<PathBuf> {
        if self.images.dir.is_none() {
            match tempfile::Builder::new()
                .prefix("rerun-agent-images")
                .tempdir()
            {
                Ok(dir) => {
                    self.launch
                        .readable_directories
                        .push(dir.path().to_path_buf());
                    self.images.dir = Some(dir);
                }
                Err(err) => {
                    re_log::warn!("Could not create a directory for pasted images: {err}");
                    return None;
                }
            }
        }
        let dir = self.images.dir.as_ref()?.path();

        self.images.written += 1;
        let extension = image.mime_type.image_extension().unwrap_or("png");
        let path = dir.join(format!("pasted-{}.{extension}", self.images.written));
        match std::fs::write(&path, &image.bytes) {
            Ok(()) => Some(path),
            Err(err) => {
                re_log::warn!(?path, "Could not save a pasted image: {err}");
                None
            }
        }
    }

    /// Prompts waiting for the current turn to finish, in the order they will be sent.
    pub fn queued_prompts(&self) -> &VecDeque<Prompt> {
        &self.turns.queue
    }

    /// Takes a prompt out of the queue, e.g. to put it back into the input.
    pub fn remove_queued(&mut self, index: usize) -> Option<Prompt> {
        self.turns.queue.remove(index)
    }

    /// Empties the queue. Call before [`Self::cancel`], so stopping the agent does not
    /// let the next queued prompt start a new turn.
    pub fn take_queued(&mut self) -> Vec<Prompt> {
        self.turns.queue.drain(..).collect()
    }

    /// Drains what the session reported since the last call.
    pub fn take_reports(&mut self) -> SessionReports {
        std::mem::take(&mut self.reports)
    }

    /// Reports how the start of the agent ended, unless it already did.
    fn finish_startup(&mut self, outcome: StartupOutcome) {
        let Some(startup) = self.startup.take() else {
            return;
        };
        let model = (outcome == StartupOutcome::Ready)
            .then(|| self.transcript.current_model().map(str::to_owned))
            .flatten();
        self.reports
            .startups
            .push(startup.finish(self.agent.name.clone(), model, outcome));
    }

    fn begin_turn(&mut self, prompt: Prompt) {
        let text = prompt.text.clone();
        self.transcript.push_user(prompt);
        self.turns.current = Some(TurnStart::new(text, self.transcript.items.len()));
    }

    fn note_waiting(&mut self) {
        let waiting = self.is_waiting_on_user();
        if let Some(turn) = &mut self.turns.current {
            turn.set_waiting(waiting, Instant::now());
        }
    }

    /// Closes the current turn, if any, and queues its report.
    ///
    /// Tool calls the agent never finished are failed with `unfinished_reason` first,
    /// so the report counts them.
    fn finish_turn(&mut self, outcome: TurnOutcome, unfinished_reason: &str) {
        let Some(turn) = self.turns.current.take() else {
            return;
        };
        self.transcript
            .fail_unfinished_tool_calls(unfinished_reason);
        let working_time = turn.working_time(Instant::now());
        let TurnStart {
            prompt,
            started,
            transcript_start,
            permissions_requested,
            permissions_rejected,
            ..
        } = turn;

        let items = self
            .transcript
            .items
            .iter()
            .skip(transcript_start)
            .map(|entry| &entry.item);
        let mut tool_calls = 0;
        let mut failed_tool_calls = Vec::new();
        let mut off_limits_paths = BTreeSet::new();
        let mut errors = Vec::new();
        let mut response = String::new();
        for item in items {
            match item {
                TranscriptItem::ToolCall(call) => {
                    tool_calls += 1;
                    if call.status == ToolCallStatus::Failed {
                        failed_tool_calls.push(describe_failed_tool_call(call));
                    }
                    off_limits_paths.extend(paths_within(
                        call,
                        &self.launch.cwd,
                        &self.launch.off_limits_directories,
                    ));
                }
                TranscriptItem::Note { text, is_error } if *is_error => errors.push(text.clone()),
                TranscriptItem::AgentError(error) => errors.push(error.message.clone()),
                TranscriptItem::Agent { content, .. } => {
                    let text = message_text(content);
                    if !text.trim().is_empty() {
                        response = text;
                    }
                }
                TranscriptItem::User { .. }
                | TranscriptItem::McpStartupFailure(_)
                | TranscriptItem::Note { .. } => {}
            }
        }
        let off_limits_paths: Vec<PathBuf> = off_limits_paths.into_iter().collect();
        if let Some(turn_id) = transcript_start
            .checked_sub(1)
            .and_then(|index| self.transcript.turn_id(index))
        {
            self.transcript.set_turn_duration(turn_id, working_time);
        }

        if !off_limits_paths.is_empty() {
            re_log::warn!(
                "The agent was asked to stay out of {} but touched {}",
                display_paths(&self.launch.off_limits_directories),
                display_paths(&off_limits_paths)
            );
        }

        self.reports.turns.push(TurnReport {
            agent: self.agent.name.clone(),
            model: self.transcript.current_model().map(str::to_owned),
            prompt,
            duration: started.elapsed(),
            outcome,
            response,
            tool_calls,
            tokens_used: self.transcript.usage.as_ref().map(|usage| usage.used),
            token_limit: self.transcript.usage.as_ref().map(|usage| usage.size),
            failed_tool_calls,
            off_limits_paths,
            error_msgs: errors,
            permissions_requested,
            permissions_rejected,
        });
    }

    /// Cancels the current turn, including pending permission and elicitation requests.
    pub fn cancel(&mut self) {
        self.requests.cancel_requested = true;
        if let Some(connection) = &self.connection {
            connection.send(AgentCommand::Cancel);
        }
        for pending in self.requests.permissions.drain(..) {
            pending.answer(None).ok();
        }
        self.requests.elicitations.clear();
        self.note_waiting();
    }

    /// Asks the agent to change a session setting; its confirmed value arrives in a config update.
    pub fn set_config_option(
        &self,
        config_id: SessionConfigId,
        value: impl Into<SessionConfigOptionValue>,
    ) {
        if let Some(connection) = &self.connection {
            connection.send(AgentCommand::SetConfigOption {
                config_id,
                value: value.into(),
            });
        }
    }

    pub fn authenticate(&mut self, method_id: AuthMethodId) {
        if let Some(connection) = &self.connection {
            connection.send(AgentCommand::Authenticate(method_id));
            self.agent.auth = None;
        }
        self.note_waiting();
    }

    /// Answers the pending permission request at `index` with the given option,
    /// or cancels it when `option_id` is `None`.
    pub fn answer_permission(&mut self, index: usize, option_id: Option<PermissionOptionId>) {
        if index < self.requests.permissions.len() {
            let pending = self.requests.permissions.remove(index);
            let allowed = option_id.as_ref().is_some_and(|option_id| {
                pending
                    .request
                    .options
                    .iter()
                    .any(|option| option.option_id == *option_id && allows(option.kind))
            });
            if !allowed && let Some(turn) = &mut self.turns.current {
                turn.permissions_rejected += 1;
            }
            if let Err(err) = pending.answer(option_id) {
                self.report_error(format!("Failed to answer permission request: {err}"));
            }
        }
        self.note_waiting();
    }

    /// Responds to a pending question and records its answer in the transcript.
    ///
    /// The caller must validate accepted content against the request's schema.
    /// Unknown or already-answered IDs are ignored.
    pub fn answer_elicitation(&mut self, id: ElicitationId, response: CreateElicitationResponse) {
        if let Some(index) = self
            .requests
            .elicitations
            .iter()
            .position(|pending| pending.id == id)
        {
            let pending = self.requests.elicitations.remove(index);
            let note = response_note(&pending.request, &response);
            match pending.answer(response) {
                Ok(()) => self.transcript.push_note(note, false),
                Err(err) => self.report_error(format!("Failed to answer question: {err}")),
            }
        }
        self.note_waiting();
    }

    fn push_elicitation(
        &mut self,
        request: CreateElicitationRequest,
        responder: Option<Responder<CreateElicitationResponse>>,
    ) {
        let pending = PendingElicitation {
            id: ElicitationId::next(),
            request,
            responder,
        };
        if self.requests.cancel_requested {
            return;
        }
        if matches!(pending.request.mode, ElicitationMode::Form(_)) {
            self.requests.elicitations.push(pending);
        } else {
            // Even unadvertised modes need a terminal response; leaving them pending blocks the agent.
            if let Err(err) =
                pending.answer(CreateElicitationResponse::new(ElicitationAction::Decline))
            {
                re_log::debug!("Failed to decline unsupported elicitation request: {err}");
            }
        }
    }

    /// Applies everything the agent sent since the last call. Call once per frame.
    pub fn poll_events(&mut self) {
        self.requests.permissions.retain(|pending| {
            pending
                .responder
                .as_ref()
                .is_none_or(|responder| !responder.is_cancelled())
        });
        self.requests.elicitations.retain(|pending| {
            pending
                .responder
                .as_ref()
                .is_none_or(|responder| !responder.is_cancelled())
        });
        self.note_waiting();
        let Some(connection) = &self.connection else {
            return;
        };
        let events: Vec<AgentEvent> = connection.poll_events().collect();
        for event in events {
            self.handle_event(event);
        }
        self.note_waiting();
    }

    /// Direct access to the transcript, for tests that script a conversation.
    #[cfg(feature = "testing")]
    pub fn transcript_mut(&mut self) -> &mut Transcript {
        &mut self.transcript
    }

    /// Pretends a turn is running, without an agent. For UI tests.
    #[cfg(feature = "testing")]
    pub fn begin_test_turn(&mut self) {
        self.requests.cancel_requested = false;
        self.turns.current = Some(TurnStart::testing(self.transcript.items.len()));
    }

    /// Adds a permission request that no agent is waiting on. For UI tests.
    #[cfg(feature = "testing")]
    pub fn push_test_permission_request(&mut self, request: RequestPermissionRequest) {
        self.transcript
            .apply_tool_call_update(request.tool_call.clone());
        self.requests.permissions.push(PendingPermission {
            request,
            responder: None,
        });
    }

    /// Injects a question with no waiting agent.
    ///
    /// Submitted answers are still recorded in the transcript.
    #[cfg(feature = "testing")]
    pub fn push_test_elicitation_request(&mut self, request: CreateElicitationRequest) {
        self.push_elicitation(request, None);
    }

    /// Applies one event as if it came from the agent. Useful for replaying recorded sessions.
    pub fn handle_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::Status(status_text) => {
                if self.phase != Phase::Ready {
                    self.phase = Phase::Connecting { status_text };
                }
            }
            AgentEvent::Initialized {
                agent_info,
                capabilities,
                ..
            } => {
                self.agent.version = agent_info.as_ref().map(|info| info.version.clone());
                self.agent.implementation_id = agent_info.as_ref().map(|info| info.name.clone());
                self.agent.name = agent_info.map(|info| info.title.unwrap_or(info.name));
                self.agent.prompt_capabilities = capabilities.prompt_capabilities;
                self.agent.preamble_delivery =
                    if capabilities.session_capabilities.system_prompt.is_some() {
                        PreambleDelivery::SessionSystemPrompt
                    } else {
                        PreambleDelivery::FirstPrompt
                    };
            }
            AgentEvent::LoadingSession => {
                self.phase = Phase::Connecting {
                    status_text: "Loading session…".to_owned(),
                };
                self.transcript = Transcript::default();
                self.history = History {
                    replaying: true,
                    len: 0,
                };
            }
            AgentEvent::SessionStarted {
                session_id,
                config_options,
                origin,
            } => {
                let was_replaying = std::mem::take(&mut self.history.replaying);
                if origin == SessionOrigin::Loaded {
                    // A turn the earlier run quit in the middle of never finishes.
                    self.transcript
                        .fail_unfinished_tool_calls("Interrupted when the conversation was closed");
                    self.history.len = self.transcript.items.len();
                    self.turns.prompts_sent = self
                        .transcript
                        .items
                        .iter()
                        .filter(|entry| entry.item.user_prompt().is_some())
                        .count();
                } else if was_replaying {
                    // The agent knows nothing of what it replayed before failing.
                    self.transcript = Transcript::default();
                    self.transcript.push_note(
                        "The agent could not continue the earlier conversation, so this is a new one",
                        false,
                    );
                }
                self.agent.session_id = Some(session_id);
                self.transcript.config_options = config_options;
                self.agent.auth = None;
                self.phase = Phase::Ready;
                self.finish_startup(StartupOutcome::Ready);
            }
            AgentEvent::AuthRequired { methods, message } => {
                self.history.replaying = false;
                self.phase = Phase::Connecting {
                    status_text: "Waiting for login".to_owned(),
                };
                self.agent.auth = Some(AuthPrompt { methods, message });
                if let Some(startup) = &mut self.startup {
                    startup.auth_required = true;
                }
            }
            AgentEvent::Update(update) => {
                if let Some(failure) =
                    McpStartupFailure::from_update(&update, &self.launch.mcp_servers)
                {
                    self.reports.mcp_startup_failures.push(McpStartupReport {
                        agent: self.agent.name.clone(),
                        failure: failure.clone(),
                    });
                    if let Some(note) = failure.replaced_by_agent_config_note() {
                        self.transcript.push_note(note, false);
                    } else {
                        self.transcript.push_mcp_startup_failure(failure);
                    }
                } else if let SessionUpdate::SessionInfoUpdate(info) = &update
                    && let agent_client_protocol_schema::MaybeUndefined::Value(title) = &info.title
                    && self.is_preamble(title)
                {
                    // Agents that name a session after its first prompt would name it after our
                    // preamble, so we derive the title ourselves instead.
                } else if let SessionUpdate::UserMessageChunk(chunk) = &update {
                    // Live prompts are added as they are sent, so only a replayed history needs
                    // the agent's copy.
                    if self.history.replaying
                        && let ContentBlock::Text(TextContent { text, .. }) = &chunk.content
                        && !self.is_preamble(text)
                    {
                        self.transcript.push_replayed_user_text(text);
                    }
                } else {
                    self.transcript.apply(update);
                }
            }
            AgentEvent::PermissionRequest { request, responder } => {
                self.transcript
                    .apply_tool_call_update(request.tool_call.clone());
                let pending = PendingPermission {
                    request,
                    responder: Some(responder),
                };
                if self.requests.cancel_requested {
                    pending.answer(None).ok();
                    return;
                }
                let is_harmless = self
                    .transcript
                    .tool_call(&pending.request.tool_call.tool_call_id)
                    .is_some_and(|call| {
                        is_read_within(call, &self.launch.readable_directories)
                            || self.launch.toolbox.as_deref().is_some_and(|toolbox| {
                                is_toolbox_call_without_approval(
                                    call,
                                    toolbox,
                                    &self.launch.mcp_servers,
                                )
                            })
                    });
                if (self.auto_approve || is_harmless)
                    && let Some(option) = allow_option(&pending.request.options)
                {
                    let option_id = option.option_id.clone();
                    pending.answer(Some(option_id)).ok();
                } else {
                    if let Some(turn) = &mut self.turns.current {
                        turn.permissions_requested += 1;
                    }
                    self.requests.permissions.push(pending);
                }
            }
            AgentEvent::ElicitationRequest { request, responder } => {
                self.push_elicitation(request, Some(responder));
            }
            AgentEvent::TurnFinished(result) => {
                self.requests.elicitations.clear();
                let outcome = match result {
                    Ok(StopReason::Cancelled) => {
                        self.transcript.push_note("Cancelled", false);
                        TurnOutcome::Cancelled
                    }
                    Ok(StopReason::MaxTokens) => {
                        self.transcript
                            .push_note("Stopped: token limit reached", false);
                        TurnOutcome::Truncated
                    }
                    Ok(StopReason::MaxTurnRequests) => {
                        self.transcript
                            .push_note("Stopped: too many tool calls", false);
                        TurnOutcome::Truncated
                    }
                    Ok(StopReason::Refusal) => {
                        self.transcript
                            .push_note("The agent declined to continue", false);
                        TurnOutcome::Refused
                    }
                    Ok(_) => TurnOutcome::Completed,
                    Err(err) => {
                        let api_key_rejected = matches!(
                            &err,
                            crate::TurnError::ModelApi(err) if err.is_api_key_rejected()
                        );
                        self.push_agent_error(
                            FailedRequest::Prompt,
                            err.to_string(),
                            api_key_rejected,
                        );
                        TurnOutcome::Error
                    }
                };
                let cancelled = outcome == TurnOutcome::Cancelled;
                self.finish_turn(outcome, "Cancelled");
                if !cancelled && let Some(next) = self.turns.queue.pop_front() {
                    let sent = self.send_prompt(next);
                    re_log::debug_assert!(
                        sent,
                        "the session is ready and queued prompts are not empty"
                    );
                }
            }
            AgentEvent::Log { direction, line } => {
                re_log::trace!("agent {direction:?}: {line}");
                if self.log.len() == MAX_LOG_LINES {
                    self.log.pop_front();
                }
                self.log.push_back(LogLine { direction, line });
            }
            AgentEvent::Error(err) => self.push_agent_error(FailedRequest::Other, err, false),
            AgentEvent::Disconnected => {
                self.finish_turn(TurnOutcome::Aborted, "The agent exited before finishing");
                self.finish_startup(StartupOutcome::Exited);
                self.phase = Phase::Disconnected {
                    reason: self.exit_reason().to_string(),
                };
                self.connection = None;
                self.requests.permissions.clear();
                self.requests.elicitations.clear();
            }
        }
    }
}

fn allows(kind: PermissionOptionKind) -> bool {
    matches!(
        kind,
        PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways
    )
}

/// The option that lets the tool call proceed, preferring a one-off allow.
fn allow_option(options: &[PermissionOption]) -> Option<&PermissionOption> {
    options
        .iter()
        .find(|option| option.kind == PermissionOptionKind::AllowOnce)
        .or_else(|| options.iter().find(|option| allows(option.kind)))
}

/// Whether `call` goes to a tool of `toolbox` through the MCP server the host supplied for it,
/// and `toolbox` would run that call without approval.
///
/// The tool is named by the call's title, `mcp__<server>__<tool>`, as Claude Code reports it.
fn is_toolbox_call_without_approval(
    call: &ToolCallState,
    toolbox: &dyn AgentToolbox,
    mcp_servers: &[McpStdioServer],
) -> bool {
    let Some(server) = toolbox.mcp_server_name() else {
        return false;
    };
    if !mcp_servers.iter().any(|supplied| supplied.name == server) {
        return false;
    }
    let Some(tool) = call
        .title
        .strip_prefix("mcp__")
        .and_then(|rest| rest.strip_prefix(server))
        .and_then(|rest| rest.strip_prefix("__"))
    else {
        return false;
    };
    let no_arguments = serde_json::Map::new();
    let arguments = call
        .raw_input
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .unwrap_or(&no_arguments);
    !toolbox.requires_approval(tool, arguments)
}

/// Whether `call` only reads or searches, and every path it touches is inside `directories`.
///
/// Paths come from the call's locations and from every path-shaped string in its raw input.
/// A call without any known path is not considered contained, and neither is one that carries
/// a relative path: that resolves against the agent's working directory, which is the user's
/// project and not ours to hand out.
fn is_read_within(call: &ToolCallState, directories: &[PathBuf]) -> bool {
    if !matches!(call.kind, ToolKind::Read | ToolKind::Search) {
        return false;
    }

    let mut paths = tool_call_paths(call).peekable();
    paths.peek().is_some() && paths.all(|path| is_within(path, directories))
}

/// Every path the call names, from its reported locations and its path-shaped input strings.
///
/// The agent decides what it puts in either, so this is a best effort: a path the agent does not
/// report, or one a shell assembles from a variable or a glob, is not seen here.
fn tool_call_paths(call: &ToolCallState) -> impl Iterator<Item = &Path> {
    let mut strings = Vec::new();
    if let Some(input) = &call.raw_input {
        collect_strings(input, &mut strings);
    }
    let input_paths = strings.into_iter().flat_map(path_like_words);
    let location_paths = call
        .locations
        .iter()
        .map(|location| location.path.as_path());

    std::iter::chain(location_paths, input_paths)
        .collect::<Vec<_>>()
        .into_iter()
}

/// Every string anywhere in `value`, since a tool's arguments nest: an edit carries its path one
/// object down, and an MCP tool decides its own shape.
fn collect_strings<'a>(value: &'a serde_json::Value, out: &mut Vec<&'a str>) {
    match value {
        serde_json::Value::String(string) => out.push(string),
        serde_json::Value::Array(values) => {
            for value in values {
                collect_strings(value, out);
            }
        }
        serde_json::Value::Object(map) => {
            for value in map.values() {
                collect_strings(value, out);
            }
        }
        _ => {}
    }
}

/// `a, b, c`, for naming a set of paths in a log message.
fn display_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `path` made absolute against `cwd` and lexically normalized.
///
/// Lexical only: nothing is read from disk, so a path that does not exist still resolves, and a
/// symlink is left as written. `..` is popped rather than refused, because a caller reporting
/// what already happened wants to know where the path landed.
fn resolve_against(cwd: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        cwd.join(path)
    };
    let mut resolved = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            component => resolved.push(component),
        }
    }
    resolved
}

/// Paths the call touched that lie inside `directories`, whatever kind of tool it is.
///
/// Unlike [`is_read_within`] this covers writes and shell commands too: the point is to notice
/// that a directory was touched at all, not to decide whether it was harmless. For the same
/// reason it resolves a path against `cwd` instead of refusing it for being relative: a report
/// that silently drops `src/lib.rs` says the directory went untouched when it did not.
fn paths_within<'a>(
    call: &'a ToolCallState,
    cwd: &Path,
    directories: &'a [PathBuf],
) -> Vec<PathBuf> {
    if directories.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<PathBuf> = tool_call_paths(call)
        .map(|path| resolve_against(cwd, path))
        .filter(|path| {
            directories
                .iter()
                .any(|directory| path.starts_with(directory))
        })
        .collect();
    hits.sort();
    hits.dedup();
    hits
}

/// Every path-shaped word in `value`.
///
/// A tool's input is not always one path per field: a shell command arrives as a single string,
/// so `cat /home/me/rerun/src/lib.rs` has to be read word by word or the path in it is never
/// seen. A one-word value yields itself, which is the ordinary `file_path` case.
///
/// Shell quoting and punctuation are trimmed off the ends, so a quoted path still matches. What
/// this cannot see is a path the shell assembles, from a variable or a glob.
fn path_like_words(value: &str) -> impl Iterator<Item = &Path> {
    value
        .split_whitespace()
        .map(|word| word.trim_matches(|c| matches!(c, '\'' | '"' | '`' | ',' | ';' | '(' | ')')))
        .filter(|word| looks_like_path(word))
        .map(Path::new)
}

/// Whether `value` names a file or directory, rather than a search pattern, a flag, or a word.
///
/// A bare word is ambiguous, so it is left to the caller's other checks; anything with a
/// separator or a dot-segment is treated as a path and must then pass [`is_within`].
fn looks_like_path(value: &str) -> bool {
    value.contains('/') || value.contains('\\') || value == "." || value == ".."
}

/// Whether `path` is an absolute path inside one of `directories`, without `..` that could
/// escape it.
fn is_within(path: &Path, directories: &[PathBuf]) -> bool {
    let has_parent_dir = path
        .components()
        .any(|component| component == Component::ParentDir);
    path.is_absolute()
        && !has_parent_dir
        && directories
            .iter()
            .any(|directory| path.starts_with(directory))
}

/// The tool call a question is about, if the agent says.
fn elicitation_tool_call(request: &CreateElicitationRequest) -> Option<&ToolCallId> {
    let scope = match &request.mode {
        ElicitationMode::Form(form) => &form.scope,
        ElicitationMode::Url(url) => &url.scope,
        _ => return None,
    };
    match scope {
        ElicitationScope::Session(session) => session.tool_call_id.as_ref(),
        _ => None,
    }
}

/// Whether a stderr line reports a failure, e.g. `error: …`, `TypeError: …`, or a Rust panic.
///
/// Matches whole words, so that `0 errors` or `errorHandler.js` do not count.
fn reports_failure(line: &str) -> bool {
    line.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .any(|word| {
            word.ends_with("error")
                || word.ends_with("exception")
                || matches!(word.as_str(), "fatal" | "panic" | "panicked")
        })
}

/// Removes terminal escape sequences, e.g. the colors of a CLI's error message.
fn strip_ansi_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI, e.g. colors: ends at its first char in `@`..=`~`.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC, e.g. hyperlinks and window titles: ends at BEL or `ESC \`.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            // Character set selection, e.g. `ESC ( B` from `tput sgr0`.
            Some('(' | ')' | '*' | '+') => {
                chars.next();
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests;
