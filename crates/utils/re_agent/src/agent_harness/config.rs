use std::collections::BTreeMap;
use std::path::PathBuf;

use agent_client_protocol_schema::v1::SessionId;

/// Adapter-specific `_meta` options attached to ACP `session/new` and `session/load` requests.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionMeta {
    /// Options forwarded under `_meta.claudeCode.options` to `@agentclientprotocol/claude-agent-acp`.
    ClaudeCode(ClaudeCodeSessionOptions),
}

/// SDK options forwarded via `_meta.claudeCode.options` to `@agentclientprotocol/claude-agent-acp`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClaudeCodeSessionOptions {
    /// Plugin enable/disable overrides (e.g. `"rerun@rerun"` -> `false`), sent under
    /// `settings.enabledPlugins`.
    pub enabled_plugins: BTreeMap<String, bool>,

    /// Tool name patterns the session may not call (e.g. `"mcp__plugin_rerun_rerun__*"`),
    /// sent under `disallowedTools`.
    pub disallowed_tools: Vec<String>,
}

impl SessionMeta {
    /// Encodes these options into the `_meta` JSON object expected by the ACP adapter.
    pub fn to_acp_meta(&self) -> serde_json::Map<String, serde_json::Value> {
        match self {
            Self::ClaudeCode(ClaudeCodeSessionOptions {
                enabled_plugins,
                disallowed_tools,
            }) => {
                let mut options = serde_json::Map::new();
                if !enabled_plugins.is_empty() {
                    let plugins: serde_json::Map<String, serde_json::Value> = enabled_plugins
                        .iter()
                        .map(|(plugin, &enabled)| {
                            (plugin.clone(), serde_json::Value::Bool(enabled))
                        })
                        .collect();
                    let mut settings = serde_json::Map::new();
                    settings.insert(
                        "enabledPlugins".to_owned(),
                        serde_json::Value::Object(plugins),
                    );
                    options.insert("settings".to_owned(), serde_json::Value::Object(settings));
                }
                if !disallowed_tools.is_empty() {
                    options.insert(
                        "disallowedTools".to_owned(),
                        serde_json::Value::Array(
                            disallowed_tools
                                .iter()
                                .cloned()
                                .map(serde_json::Value::String)
                                .collect(),
                        ),
                    );
                }
                let mut claude_code = serde_json::Map::new();
                claude_code.insert("options".to_owned(), serde_json::Value::Object(options));
                let mut meta = serde_json::Map::new();
                meta.insert(
                    "claudeCode".to_owned(),
                    serde_json::Value::Object(claude_code),
                );
                meta
            }
        }
    }
}

/// An MCP server the agent spawns itself over stdio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpStdioServer {
    /// The name the agent sees the server under.
    pub name: String,

    /// Executable the agent runs to start the server.
    pub command: PathBuf,

    /// Arguments passed to [`Self::command`].
    pub args: Vec<String>,
}

impl McpStdioServer {
    /// The command and its arguments, as one line to show the user.
    pub fn command_line(&self) -> String {
        let command = self.command.to_string_lossy();
        shell_words::join(std::iter::chain(
            std::iter::once(command.as_ref()),
            self.args.iter().map(String::as_str),
        ))
    }
}

/// Everything needed to spawn an agent and open a session with it.
#[derive(Clone, Debug)]
pub struct AgentHarnessConfig {
    /// The agent executable, or an adapter such as `npx`.
    pub command: PathBuf,

    /// Arguments passed to [`Self::command`].
    pub args: Vec<String>,

    /// Environment variables set for the agent process, on top of the inherited ones.
    pub env: Vec<(String, String)>,

    /// Adapter-specific `_meta` options sent on ACP `session/new` and `session/load` requests.
    pub session_meta: Option<SessionMeta>,

    /// Working directory of the agent process and of the session.
    pub cwd: PathBuf,

    /// Extra directories the agent may read and edit, e.g. one holding skills.
    /// Read-only tool calls that stay inside them are allowed without asking the user.
    pub additional_directories: Vec<PathBuf>,

    /// Directories the preamble asks the agent to stay out of, only checked after the fact.
    /// See [`crate::SessionContext::off_limits_directories`].
    pub off_limits_directories: Vec<PathBuf>,

    /// MCP servers the agent spawns and connects to when the session opens.
    pub mcp_servers: Vec<McpStdioServer>,

    /// Forward every JSON-RPC line as [`crate::AgentEvent::Log`]. Stderr is always forwarded.
    pub log_protocol: bool,

    /// Markdown sent via ACP `systemPrompt` (`append` mode) when the agent advertises support,
    /// or prepended to the first prompt otherwise.
    pub preamble: Option<String>,

    /// Which model the session selects before it takes its first prompt.
    ///
    /// An agent that offers no model selector, or nothing that matches, keeps whatever model it
    /// would use on its own.
    pub model_preselect: crate::ModelPreselect,

    /// Saved selections, restored only when offered by the agent.
    /// Settings keep the agent's defaults when their saved value is unavailable.
    pub preferences: crate::AgentPreferences,

    /// An earlier session to continue, if the agent can load it.
    ///
    /// The agent replays its history before the session opens. When the agent cannot load
    /// sessions, or no longer has this one, a new session starts instead.
    pub session_to_load: Option<SessionId>,
}
