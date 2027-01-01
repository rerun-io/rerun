//! The backend that runs the agent loop itself, calling a model provider's API
//! directly through `rig-core`.

use std::sync::Arc;

use agent_client_protocol_schema::v1::{
    AgentCapabilities, ConfigOptionUpdate, ContentBlock, ContentChunk, ImageContent,
    Implementation, PermissionOption, PermissionOptionKind, PromptCapabilities,
    RequestPermissionOutcome, RequestPermissionRequest, SessionConfigId, SessionConfigOption,
    SessionConfigOptionCategory, SessionConfigOptionValue, SessionConfigSelectOption,
    SessionConfigValueId, SessionId, SessionUpdate, StopReason, TextContent,
    ToolCall as AcpToolCall, ToolCallId, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
    ToolKind,
};
use base64::Engine as _;
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use futures::future::Either;
use re_agent_tools::{AgentToolbox, ToolOutput};
use re_async::{AsyncRuntimeHandle, UiWaker};
use rig_core::DynModel;
use rig_core::catalog::Catalog;
use rig_core::completion::{
    AssistantContent, CompletionRequest, CompletionResponse, FinishReason, Message,
    ProviderToolDefinition, ToolDefinition as RigTool,
};
use rig_core::message::{
    DocumentSourceKind, Image, ImageMediaType, MimeType as _, ToolCall, ToolName, ToolResult,
    ToolResultContent, UserContent,
};
use rig_core::operation::Completion;
use rig_core::streaming::{Item, StreamEvent};

use crate::AgentProfileId;
use crate::Responder;
use crate::backend::{
    AgentCommand, AgentConnection, AgentEvent, EventSender, SessionOrigin, TurnError,
};

/// The id of the model selector the backend offers as a session config option.
const MODEL_CONFIG_ID: &str = "model";
const EFFORT_CONFIG_ID: &str = "effort";
const DEFAULT_EFFORT: &str = crate::Effort::DEFAULT;

/// Why a model-API agent could not start, or could not finish a turn.
#[derive(Debug, thiserror::Error)]
pub enum ModelApiError {
    /// The HTTP client that requests are sent through could not be created.
    #[error("Failed to create an HTTP client: {err}")]
    HttpClient { err: reqwest::Error },

    /// The provider reply says that the model failed.
    #[error("The model failed: {message}")]
    Model { message: String },

    /// The request to the provider failed, or its reply could not be read.
    #[error("{}", describe_provider_error(err))]
    Provider { err: Box<rig_core::ProviderError> },
}

impl ModelApiError {
    /// Whether the provider rejected the API key.
    pub fn is_api_key_rejected(&self) -> bool {
        match self {
            Self::Provider { err } => err
                .provider_response_status()
                .is_some_and(|status| status == reqwest::StatusCode::UNAUTHORIZED),
            Self::HttpClient { .. } | Self::Model { .. } => false,
        }
    }
}

/// The id of the one session the backend runs.
const SESSION_ID: &str = "model-api";

/// The permission option that lets a tool call run.
const ALLOW_OPTION_ID: &str = "allow";

/// The permission option that refuses a tool call.
const REJECT_OPTION_ID: &str = "reject";

/// The most model replies one prompt can lead to. Every reply after the first answers tool
/// results, so this bounds how long a model stuck calling tools keeps going (and spending).
/// Viewer tasks take a handful of calls; this leaves ample room for longer ones.
const MAX_REPLIES_PER_TURN: usize = 50;

/// How many tool result images the model is sent, newest first. Every request resends the whole
/// history, so older screenshots are replaced with [`PRUNED_IMAGE_PLACEHOLDER`] to bound its cost.
const MAX_IMAGES_IN_HISTORY: usize = 3;

/// What a pruned tool result image is replaced with.
const PRUNED_IMAGE_PLACEHOLDER: &str =
    "[screenshot removed to save context; take a new one if needed]";

// Anthropic's hosted tool types are the tool name plus the date of that version. A version never
// changes once released, but newer models can reject older versions, so check these when adding
// a model to `ModelApiProvider::models`.

/// <https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool>
const ANTHROPIC_CODE_EXECUTION: &str = "code_execution_20260521";

/// <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool>
const ANTHROPIC_WEB_FETCH: &str = "web_fetch_20260209";

/// <https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool>
const ANTHROPIC_WEB_SEARCH: &str = "web_search_20260209";

// OpenAI's hosted tool types have no versions.

/// <https://platform.openai.com/docs/guides/tools-code-interpreter>
const OPENAI_CODE_INTERPRETER: &str = "code_interpreter";

/// <https://platform.openai.com/docs/guides/tools-web-search>
const OPENAI_WEB_SEARCH: &str = "web_search";

/// A tool that Anthropic runs on its own servers.
#[derive(Clone, Copy)]
enum AnthropicHostedTool {
    CodeExecution,
    WebFetch,
    WebSearch,
}

impl AnthropicHostedTool {
    fn definition(self) -> ProviderToolDefinition {
        let (tool_type, name) = match self {
            Self::CodeExecution => (ANTHROPIC_CODE_EXECUTION, "code_execution"),
            Self::WebFetch => (ANTHROPIC_WEB_FETCH, "web_fetch"),
            Self::WebSearch => (ANTHROPIC_WEB_SEARCH, "web_search"),
        };
        ProviderToolDefinition::new(tool_type).with_config("name", serde_json::Value::from(name))
    }
}

/// A one-line message for a failed provider request, for the user to read.
///
/// A provider reply is summarized from its HTTP status and the `error.message` in its body,
/// which is where both the Anthropic and the `OpenAI` APIs put the human-readable part.
fn describe_provider_error(err: &rig_core::ProviderError) -> String {
    if err.provider_response().is_none() {
        return format!("The model request failed: {err}");
    }

    let summary = match err.provider_response_status() {
        None => "The model request failed".to_owned(),
        Some(status) => match status {
            http::StatusCode::UNAUTHORIZED => "The API key was rejected".to_owned(),
            http::StatusCode::FORBIDDEN => "The API key is not allowed to do this".to_owned(),
            http::StatusCode::TOO_MANY_REQUESTS => {
                "The model API is rate limiting requests".to_owned()
            }
            _ if status.is_server_error() => {
                format!("The model API had an internal error ({})", status.as_u16())
            }
            _ => format!("The model request failed with {status}"),
        },
    };

    let details = err
        .provider_response_json()
        .ok()
        .flatten()
        .and_then(|json| {
            json.pointer("/error/message")
                .and_then(|message| message.as_str())
                .map(str::to_owned)
        })
        .or_else(|| {
            err.provider_response_body()
                .map(|body| body.trim().to_owned())
        })
        .filter(|details| !details.is_empty());

    match details {
        Some(details) => format!("{summary}: {}", crate::truncate_bytes(&details, 300)),
        None => format!("{summary}."),
    }
}

/// Why a tool call failed. The message is sent back to the model, so that it can correct itself.
#[derive(Debug, thiserror::Error)]
enum ToolCallError {
    #[error("The user declined this tool call")]
    Declined,

    #[error("The arguments are not valid JSON: {details}")]
    InvalidArguments { details: String },

    #[error(transparent)]
    Tool(Box<dyn std::error::Error + Send + Sync>),

    #[error("There is no tool named {name:?}")]
    UnknownTool { name: String },
}

/// An API key for a model API backend: never empty, and without surrounding whitespace.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiKey(…)")
    }
}

impl ApiKey {
    /// Parses a key as typed or read from the environment. `None` if it is blank.
    pub fn new(text: &str) -> Option<Self> {
        let key = text.trim();
        (!key.is_empty()).then(|| Self(key.to_owned()))
    }
}

/// A model provider whose API the backend calls directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelApiProvider {
    Anthropic,
    OpenAi,
}

impl ModelApiProvider {
    /// Every provider, in the order the setup screen lists them.
    pub const ALL: [Self; 2] = [Self::Anthropic, Self::OpenAi];

    /// The agent profile that calls this provider's API.
    pub fn profile_id(self) -> AgentProfileId {
        match self {
            Self::Anthropic => AgentProfileId::ANTHROPIC_API,
            Self::OpenAi => AgentProfileId::OPENAI_API,
        }
    }

    /// The API key from [`Self::api_key_env_var`], or `None` if it is unset or blank.
    pub fn api_key_from_env(self) -> Option<ApiKey> {
        ApiKey::new(&std::env::var(self.api_key_env_var()).ok()?)
    }

    /// Human-readable name, e.g. for the panel title.
    pub fn name(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
        }
    }

    /// The environment variable the API key is read from.
    pub fn api_key_env_var(self) -> &'static str {
        match self {
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::OpenAi => "OPENAI_API_KEY",
        }
    }

    /// Where the user creates an API key for this provider.
    ///
    /// An API key is billed by usage, separately from any chat subscription, which cannot be
    /// used here.
    pub fn api_key_url(self) -> &'static str {
        match self {
            Self::Anthropic => "https://platform.claude.com/settings/keys",
            Self::OpenAi => "https://platform.openai.com/api-keys",
        }
    }

    /// The model a new session starts with, unless the user has picked another.
    pub fn default_model(self) -> &'static str {
        self.model(crate::ModelCategory::default())
    }

    /// The model of `category` that this provider offers, or else its default model.
    pub fn model(self, category: crate::ModelCategory) -> &'static str {
        let models = self.models();
        let preferred = |category: crate::ModelCategory| -> Option<&'static str> {
            crate::model_recommendation::preferred_model_id(models, &category.preferences())
        };
        preferred(category)
            .or_else(|| preferred(crate::ModelCategory::default()))
            .or_else(|| models.first().copied())
            .unwrap_or_default()
    }

    /// The definitions of the `hosted` tools that this provider runs on its own servers during
    /// a reply. Web access that way also works in the browser, where a fetch of our own would be
    /// stopped by CORS.
    fn hosted_tool_definitions(self, hosted: HostedTools) -> Vec<ProviderToolDefinition> {
        let HostedTools {
            code_execution,
            web_fetch,
            web_search,
        } = hosted;
        let mut tools = Vec::new();
        match self {
            Self::Anthropic => {
                if code_execution {
                    tools.push(AnthropicHostedTool::CodeExecution.definition());
                }
                if web_fetch {
                    tools.push(AnthropicHostedTool::WebFetch.definition());
                }
                if web_search {
                    tools.push(AnthropicHostedTool::WebSearch.definition());
                }
            }
            Self::OpenAi => {
                if code_execution {
                    tools.push(
                        ProviderToolDefinition::new(OPENAI_CODE_INTERPRETER)
                            .with_config("container", serde_json::json!({ "type": "auto" })),
                    );
                }
                // OpenAI has no fetch-only tool: `web_search` both searches and opens pages.
                if web_fetch || web_search {
                    tools.push(ProviderToolDefinition::new(OPENAI_WEB_SEARCH));
                }
            }
        }
        tools
    }

    fn efforts(self, model: &str) -> Vec<rig_core::completion::Effort> {
        let vendor = match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
        };
        Catalog::builtin()
            .resolve(&format!("{vendor}/{model}"))
            .ok()
            .and_then(|resolved| {
                resolved
                    .spec
                    .reasoning
                    .levels()
                    .map(<[rig_core::completion::Effort]>::to_vec)
            })
            .unwrap_or_default()
    }

    /// Models offered in the model selector, best first. Includes [`Self::default_model`].
    pub fn models(self) -> &'static [&'static str] {
        match self {
            Self::Anthropic => &[
                rig_core::providers::anthropic::CLAUDE_OPUS_5_5,
                rig_core::providers::anthropic::CLAUDE_SONNET_5_5,
                rig_core::providers::anthropic::CLAUDE_HAIKU_4_5,
            ],
            Self::OpenAi => &[
                rig_core::providers::openai::GPT_5_2,
                rig_core::providers::openai::GPT_5_6_TERRA,
            ],
        }
    }
}

/// Which tools the model provider runs on its own servers during a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HostedTools {
    /// Run code in the provider's sandbox, e.g. for math, statistics, or plots.
    ///
    /// The sandbox has no direct access to the viewer, but the model can put anything from the
    /// conversation into its code. The provider bills its use.
    pub code_execution: bool,

    /// Read web pages.
    ///
    /// `OpenAI` has one tool for both web options, which is on if either is.
    pub web_fetch: bool,

    /// Search the web.
    ///
    /// `OpenAI` has one tool for both web options, which is on if either is.
    pub web_search: bool,
}

impl Default for HostedTools {
    fn default() -> Self {
        Self {
            code_execution: false,
            web_fetch: true,
            web_search: true,
        }
    }
}

impl HostedTools {
    /// Nothing hosted: the model can only use the tools the viewer gives it.
    pub const NONE: Self = Self {
        code_execution: false,
        web_fetch: false,
        web_search: false,
    };
}

/// Everything needed to run an agent loop against a model API.
#[derive(Clone)]
pub struct ModelApiConfig {
    /// Whose API to call.
    pub provider: ModelApiProvider,

    /// Sent to the provider with every request. Never logged.
    pub api_key: ApiKey,

    /// The model to start with. The user can switch to another from the model selector.
    pub model: String,

    pub effort: Option<crate::Effort>,

    /// Sent as the system prompt of every request.
    pub system_prompt: Option<String>,

    /// The tools the provider runs for the model on its own servers.
    pub hosted_tools: HostedTools,

    /// The tools the agent may call. `None` means it can only chat.
    pub toolbox: Option<Arc<dyn AgentToolbox>>,
}

impl std::fmt::Debug for ModelApiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            provider,
            api_key: _,
            model,
            effort,
            system_prompt,
            hosted_tools,
            toolbox,
        } = self;
        f.debug_struct("ModelApiConfig")
            .field("provider", provider)
            .field("model", model)
            .field("effort", effort)
            .field("system_prompt", system_prompt)
            .field("hosted_tools", hosted_tools)
            .field("toolbox", &toolbox.is_some())
            .finish_non_exhaustive()
    }
}

impl ModelApiConfig {
    /// The provider-hosted tools every request offers.
    fn provider_tools(&self) -> Vec<ProviderToolDefinition> {
        self.provider.hosted_tool_definitions(self.hosted_tools)
    }

    fn model(&self, http: &reqwest::Client, model: &str) -> DynModel<Completion> {
        let Self {
            provider, api_key, ..
        } = self;
        let http = rig_reqwest::ReqwestClient::from(http.clone());
        match provider {
            ModelApiProvider::Anthropic => {
                rig_core::providers::anthropic::wire::AnthropicConfig::new(api_key.0.clone())
                    .connect(http)
                    .completion(model)
                    .erase()
            }
            ModelApiProvider::OpenAi => {
                rig_core::providers::openai::OpenAIConfig::new(api_key.0.clone())
                    .connect(http)
                    .responses(model)
                    .erase()
            }
        }
    }
}

/// The HTTP client every model of a session sends through.
///
/// Natively it uses the TLS crypto provider of `re_tls`.
/// In the browser it goes through `fetch`, and Anthropic only answers a browser that says it
/// knows the key is exposed to the page.
fn http_client() -> Result<reqwest::Client, ModelApiError> {
    let builder = cfg_select! {
        target_arch = "wasm32" => {{
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(
                "anthropic-dangerous-direct-browser-access",
                reqwest::header::HeaderValue::from_static("true"),
            );
            reqwest::Client::builder().default_headers(headers)
        }}
        _ => {{
            re_tls::install_default_crypto_provider();
            reqwest::Client::builder()
        }}
    };
    builder
        .build()
        .map_err(|err| ModelApiError::HttpClient { err })
}

/// Starts an agent loop on `async_runtime` that calls the provider's API directly.
///
/// `waker` is woken after every event so the UI can repaint. Dropping the connection stops the
/// loop, cancelling any turn in progress.
pub fn spawn(
    config: ModelApiConfig,
    async_runtime: &AsyncRuntimeHandle,
    waker: UiWaker,
) -> Result<AgentConnection, ModelApiError> {
    let http = http_client()?;
    let (connection, command_rx, events) = AgentConnection::new(waker);

    let provider_config = config.clone();
    let make_model = move |model: &str| provider_config.model(&http, model);
    async_runtime.spawn_future(async move {
        run(config, make_model, command_rx, &events).await;
        events.send(AgentEvent::Disconnected);
    });

    Ok(connection)
}

/// The model the session sends its turns to, and how to build another one.
struct ModelSelection<F> {
    provider: ModelApiProvider,
    make_model: F,
    id: String,
    model: DynModel<Completion>,

    effort: Option<rig_core::completion::Effort>,
}

impl<F: Fn(&str) -> DynModel<Completion>> ModelSelection<F> {
    fn new(
        provider: ModelApiProvider,
        make_model: F,
        id: String,
        effort: Option<&crate::Effort>,
    ) -> Self {
        let model = make_model(&id);
        let mut selection = Self {
            provider,
            make_model,
            id,
            model,
            effort: None,
        };
        selection.effort = effort.and_then(|effort| selection.offered_effort(effort));
        selection
    }

    fn offered_effort(&self, effort: &crate::Effort) -> Option<rig_core::completion::Effort> {
        self.provider
            .efforts(&self.id)
            .into_iter()
            .find(|level| level.as_str() == effort.0)
    }

    fn config_options(&self) -> Vec<SessionConfigOption> {
        let mut models: Vec<SessionConfigSelectOption> = self
            .provider
            .models()
            .iter()
            .map(|model| SessionConfigSelectOption::new(*model, *model))
            .collect();
        if !self.provider.models().contains(&self.id.as_str()) {
            models.insert(
                0,
                SessionConfigSelectOption::new(self.id.clone(), self.id.clone()),
            );
        }
        let mut options = vec![
            SessionConfigOption::select(
                SessionConfigId::new(MODEL_CONFIG_ID),
                "Model",
                SessionConfigValueId::new(self.id.clone()),
                models,
            )
            .category(SessionConfigOptionCategory::Model),
        ];
        let levels = self.provider.efforts(&self.id);
        if !levels.is_empty() {
            let choices = std::iter::chain(
                std::iter::once(SessionConfigSelectOption::new(DEFAULT_EFFORT, "Default")),
                levels.iter().map(|level| {
                    SessionConfigSelectOption::new(level.as_str(), effort_name(*level))
                }),
            )
            .collect::<Vec<_>>();
            let current = self.effort.map_or(DEFAULT_EFFORT, |level| level.as_str());
            options.push(
                SessionConfigOption::select(
                    SessionConfigId::new(EFFORT_CONFIG_ID),
                    "Effort",
                    SessionConfigValueId::new(current),
                    choices,
                )
                .category(SessionConfigOptionCategory::ThoughtLevel),
            );
        }
        options
    }

    /// Switches the model or the effort. An effort the new model does not offer
    /// falls back to the provider's default.
    fn set_config_option(
        &mut self,
        config_id: &SessionConfigId,
        value: &SessionConfigOptionValue,
        events: &EventSender,
    ) {
        let Some(value) = value.as_value_id() else {
            events.send(AgentEvent::Error(format!(
                "Expected a select value for session option: {config_id:?}"
            )));
            return;
        };
        match config_id.0.as_ref() {
            MODEL_CONFIG_ID => {
                self.id = value.0.to_string();
                self.model = (self.make_model)(&self.id);
                self.effort = self
                    .effort
                    .filter(|level| self.provider.efforts(&self.id).contains(level));
            }
            EFFORT_CONFIG_ID if value.0.as_ref() == DEFAULT_EFFORT => {
                self.effort = None;
            }
            EFFORT_CONFIG_ID => {
                let Some(level) = self.offered_effort(&crate::Effort::from(value)) else {
                    events.send(AgentEvent::Error(format!(
                        "{} does not offer the effort {value:?}",
                        self.id
                    )));
                    return;
                };
                self.effort = Some(level);
            }
            _ => {
                events.send(AgentEvent::Error(format!(
                    "Unknown session option: {config_id:?}"
                )));
                return;
            }
        }
        events.send(AgentEvent::Update(SessionUpdate::ConfigOptionUpdate(
            ConfigOptionUpdate::new(self.config_options()),
        )));
    }
}

fn effort_name(level: rig_core::completion::Effort) -> &'static str {
    match level {
        rig_core::completion::Effort::Minimal => "Minimal",
        rig_core::completion::Effort::Low => "Low",
        rig_core::completion::Effort::Medium => "Medium",
        rig_core::completion::Effort::High => "High",
        rig_core::completion::Effort::XHigh => "Extra high",
        rig_core::completion::Effort::Max => "Max",
        _ => level.as_str(),
    }
}

/// Serves commands until shut down. `make_model` builds the model a model id names.
async fn run(
    config: ModelApiConfig,
    make_model: impl Fn(&str) -> DynModel<Completion>,
    mut command_rx: UnboundedReceiver<AgentCommand>,
    events: &EventSender,
) {
    let mut selection = ModelSelection::new(
        config.provider,
        make_model,
        config.model.clone(),
        config.effort.as_ref(),
    );
    let provider_tools = config.provider_tools();
    let mut history: Vec<Message> = Vec::new();

    events.send(AgentEvent::Initialized {
        agent_info: Some(Implementation::new(
            config.provider.name(),
            env!("CARGO_PKG_VERSION"),
        )),
        capabilities: Box::new(
            AgentCapabilities::new().prompt_capabilities(PromptCapabilities::new().image(true)),
        ),
        auth_methods: Vec::new(),
    });
    events.send(AgentEvent::SessionStarted {
        session_id: SessionId::new(SESSION_ID),
        config_options: selection.config_options(),
        origin: SessionOrigin::New,
    });

    while let Some(command) = command_rx.next().await {
        match command {
            AgentCommand::Prompt(blocks) => {
                history.push(Message::User {
                    content: blocks.into_iter().map(user_content).collect(),
                });

                // Applied once the turn is over, so that a turn runs on one model throughout.
                let mut config_changes = Vec::new();
                let result = {
                    let mut turn = std::pin::pin!(run_turn(
                        selection.model.clone(),
                        selection.effort,
                        config.system_prompt.as_deref(),
                        config.toolbox.as_deref(),
                        &provider_tools,
                        &mut history,
                        events,
                    ));
                    loop {
                        match futures::future::select(turn.as_mut(), command_rx.next()).await {
                            Either::Left((result, _)) => break result,
                            Either::Right((None | Some(AgentCommand::Shutdown), _)) => return,
                            Either::Right((Some(AgentCommand::Cancel), _)) => {
                                break Ok(StopReason::Cancelled);
                            }
                            Either::Right((
                                Some(AgentCommand::SetConfigOption { config_id, value }),
                                _,
                            )) => {
                                config_changes.push((config_id, value));
                            }
                            Either::Right((Some(AgentCommand::Prompt(_)), _)) => {
                                events.send(AgentEvent::Error(
                                    "Dropped a prompt sent while the agent was still answering"
                                        .to_owned(),
                                ));
                            }
                            Either::Right((Some(command @ AgentCommand::Authenticate(_)), _)) => {
                                re_log::debug!(
                                    "Ignoring {command:?}: not supported by this backend"
                                );
                            }
                        }
                    }
                };
                events.send(AgentEvent::TurnFinished(
                    result.map_err(TurnError::ModelApi),
                ));

                for (config_id, value) in config_changes {
                    selection.set_config_option(&config_id, &value, events);
                }
            }

            AgentCommand::SetConfigOption { config_id, value } => {
                selection.set_config_option(&config_id, &value, events);
            }

            // A running turn handles its own cancellation; between turns, nothing runs.
            AgentCommand::Cancel => {}

            AgentCommand::Authenticate(_) => {
                re_log::debug!("Ignoring {command:?}: not supported by this backend");
            }

            AgentCommand::Shutdown => return,
        }
    }
}

/// Runs one turn: asks the model, runs the tools it calls, and repeats until it stops calling
/// tools.
///
/// Adds replies and tool results to `history` as they arrive, including when the turn fails or
/// is cancelled.
async fn run_turn(
    model: DynModel<Completion>,
    effort: Option<rig_core::completion::Effort>,
    system_prompt: Option<&str>,
    toolbox: Option<&dyn AgentToolbox>,
    provider_tools: &[ProviderToolDefinition],
    history: &mut Vec<Message>,
    events: &EventSender,
) -> Result<StopReason, ModelApiError> {
    let tools = toolbox.map(rig_tools).unwrap_or_default();

    for _ in 0..MAX_REPLIES_PER_TURN {
        prune_old_tool_images(history, MAX_IMAGES_IN_HISTORY);
        let reply = stream_reply(
            &model,
            effort,
            system_prompt,
            &tools,
            provider_tools,
            history,
            events,
        )
        .await?;
        let calls: Vec<ToolCall> = reply.tool_calls().cloned().collect();
        history.extend(reply.message());

        if calls.is_empty() {
            if is_paused(&reply) {
                continue;
            }
            let stop_reason = match reply.finish_reason() {
                Some(FinishReason::Length) => StopReason::MaxTokens,
                Some(FinishReason::ContentFilter) => StopReason::Refusal,
                _ => StopReason::EndTurn,
            };
            return Ok(stop_reason);
        }

        // Every call needs a result in provider history, even if cancellation interrupts it.
        let results = calls.iter().map(|call| UserContent::ToolResult(ToolResult {
            call: call.id.clone(),
            name: call.function.name.clone(),
            content: vec![ToolResultContent::text(
                "Tool call interrupted; it may have taken effect. Check the state before retrying.",
            )],
            is_error: true,
        })).collect();
        history.push(Message::User { content: results });
        if let Some(Message::User { content: results }) = history.last_mut() {
            for (call, result) in std::iter::zip(&calls, results) {
                *result = run_tool_call(call, toolbox, events).await;
            }
        }
    }

    Ok(StopReason::MaxTurnRequests)
}

/// Whether Anthropic paused the reply because its hosted tools ran for too long.
///
/// Sending the paused reply back as it is resumes it.
fn is_paused(reply: &CompletionResponse) -> bool {
    reply
        .extras_lossy::<rig_core::providers::anthropic::extension::AnthropicExt>()
        .stop_reason
        .as_deref()
        == Some("pause_turn")
}

/// Replaces every image in a tool result, except the `keep` most recent ones, with a placeholder.
///
/// Images the user sent in a prompt are kept.
fn prune_old_tool_images(history: &mut [Message], keep: usize) {
    let tool_images = history
        .iter_mut()
        .rev()
        .filter_map(|message| match message {
            Message::User { content } => Some(content.iter_mut().rev()),
            Message::System { .. } | Message::Assistant(_) => None,
        })
        .flatten()
        .filter_map(|content| match content {
            UserContent::ToolResult(result) => Some(result.content.iter_mut().rev()),
            _ => None,
        })
        .flatten()
        .filter(|content| matches!(content, ToolResultContent::Image(_)));
    for image in tool_images.skip(keep) {
        *image = ToolResultContent::text(PRUNED_IMAGE_PLACEHOLDER);
    }
}

/// Streams one reply, forwarding text, reasoning, and hosted tool steps as they arrive.
///
/// Hosted tools run on the provider's servers within the reply, so they arrive as opaque items,
/// never as tool calls for the loop to run.
async fn stream_reply(
    model: &DynModel<Completion>,
    effort: Option<rig_core::completion::Effort>,
    system_prompt: Option<&str>,
    tools: &[Arc<RigTool>],
    provider_tools: &[ProviderToolDefinition],
    history: &[Message],
    events: &EventSender,
) -> Result<CompletionResponse, ModelApiError> {
    let mut request = CompletionRequest::from(history.to_vec())
        .tools(tools.iter().cloned())
        .provider_tools(provider_tools.to_vec());
    if let Some(system_prompt) = system_prompt {
        request = request.preamble(system_prompt);
    }
    if let Some(effort) = effort {
        request = request.reasoning(effort);
    }

    let mut stream = model
        .stream(request)
        .map_err(|err| ModelApiError::Provider { err: Box::new(err) })?;
    while let Some(item) = stream.next().await {
        match item.map_err(|err| ModelApiError::Provider { err: Box::new(err) })? {
            Item::Event(StreamEvent::Text { text, .. }) => {
                events.send(AgentEvent::Update(SessionUpdate::AgentMessageChunk(
                    text_chunk(text),
                )));
            }
            Item::Event(StreamEvent::Reasoning { text, .. }) => {
                events.send(AgentEvent::Update(SessionUpdate::AgentThoughtChunk(
                    text_chunk(text),
                )));
            }
            Item::Event(StreamEvent::End {
                content: AssistantContent::Opaque(opaque),
                ..
            }) => {
                if let Some(update) = hosted_tool_update(&opaque.item) {
                    events.send(AgentEvent::Update(update));
                }
            }
            Item::Event(_) | Item::Unknown(_) => {}
        }
    }

    let reply = stream
        .finish()
        .await
        .map_err(|err| ModelApiError::Provider { err: Box::new(err) })?;
    // A refusal also carries its explanation as the response error, but it is not a failure.
    if reply.finish_reason() != Some(FinishReason::ContentFilter)
        && let Some(message) = &reply.error
    {
        return Err(ModelApiError::Model {
            message: message.clone(),
        });
    }
    Ok(reply)
}

/// How the transcript shows a step of a provider-hosted tool. `None` for any other item.
fn hosted_tool_update(item: &serde_json::Value) -> Option<SessionUpdate> {
    let str_at = |pointer: &str| item.pointer(pointer).and_then(serde_json::Value::as_str);
    match str_at("/type")? {
        // Anthropic: a failed step is a result with an `error_code` or a nonzero `return_code`,
        // not a failed request.
        "bash_code_execution_tool_result"
        | "code_execution_tool_result"
        | "text_editor_code_execution_tool_result"
        | "web_fetch_tool_result"
        | "web_search_tool_result" => {
            let result = item
                .get("content")
                .map(HostedToolResult::from_content)
                .unwrap_or_default();
            let status = if result.failed() {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            };
            let mut fields = ToolCallUpdateFields::new().status(status);
            let output = result.output();
            if !output.is_empty() {
                fields = fields.content(output.into_iter().map(Into::into).collect::<Vec<_>>());
            }
            Some(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                ToolCallId::new(str_at("/tool_use_id")?),
                fields,
            )))
        }
        // OpenAI: one finished item per run.
        "code_interpreter_call" => {
            let status = if str_at("/status") == Some("failed") {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            };
            Some(SessionUpdate::ToolCall(
                AcpToolCall::new(ToolCallId::new(str_at("/id")?), "Run Python")
                    .kind(ToolKind::Execute)
                    .status(status)
                    .raw_input(item.get("code").cloned()),
            ))
        }
        // Anthropic: the call, answered by a later `…_tool_result` with the same id.
        "server_tool_use" => {
            let (kind, title) = match str_at("/name")? {
                "bash_code_execution" => (
                    ToolKind::Execute,
                    format!("Run `{}`", str_at("/input/command").unwrap_or_default()),
                ),
                "code_execution" => (ToolKind::Execute, "Run code".to_owned()),
                "text_editor_code_execution" => (
                    ToolKind::Edit,
                    format!(
                        "{} {} in the sandbox",
                        str_at("/input/command").unwrap_or("edit"),
                        str_at("/input/path").unwrap_or_default()
                    ),
                ),
                "web_fetch" => (
                    ToolKind::Fetch,
                    format!("Fetch {}", str_at("/input/url").unwrap_or_default()),
                ),
                "web_search" => (
                    ToolKind::Search,
                    format!(
                        "Search the web for {:?}",
                        str_at("/input/query").unwrap_or_default()
                    ),
                ),
                _ => return None,
            };
            Some(SessionUpdate::ToolCall(
                AcpToolCall::new(ToolCallId::new(str_at("/id")?), title)
                    .kind(kind)
                    .status(ToolCallStatus::InProgress)
                    .raw_input(item.get("input").cloned()),
            ))
        }
        // OpenAI: one finished item per search or page visit.
        "web_search_call" => {
            let url = str_at("/action/url").unwrap_or_default();
            let (kind, title) = match str_at("/action/type") {
                Some("open_page") => (ToolKind::Fetch, format!("Fetch {url}")),
                Some("find") => (
                    ToolKind::Search,
                    format!(
                        "Find {:?} in {url}",
                        str_at("/action/pattern").unwrap_or_default()
                    ),
                ),
                _ => (
                    ToolKind::Search,
                    format!(
                        "Search the web for {:?}",
                        str_at("/action/query").unwrap_or_default()
                    ),
                ),
            };
            let status = if str_at("/status") == Some("failed") {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            };
            Some(SessionUpdate::ToolCall(
                AcpToolCall::new(ToolCallId::new(str_at("/id")?), title)
                    .kind(kind)
                    .status(status),
            ))
        }
        _ => None,
    }
}

/// The `content` of an Anthropic hosted tool result, limited to what the transcript shows.
///
/// Other results, e.g. search results, have none of these fields: their raw form is too large
/// and partly encrypted to be worth showing.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct HostedToolResult {
    error_code: Option<String>,
    error_message: Option<String>,
    return_code: Option<i64>,
    stdout: Option<String>,
    stderr: Option<String>,
}

impl HostedToolResult {
    /// Empty if `content` is not an object, e.g. a list of search results.
    fn from_content(content: &serde_json::Value) -> Self {
        serde::Deserialize::deserialize(content).unwrap_or_default()
    }

    /// A failed step has an `error_code` or a nonzero `return_code`.
    fn failed(&self) -> bool {
        self.error_code.is_some() || self.return_code.is_some_and(|code| code != 0)
    }

    /// What the step printed or failed with, as the transcript shows it.
    fn output(&self) -> Vec<ContentBlock> {
        let Self {
            error_code,
            error_message,
            return_code,
            stdout,
            stderr,
        } = self;

        fn non_empty(text: Option<&str>) -> Option<&str> {
            text.filter(|text| !text.trim().is_empty())
        }

        let mut texts = Vec::new();
        if let Some(error_code) = non_empty(error_code.as_deref()) {
            texts.push(match non_empty(error_message.as_deref()) {
                Some(message) => format!("Failed with `{error_code}`: {message}"),
                None => format!("Failed with `{error_code}`"),
            });
        }
        if let Some(code) = return_code.filter(|&code| code != 0) {
            texts.push(format!("Exited with code {code}"));
        }
        for stream in [stdout, stderr] {
            if let Some(text) = non_empty(stream.as_deref()) {
                texts.push(code_block(text));
            }
        }
        texts
            .into_iter()
            .map(|text| ContentBlock::Text(TextContent::new(text)))
            .collect()
    }
}

/// `text` as a fenced Markdown code block whose fence no backtick run in `text` can close.
fn code_block(text: &str) -> String {
    let longest_backtick_run = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    // Markdown fences code blocks with three or more backticks.
    // The outer fence must be longer than any backtick run inside, so nothing inside can close it.
    let fence = "`".repeat(3.max(longest_backtick_run + 1));
    format!("{fence}\n{}\n{fence}", text.trim_end())
}

/// The toolbox's tools, as the model is told about them.
fn rig_tools(toolbox: &dyn AgentToolbox) -> Vec<Arc<RigTool>> {
    toolbox
        .definitions()
        .into_iter()
        .filter_map(|tool| match ToolName::new(tool.name) {
            Ok(name) => Some(Arc::new(RigTool::new(
                name,
                tool.description,
                serde_json::Value::Object(model_api_input_schema(tool.input_schema)),
            ))),
            Err(err) => {
                re_log::warn_once!("Skipping a tool without a name: {err}");
                None
            }
        })
        .collect()
}

/// The keywords that the Anthropic and `OpenAI` APIs reject at the top level of a tool's input
/// schema. They are fine nested inside a property.
const TOP_LEVEL_SCHEMA_COMBINATORS: [&str; 3] = ["allOf", "anyOf", "oneOf"];

/// Drops the [`TOP_LEVEL_SCHEMA_COMBINATORS`] a model API refuses, which would fail every request.
///
/// The constraint they express is lost to validation, so a tool must still check its arguments.
fn model_api_input_schema(
    mut schema: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    for keyword in TOP_LEVEL_SCHEMA_COMBINATORS {
        schema.remove(keyword);
    }
    schema
}

/// Runs one tool call, asking the user first if the tool needs it, and reports it in the
/// transcript. Returns the result to send back to the model.
async fn run_tool_call(
    call: &ToolCall,
    toolbox: Option<&dyn AgentToolbox>,
    events: &EventSender,
) -> UserContent {
    let id = ToolCallId::new(call.id.to_string());
    let name = call.function.name.as_str();
    let arguments = call.function.arguments.clone();
    events.send(AgentEvent::Update(SessionUpdate::ToolCall(
        AcpToolCall::new(id.clone(), name)
            .kind(ToolKind::Other)
            .status(ToolCallStatus::Pending)
            .raw_input(serde_json::Value::Object(arguments.clone())),
    )));

    let outcome = match (&call.function.invalid_arguments, toolbox) {
        (Some(invalid), _) => Err(ToolCallError::InvalidArguments {
            details: invalid.clone(),
        }),
        (None, None) => Err(ToolCallError::UnknownTool {
            name: name.to_owned(),
        }),
        (None, Some(toolbox)) => {
            if toolbox.requires_approval(name, &arguments) && !is_allowed(&id, name, events).await {
                Err(ToolCallError::Declined)
            } else {
                events.send(status_update(&id, ToolCallStatus::InProgress, Vec::new()));
                toolbox
                    .call(name, arguments)
                    .await
                    .map_err(ToolCallError::Tool)
            }
        }
    };

    let (status, content, is_error) = match outcome {
        Ok(outputs) => (ToolCallStatus::Completed, outputs, false),
        Err(err) => (
            ToolCallStatus::Failed,
            vec![ToolOutput::Text(err.to_string())],
            true,
        ),
    };
    events.send(status_update(
        &id,
        status,
        content.iter().map(acp_content).collect(),
    ));
    UserContent::ToolResult(ToolResult {
        call: call.id.clone(),
        name: call.function.name.clone(),
        content: content.into_iter().map(rig_content).collect(),
        is_error,
    })
}

/// Asks the user whether the call `id` may run, and waits for the answer.
///
/// A cancelled question counts as a refusal.
async fn is_allowed(id: &ToolCallId, name: &str, events: &EventSender) -> bool {
    let (responder, answer) = Responder::channel();
    events.send(AgentEvent::PermissionRequest {
        request: RequestPermissionRequest::new(
            SessionId::new(SESSION_ID),
            ToolCallUpdate::new(
                id.clone(),
                ToolCallUpdateFields::new().title(name.to_owned()),
            ),
            vec![
                PermissionOption::new(ALLOW_OPTION_ID, "Allow", PermissionOptionKind::AllowOnce),
                PermissionOption::new(REJECT_OPTION_ID, "Reject", PermissionOptionKind::RejectOnce),
            ],
        ),
        responder,
    });
    match answer.await {
        Ok(response) => matches!(
            response.outcome,
            RequestPermissionOutcome::Selected(selected) if selected.option_id.0.as_ref() == ALLOW_OPTION_ID
        ),
        Err(_canceled) => false,
    }
}

fn status_update(
    id: &ToolCallId,
    status: ToolCallStatus,
    content: Vec<ContentBlock>,
) -> AgentEvent {
    let mut fields = ToolCallUpdateFields::new().status(status);
    if !content.is_empty() {
        fields = fields.content(content.into_iter().map(Into::into).collect::<Vec<_>>());
    }
    AgentEvent::Update(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
        id.clone(),
        fields,
    )))
}

/// A tool output as the transcript shows it.
fn acp_content(output: &ToolOutput) -> ContentBlock {
    match output {
        ToolOutput::Text(text) => ContentBlock::Text(TextContent::new(text.clone())),
        ToolOutput::Image { bytes, mime_type } => ContentBlock::Image(ImageContent::new(
            base64::engine::general_purpose::STANDARD.encode(bytes),
            mime_type.to_string(),
        )),
    }
}

/// A tool output as the model is sent it.
fn rig_content(output: ToolOutput) -> ToolResultContent {
    match output {
        ToolOutput::Text(text) => ToolResultContent::text(text),
        ToolOutput::Image { bytes, mime_type } => ToolResultContent::image_base64(
            base64::engine::general_purpose::STANDARD.encode(bytes),
            ImageMediaType::from_mime_type(mime_type.as_str()),
            None,
        ),
    }
}

fn text_chunk(text: String) -> ContentChunk {
    ContentChunk::new(ContentBlock::Text(TextContent::new(text)))
}

/// What the user sent, as the provider takes it. Content the provider has no place for is sent
/// as a textual reference, so the model still knows it was there.
fn user_content(block: ContentBlock) -> UserContent {
    match block {
        ContentBlock::Text(text) => UserContent::text(text.text),
        ContentBlock::Image(image) => UserContent::Image(Image {
            data: DocumentSourceKind::base64(image.data),
            media_type: ImageMediaType::from_mime_type(&image.mime_type),
            ..Default::default()
        }),
        ContentBlock::ResourceLink(link) => UserContent::text(link.uri),
        other => UserContent::text(format!("{other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::LocalPool;
    use futures::task::LocalSpawnExt as _;
    use rig_core::test_utils::{MockCompletionModel, MockStreamEvent};

    use agent_client_protocol_schema::v1::{
        RequestPermissionResponse, SelectedPermissionOutcome, SessionConfigKind, ToolCallContent,
    };

    use super::*;

    #[test]
    fn efforts_come_from_the_model_catalog() {
        use rig_core::providers::{anthropic, openai};
        let all = vec![
            rig_core::completion::Effort::Low,
            rig_core::completion::Effort::Medium,
            rig_core::completion::Effort::High,
            rig_core::completion::Effort::XHigh,
            rig_core::completion::Effort::Max,
        ];
        let anthropic_api = ModelApiProvider::Anthropic;
        assert_eq!(anthropic_api.efforts(anthropic::CLAUDE_OPUS_5_5), all);
        assert_eq!(anthropic_api.efforts(anthropic::CLAUDE_HAIKU_4_5), vec![]);
        assert_eq!(anthropic_api.efforts("not-a-model"), vec![]);
        assert_eq!(
            ModelApiProvider::OpenAi.efforts(openai::GPT_5_MINI),
            vec![
                rig_core::completion::Effort::Minimal,
                rig_core::completion::Effort::Low,
                rig_core::completion::Effort::Medium,
                rig_core::completion::Effort::High
            ]
        );
    }

    fn effort_option(
        selection: &ModelSelection<impl Fn(&str) -> DynModel<Completion>>,
    ) -> Option<(String, Vec<String>)> {
        selection.config_options().into_iter().find_map(|option| {
            if option.category != Some(SessionConfigOptionCategory::ThoughtLevel) {
                return None;
            }
            let SessionConfigKind::Select(select) = option.kind else {
                return None;
            };
            let values = crate::select_options(&select)
                .into_iter()
                .map(|choice| choice.value.0.to_string())
                .collect();
            Some((select.current_value.0.to_string(), values))
        })
    }

    #[test]
    fn effort_follows_the_selected_model() {
        use rig_core::providers::anthropic;
        let make_model = |_: &str| {
            MockCompletionModel::from_stream_turns(Vec::<Vec<MockStreamEvent>>::new()).erase()
        };
        let (events, _event_rx) = EventSender::new(UiWaker::noop());
        let mut selection = ModelSelection::new(
            ModelApiProvider::Anthropic,
            make_model,
            anthropic::CLAUDE_OPUS_5_5.to_owned(),
            Some(&crate::Effort("max".to_owned())),
        );
        assert_eq!(selection.effort, Some(rig_core::completion::Effort::Max));
        assert_eq!(
            effort_option(&selection),
            Some((
                "max".to_owned(),
                ["default", "low", "medium", "high", "xhigh", "max"]
                    .map(str::to_owned)
                    .to_vec()
            ))
        );

        selection.set_config_option(
            &SessionConfigId::new(MODEL_CONFIG_ID),
            &SessionConfigOptionValue::value_id(anthropic::CLAUDE_HAIKU_4_5),
            &events,
        );
        assert_eq!(selection.effort, None);
        assert_eq!(effort_option(&selection), None);

        selection.set_config_option(
            &SessionConfigId::new(MODEL_CONFIG_ID),
            &SessionConfigOptionValue::value_id(anthropic::CLAUDE_SONNET_5_5),
            &events,
        );
        selection.set_config_option(
            &SessionConfigId::new(EFFORT_CONFIG_ID),
            &SessionConfigOptionValue::value_id("low"),
            &events,
        );
        assert_eq!(selection.effort, Some(rig_core::completion::Effort::Low));
        selection.set_config_option(
            &SessionConfigId::new(EFFORT_CONFIG_ID),
            &SessionConfigOptionValue::value_id(DEFAULT_EFFORT),
            &events,
        );
        assert_eq!(selection.effort, None);

        let saved_but_not_offered = ModelSelection::new(
            ModelApiProvider::OpenAi,
            make_model,
            rig_core::providers::openai::GPT_5_MINI.to_owned(),
            Some(&crate::Effort("max".to_owned())),
        );
        assert_eq!(saved_but_not_offered.effort, None);
    }

    #[test]
    fn requests_carry_the_effort() {
        use futures::FutureExt as _;

        let model = MockCompletionModel::from_stream_turns([vec![
            MockStreamEvent::text("Done"),
            MockStreamEvent::final_response_with_default_usage(),
        ]]);
        let (events, _event_rx) = EventSender::new(UiWaker::noop());
        let mut history = vec![Message::user("Go")];
        run_turn(
            model.clone().erase(),
            Some(rig_core::completion::Effort::High),
            None,
            None,
            &[],
            &mut history,
            &events,
        )
        .now_or_never()
        .expect("a text reply finishes at once")
        .expect("the turn succeeds");
        assert_eq!(
            model.requests()[0].options.reasoning,
            Some(rig_core::completion::Reasoning::Effort(
                rig_core::completion::Effort::High
            ))
        );
    }

    #[test]
    fn api_key_is_trimmed_and_never_blank() {
        assert_eq!(ApiKey::new(""), None);
        assert_eq!(ApiKey::new(" \n\t"), None);
        assert_eq!(ApiKey::new(" sk-1 \n"), Some(ApiKey("sk-1".to_owned())));
    }

    #[test]
    fn input_schema_drops_only_top_level_combinators() -> serde_json::Result<()> {
        let nested = serde_json::json!({ "oneOf": [{ "type": "string" }, { "type": "integer" }] });
        let schema = serde_json::from_value(serde_json::json!({
            "type": "object",
            "properties": { "target": nested },
            "oneOf": [{ "required": ["a"] }, { "required": ["b"] }],
            "allOf": [],
            "anyOf": [],
        }))?;
        assert_eq!(
            serde_json::Value::Object(model_api_input_schema(schema)),
            serde_json::json!({ "type": "object", "properties": { "target": nested } })
        );
        Ok(())
    }

    fn provider_error(status: u16, body: &str) -> String {
        let status = http::StatusCode::from_u16(status).expect("valid status");
        let err = rig_core::ProviderError::from_http_response(status, body);
        ModelApiError::Provider { err: Box::new(err) }.to_string()
    }

    #[test]
    fn only_401_rejects_the_api_key() {
        let rejected = |status: u16| {
            let status = http::StatusCode::from_u16(status).expect("valid status");
            let err = rig_core::ProviderError::from_http_response(status, "{}");
            ModelApiError::Provider { err: Box::new(err) }.is_api_key_rejected()
        };
        assert!(rejected(401));
        assert!(!rejected(403));
        assert!(!rejected(429));
        assert!(!rejected(500));
        assert!(
            !ModelApiError::Model {
                message: "401".to_owned()
            }
            .is_api_key_rejected()
        );
    }

    #[test]
    fn provider_errors_read_well() {
        assert_eq!(
            provider_error(
                401,
                r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"},"request_id":"req_1"}"#,
            ),
            "The API key was rejected: invalid x-api-key"
        );
        assert_eq!(
            provider_error(429, ""),
            "The model API is rate limiting requests."
        );
        assert_eq!(
            provider_error(400, "  not json  "),
            "The model request failed with 400 Bad Request: not json"
        );

        let streamed = rig_core::ProviderError::from_provider_body(
            r#"{"type":"error","error":{"type":"insufficient_quota","code":"credit_balance_exhausted","message":"You have no credits remaining."},"sequence_number":2}"#,
        );
        assert_eq!(
            ModelApiError::Provider {
                err: Box::new(streamed)
            }
            .to_string(),
            "The model request failed: You have no credits remaining."
        );
    }

    /// Echoes its arguments. `echo` runs freely; `delete` needs approval.
    struct TestToolbox;

    impl AgentToolbox for TestToolbox {
        fn definitions(&self) -> Vec<re_agent_tools::ToolDefinition> {
            ["echo", "delete"]
                .into_iter()
                .map(|name| re_agent_tools::ToolDefinition {
                    name: name.to_owned(),
                    description: format!("The {name} tool"),
                    input_schema: serde_json::Map::new(),
                    effect: if name == "delete" {
                        re_agent_tools::ToolEffect::Destructive
                    } else {
                        re_agent_tools::ToolEffect::ReadOnly
                    },
                    open_world: false,
                })
                .collect()
        }

        fn requires_approval(
            &self,
            name: &str,
            _arguments: &serde_json::Map<String, serde_json::Value>,
        ) -> bool {
            name == "delete"
        }

        fn call(
            &self,
            name: &str,
            arguments: serde_json::Map<String, serde_json::Value>,
        ) -> futures::future::BoxFuture<
            'static,
            Result<Vec<ToolOutput>, Box<dyn std::error::Error + Send + Sync>>,
        > {
            let text = format!("{name} {}", serde_json::Value::Object(arguments));
            Box::pin(async move { Ok(vec![ToolOutput::Text(text)]) })
        }
    }

    /// Returns a one-pixel image from every call.
    struct ScreenshotToolbox;

    impl AgentToolbox for ScreenshotToolbox {
        fn definitions(&self) -> Vec<re_agent_tools::ToolDefinition> {
            vec![re_agent_tools::ToolDefinition {
                name: "screenshot".to_owned(),
                description: "Takes a screenshot".to_owned(),
                input_schema: serde_json::Map::new(),
                effect: re_agent_tools::ToolEffect::ReadOnly,
                open_world: false,
            }]
        }

        fn requires_approval(
            &self,
            _name: &str,
            _arguments: &serde_json::Map<String, serde_json::Value>,
        ) -> bool {
            false
        }

        fn call(
            &self,
            _name: &str,
            _arguments: serde_json::Map<String, serde_json::Value>,
        ) -> futures::future::BoxFuture<
            'static,
            Result<Vec<ToolOutput>, Box<dyn std::error::Error + Send + Sync>>,
        > {
            Box::pin(async {
                Ok(vec![ToolOutput::Image {
                    bytes: Arc::from([0_u8].as_slice()),
                    mime_type: re_media_type::MediaType::PNG,
                }])
            })
        }
    }

    /// Runs the loop on `model`, feeding it one prompt at a time and waiting for each turn.
    /// Allows every tool call that asks for permission if `allow`, else rejects it.
    fn run_prompts(
        model: &MockCompletionModel,
        toolbox: Option<Arc<dyn AgentToolbox>>,
        allow: bool,
        prompts: &[&str],
    ) -> Vec<AgentEvent> {
        let config = ModelApiConfig {
            provider: ModelApiProvider::Anthropic,
            api_key: ApiKey("mock".to_owned()),
            model: "mock".to_owned(),
            effort: None,
            system_prompt: Some("Be brief".to_owned()),
            hosted_tools: HostedTools::NONE,
            toolbox,
        };
        let (command_tx, command_rx) = futures::channel::mpsc::unbounded();
        let (events, event_rx) = EventSender::new(UiWaker::noop());

        let mut pool = LocalPool::new();
        let model = model.clone();
        pool.spawner()
            .spawn_local(async move {
                let make_model = move |_: &str| model.clone().erase();
                run(config, make_model, command_rx, &events).await;
            })
            .expect("spawn the loop");

        let mut received = Vec::new();
        let answer_permissions = |received: &mut Vec<AgentEvent>| {
            for event in event_rx.try_iter() {
                if let AgentEvent::PermissionRequest { responder, .. } = event {
                    let option = if allow {
                        ALLOW_OPTION_ID
                    } else {
                        REJECT_OPTION_ID
                    };
                    responder
                        .respond(RequestPermissionResponse::new(
                            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                                option,
                            )),
                        ))
                        .expect("the loop waits for the answer");
                } else {
                    received.push(event);
                }
            }
        };
        for prompt in prompts {
            command_tx
                .unbounded_send(AgentCommand::Prompt(vec![ContentBlock::Text(
                    TextContent::new(*prompt),
                )]))
                .expect("loop running");
            loop {
                pool.run_until_stalled();
                let before = received.len();
                answer_permissions(&mut received);
                if received[before..]
                    .iter()
                    .any(|event| matches!(event, AgentEvent::TurnFinished(_)))
                {
                    break;
                }
            }
        }
        command_tx
            .unbounded_send(AgentCommand::Shutdown)
            .expect("loop running");
        pool.run_until_stalled();
        answer_permissions(&mut received);

        received
    }

    fn tool_results(request: &CompletionRequest) -> Vec<&ToolResult> {
        request
            .chat_history
            .iter()
            .filter_map(|message| match message.as_ref() {
                Message::User { content } => Some(content),
                Message::System { .. } | Message::Assistant(_) => None,
            })
            .flatten()
            .filter_map(|content| match content {
                UserContent::ToolResult(result) => Some(result),
                _ => None,
            })
            .collect()
    }

    fn tool_call_then_text(tool: &str) -> MockCompletionModel {
        MockCompletionModel::from_stream_turns([
            vec![
                MockStreamEvent::tool_call("call-1", tool, serde_json::json!({ "x": 1 })),
                MockStreamEvent::final_response_with_default_usage(),
            ],
            vec![
                MockStreamEvent::text("Done"),
                MockStreamEvent::final_response_with_default_usage(),
            ],
        ])
    }

    #[test]
    fn runs_a_tool_and_sends_the_result_back() {
        let model = tool_call_then_text("echo");

        let events = run_prompts(&model, Some(Arc::new(TestToolbox)), false, &["Go"]);

        assert_eq!(message_text(&events), "Done");
        let requests = model.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].tools.len(), 2);
        let results = tool_results(&requests[1]);
        assert_eq!(results.len(), 1);
        assert!(!results[0].is_error);
        assert_eq!(
            results[0].content,
            [ToolResultContent::text(r#"echo {"x":1}"#)]
        );
    }

    #[test]
    fn a_failed_turn_keeps_the_tools_that_already_ran() {
        let model = MockCompletionModel::from_stream_turns([
            vec![
                MockStreamEvent::tool_call("call-1", "echo", serde_json::json!({ "x": 1 })),
                MockStreamEvent::final_response_with_default_usage(),
            ],
            vec![MockStreamEvent::error("overloaded")],
            vec![
                MockStreamEvent::text("ok"),
                MockStreamEvent::final_response_with_default_usage(),
            ],
        ]);

        run_prompts(&model, Some(Arc::new(TestToolbox)), false, &["Go", "Retry"]);

        let requests = model.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(tool_results(&requests[2]).len(), 1);
    }

    #[test]
    fn cancelled_tools_keep_completed_and_interrupted_results() {
        use futures::FutureExt as _;

        let model = MockCompletionModel::from_stream_turns([vec![
            MockStreamEvent::tool_call("call-1", "echo", serde_json::json!({})),
            MockStreamEvent::tool_call("call-2", "delete", serde_json::json!({})),
            MockStreamEvent::final_response_with_default_usage(),
        ]]);
        let (events, event_rx) = EventSender::new(UiWaker::noop());
        let mut history = vec![Message::user("Go")];

        assert!(
            run_turn(
                model.erase(),
                None,
                None,
                Some(&TestToolbox),
                &[],
                &mut history,
                &events
            )
            .now_or_never()
            .is_none(),
            "the second tool must wait for permission"
        );
        assert!(
            event_rx
                .try_iter()
                .any(|event| matches!(event, AgentEvent::PermissionRequest { .. }))
        );

        let request = CompletionRequest::from(history);
        let results = tool_results(&request);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].content, [ToolResultContent::text("echo {}")]);
        assert!(!results[0].is_error);
        assert!(results[1].is_error);
        assert_eq!(results[1].call.to_string(), "call-2");
    }

    #[test]
    fn only_the_most_recent_tool_images_are_sent() {
        let screenshot_count = MAX_IMAGES_IN_HISTORY + 1;
        let screenshot_turns = (0..screenshot_count).map(|i| {
            vec![
                MockStreamEvent::tool_call(
                    format!("call-{i}"),
                    "screenshot",
                    serde_json::json!({}),
                ),
                MockStreamEvent::final_response_with_default_usage(),
            ]
        });
        let final_turn = vec![
            MockStreamEvent::text("Done"),
            MockStreamEvent::final_response_with_default_usage(),
        ];
        let model = MockCompletionModel::from_stream_turns(std::iter::chain(
            screenshot_turns,
            [final_turn],
        ));

        run_prompts(&model, Some(Arc::new(ScreenshotToolbox)), false, &["Go"]);

        let requests = model.requests();
        let image_counts: Vec<usize> = requests
            .iter()
            .map(|request| {
                tool_results(request)
                    .iter()
                    .flat_map(|result| &result.content)
                    .filter(|content| matches!(content, ToolResultContent::Image(_)))
                    .count()
            })
            .collect();
        assert_eq!(image_counts, [0, 1, 2, 3, 3]);

        let results = tool_results(&requests[screenshot_count]);
        assert_eq!(results.len(), screenshot_count);
        assert_eq!(
            results[0].content,
            [ToolResultContent::text(PRUNED_IMAGE_PLACEHOLDER)]
        );
        assert!(!results[0].is_error);
    }

    #[test]
    fn hosted_tool_definitions() {
        let all = HostedTools {
            code_execution: true,
            web_fetch: true,
            web_search: true,
        };
        let json = |provider: ModelApiProvider| {
            serde_json::to_value(provider.hosted_tool_definitions(all)).ok()
        };
        assert_eq!(
            json(ModelApiProvider::Anthropic),
            Some(serde_json::json!([
                { "type": "code_execution_20260521", "name": "code_execution" },
                { "type": "web_fetch_20260209", "name": "web_fetch" },
                { "type": "web_search_20260209", "name": "web_search" },
            ]))
        );
        // One `web_search` for both web options.
        assert_eq!(
            json(ModelApiProvider::OpenAi),
            Some(serde_json::json!([
                { "type": "code_interpreter", "container": { "type": "auto" } },
                { "type": "web_search" },
            ]))
        );
    }

    #[test]
    fn hosted_tool_steps_show_as_tool_calls() {
        let anthropic_call = serde_json::json!({
            "type": "server_tool_use", "id": "srvtoolu_1", "name": "web_fetch",
            "input": { "url": "https://rerun.com" },
        });
        let Some(SessionUpdate::ToolCall(call)) = hosted_tool_update(&anthropic_call) else {
            panic!("a web fetch is a tool call");
        };
        assert_eq!(call.title, "Fetch https://rerun.com");
        assert_eq!(call.status, ToolCallStatus::InProgress);
        assert_eq!(
            call.raw_input,
            Some(serde_json::json!({ "url": "https://rerun.com" }))
        );

        let update_text = |item: &serde_json::Value| {
            let Some(SessionUpdate::ToolCallUpdate(update)) = hosted_tool_update(item) else {
                panic!("a result updates its call");
            };
            let texts = update
                .fields
                .content
                .iter()
                .flatten()
                .map(|content| match content {
                    ToolCallContent::Content(content) => match &content.content {
                        ContentBlock::Text(text) => text.text.clone(),
                        _ => String::new(),
                    },
                    _ => String::new(),
                })
                .collect::<Vec<_>>();
            (update, texts)
        };

        let failed_command = serde_json::json!({
            "type": "bash_code_execution_tool_result", "tool_use_id": "srvtoolu_1",
            "content": {
                "type": "bash_code_execution_result", "return_code": 1,
                "stdout": "", "stderr": "has ``` inside",
            },
        });
        let (update, texts) = update_text(&failed_command);
        assert_eq!(update.tool_call_id.to_string(), "srvtoolu_1");
        assert_eq!(update.fields.status, Some(ToolCallStatus::Failed));
        assert_eq!(texts, ["Exited with code 1", "````\nhas ``` inside\n````"]);

        let unavailable = serde_json::json!({
            "type": "code_execution_tool_result", "tool_use_id": "srvtoolu_2",
            "content": { "type": "code_execution_tool_result_error", "error_code": "unavailable" },
        });
        let (update, texts) = update_text(&unavailable);
        assert_eq!(update.fields.status, Some(ToolCallStatus::Failed));
        assert_eq!(texts, ["Failed with `unavailable`"]);

        let search_results = serde_json::json!({
            "type": "web_search_tool_result", "tool_use_id": "srvtoolu_3",
            "content": [{ "type": "web_search_result", "url": "https://rerun.com" }],
        });
        let (update, _) = update_text(&search_results);
        assert_eq!(update.fields.status, Some(ToolCallStatus::Completed));
        assert_eq!(update.fields.content, None);

        let openai_page = serde_json::json!({
            "type": "web_search_call", "id": "ws_1", "status": "completed",
            "action": { "type": "open_page", "url": "https://rerun.com" },
        });
        let Some(SessionUpdate::ToolCall(call)) = hosted_tool_update(&openai_page) else {
            panic!("a page visit is a tool call");
        };
        assert_eq!(call.title, "Fetch https://rerun.com");
        assert_eq!(call.status, ToolCallStatus::Completed);
    }

    #[test]
    fn a_declined_tool_call_is_reported_to_the_model() {
        let model = tool_call_then_text("delete");

        run_prompts(&model, Some(Arc::new(TestToolbox)), false, &["Go"]);

        let requests = model.requests();
        let results = tool_results(&requests[1]);
        assert_eq!(results.len(), 1);
        assert!(results[0].is_error, "a declined call must fail");
        assert_eq!(
            results[0].content,
            [ToolResultContent::text("The user declined this tool call")]
        );
    }

    #[test]
    fn an_approved_tool_call_runs() {
        let model = tool_call_then_text("delete");

        run_prompts(&model, Some(Arc::new(TestToolbox)), true, &["Go"]);

        let requests = model.requests();
        let results = tool_results(&requests[1]);
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].content,
            [ToolResultContent::text(r#"delete {"x":1}"#)]
        );
    }

    fn message_text(events: &[AgentEvent]) -> String {
        events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Update(SessionUpdate::AgentMessageChunk(ContentChunk {
                    content: ContentBlock::Text(text),
                    ..
                })) => Some(text.text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn turn_results(events: &[AgentEvent]) -> Vec<&Result<StopReason, TurnError>> {
        events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TurnFinished(result) => Some(result),
                _ => None,
            })
            .collect()
    }

    #[test]
    #[cfg(agent_harness_backend)]
    fn default_models_are_the_preferred_fast_ones() {
        assert_eq!(
            ModelApiProvider::Anthropic.default_model(),
            rig_core::providers::anthropic::CLAUDE_SONNET_5_5
        );
        assert_eq!(
            ModelApiProvider::OpenAi.default_model(),
            rig_core::providers::openai::GPT_5_6_TERRA
        );
        assert!(
            !ModelApiProvider::OpenAi
                .models()
                .contains(&rig_core::providers::openai::GPT_5_MINI)
        );
        assert!(
            !ModelApiProvider::OpenAi
                .efforts(ModelApiProvider::OpenAi.default_model())
                .is_empty()
        );
    }

    #[test]
    fn streams_the_reply_and_remembers_it_for_the_next_turn() {
        let model = MockCompletionModel::from_stream_turns([
            vec![
                MockStreamEvent::text("Hi"),
                MockStreamEvent::text(" there"),
                MockStreamEvent::final_response_with_default_usage(),
            ],
            vec![
                MockStreamEvent::text("!"),
                MockStreamEvent::final_response_with_default_usage(),
            ],
        ]);

        let events = run_prompts(&model, None, false, &["Hi", "Again"]);

        assert_eq!(message_text(&events), "Hi there!");
        assert!(matches!(
            turn_results(&events)[..],
            [Ok(StopReason::EndTurn), Ok(StopReason::EndTurn)]
        ));

        let requests = model.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].system_instructions(), Some("Be brief"));
        let roles: Vec<&str> = requests[1]
            .chat_history
            .iter()
            .filter_map(|message| match message.as_ref() {
                Message::System { .. } => None,
                Message::User { .. } => Some("user"),
                Message::Assistant(_) => Some("assistant"),
            })
            .collect();
        assert_eq!(roles, ["user", "assistant", "user"]);
    }

    #[test]
    fn a_refusal_is_not_an_error() {
        let model = MockCompletionModel::from_stream_turns([vec![MockStreamEvent::FinalResponse(
            rig_core::operation::Finish {
                reason: Some(FinishReason::ContentFilter),
                error: Some("The model refused".to_owned()),
                ..Default::default()
            },
        )]]);

        let events = run_prompts(&model, None, false, &["Hi"]);

        assert!(matches!(
            turn_results(&events)[..],
            [Ok(StopReason::Refusal)]
        ));
    }

    #[test]
    fn a_provider_error_fails_the_turn_but_keeps_the_session() {
        let model = MockCompletionModel::from_stream_turns([
            vec![MockStreamEvent::error("overloaded")],
            vec![
                MockStreamEvent::text("ok"),
                MockStreamEvent::final_response_with_default_usage(),
            ],
        ]);

        let events = run_prompts(&model, None, false, &["Hi", "Retry"]);

        let results = turn_results(&events);
        assert_eq!(results.len(), 2);
        assert!(
            results[0]
                .as_ref()
                .is_err_and(|err| err.to_string().contains("overloaded"))
        );
        assert!(matches!(results[1], Ok(StopReason::EndTurn)));
        assert_eq!(message_text(&events), "ok");
    }
}
