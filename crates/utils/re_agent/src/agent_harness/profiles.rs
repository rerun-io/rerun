use std::borrow::Cow;
use std::path::{Path, PathBuf};

use super::config::{ClaudeCodeSessionOptions, SessionMeta};
use crate::ModelApiProvider;

/// The two ways the agent panel reaches a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentKind {
    /// A coding agent installed on this machine, or a custom command, driven over ACP.
    AgentHarness,

    /// A model API, called directly with the user's key.
    ModelApi,
}

/// Short machine-readable identifier of an agent profile, such as `claude`, `codex`, `openai-api`, etc.
#[derive(
    Clone,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(transparent)]
pub struct AgentProfileId(Cow<'static, str>);

impl AgentProfileId {
    /// A command line typed in by the user, stored in [`crate::AgentSettings::custom_command_line`].
    pub const CUSTOM: Self = Self::new("custom");

    /// The Anthropic API, called directly with the key in `ANTHROPIC_API_KEY`.
    pub const ANTHROPIC_API: Self = Self::new("anthropic-api");

    /// The `OpenAI` API, called directly with the key in `OPENAI_API_KEY`.
    pub const OPENAI_API: Self = Self::new("openai-api");

    /// For ids known at compile time. Use [`From<String>`] for others.
    pub const fn new(id: &'static str) -> Self {
        Self(Cow::Borrowed(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// No profile chosen yet.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether this profile runs an agent harness or calls a model API.
    pub fn kind(&self) -> AgentKind {
        if self.model_api_provider().is_some() {
            AgentKind::ModelApi
        } else {
            AgentKind::AgentHarness
        }
    }

    /// The provider whose API this profile calls directly, if it is not an agent subprocess.
    pub fn model_api_provider(&self) -> Option<ModelApiProvider> {
        ModelApiProvider::ALL
            .into_iter()
            .find(|provider| provider.profile_id() == *self)
    }
}

impl From<String> for AgentProfileId {
    fn from(id: String) -> Self {
        Self(Cow::Owned(id))
    }
}

impl std::fmt::Display for AgentProfileId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Profile ids by popularity, most popular first. Decides which installed agent is picked
/// when the user has not chosen one.
const DEFAULT_AGENT_PRIORITY: [AgentProfileId; 7] = [
    AgentProfileId::new("claude"),
    AgentProfileId::new("codex"),
    AgentProfileId::new("antigravity"),
    AgentProfileId::new("copilot"),
    AgentProfileId::new("cursor"),
    AgentProfileId::new("opencode"),
    AgentProfileId::new("goose"),
];

/// How to launch a particular agent, and how to tell whether it is installed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentProfile {
    /// Stored in settings.
    pub id: AgentProfileId,

    /// Human-readable name shown in the UI, e.g. "Claude Code".
    pub name: String,

    /// One sentence for tooltips: who makes it and how it speaks ACP.
    pub description: String,

    /// Executable name or path.
    pub command: String,

    /// The agent's own command line tool, when [`Self::command`] only starts an adapter for it.
    pub cli: Option<String>,

    /// Arguments that put the agent in ACP mode, e.g. `--acp`.
    pub args: Vec<String>,

    /// Shown when [`Self::command`] cannot be found.
    pub install_hint: String,

    /// Terminal command that logs in to the agent, shown when it asks for auth.
    /// Empty if the agent has no separate login step.
    pub login_hint: String,

    /// Environment variables the agent needs to work well with the panel.
    pub env: Vec<(String, String)>,

    /// Adapter-specific `_meta` options sent on ACP `session/new` and `session/load` requests.
    pub session_meta: Option<SessionMeta>,

    /// Initial selections for this profile, overridden by the user's saved preferences.
    pub default_config: crate::AgentPreferences,

    /// URL to the agent's ACP documentation or install page.
    pub url: url::Url,
}

impl AgentProfile {
    /// Returns the resolved path of [`Self::command`], or `None` if it is not installed.
    #[cfg(agent_harness_backend)]
    pub fn find_executable(&self) -> Option<PathBuf> {
        find_executable(&self.command)
    }

    /// The agents we know how to launch out of the box, sorted by name.
    ///
    /// The `command` of each profile is what must be installed for it to work.
    /// The Claude Code and Codex entries go through the official ACP adapters, which need Node.js.
    pub fn builtin() -> Vec<Self> {
        builtin_profiles()
    }
}

/// Whether an agent can be started on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentInstall {
    /// [`AgentProfile::command`] was found here.
    Ready(PathBuf),

    /// [`AgentProfile::cli`] was found here, but not [`AgentProfile::command`], which starts it.
    NeedsCommand { cli: PathBuf },

    /// Neither was found.
    NotInstalled,
}

/// A known agent plus where (and whether) it is installed on this machine.
#[derive(Clone, Debug)]
pub struct AgentEntry {
    /// How to launch this agent.
    pub profile: AgentProfile,

    pub install: AgentInstall,
}

impl AgentEntry {
    /// Every built-in profile, with installation checked.
    #[cfg(agent_harness_backend)]
    pub fn detect_installed() -> Vec<Self> {
        AgentProfile::builtin()
            .into_iter()
            .map(|profile| Self {
                install: detect(&profile),
                profile,
            })
            .collect()
    }

    /// Checks again whether the agent is installed, e.g. after the user installed it.
    #[cfg(agent_harness_backend)]
    pub fn refresh(&mut self) {
        self.install = detect(&self.profile);
    }

    /// Where the launch command was found, or `None` if the agent cannot be started.
    pub fn executable(&self) -> Option<&Path> {
        match &self.install {
            AgentInstall::Ready(path) => Some(path),
            AgentInstall::NeedsCommand { .. } | AgentInstall::NotInstalled => None,
        }
    }

    /// The installed agent to use when the user has not picked one yet:
    /// the first installed one in a fixed popularity order, so the choice is stable
    /// from one launch to the next.
    pub fn pick_default(agents: &[Self]) -> Option<&Self> {
        let installed = agents.iter().filter(|agent| agent.executable().is_some());
        installed.min_by_key(|agent| {
            DEFAULT_AGENT_PRIORITY
                .iter()
                .position(|id| *id == agent.profile.id)
                .unwrap_or(DEFAULT_AGENT_PRIORITY.len())
        })
    }
}

fn builtin_profiles() -> Vec<AgentProfile> {
    let npx = |pkg: &str| vec!["-y".to_owned(), pkg.to_owned()];

    let mut profiles = vec![
        AgentProfile {
            id: AgentProfileId::new("claude"),
            name: "Claude Code".to_owned(),
            description: "Anthropic's Claude Code, via the official ACP adapter (needs Node.js)."
                .to_owned(),
            command: "npx".to_owned(),
            cli: Some("claude".to_owned()),
            args: npx("@agentclientprotocol/claude-agent-acp"),
            install_hint: "Install Node.js from nodejs.org, then run claude once to log in."
                .to_owned(),
            url: static_url("https://github.com/agentclientprotocol/claude-agent-acp"),
            login_hint: "claude  # then type /login".to_owned(),
            // Newer Claude models drop the todo tools, which is what feeds the plan view.
            env: vec![("CLAUDE_CODE_ENABLE_TODO_TOOLS".to_owned(), "1".to_owned())],
            // Claude Code namespaces plugin MCP servers as `plugin:rerun:rerun`, which does not
            // collide with the panel's `rerun` server name. Disable the standalone Rerun plugin
            // so it does not spawn an unbound `rerun mcp` process (bypassing `--catalog-read-only`
            // and version-matching) or load version-mismatched skills, and block its namespaced
            // tools even if installed from a custom marketplace name.
            session_meta: Some(SessionMeta::ClaudeCode(ClaudeCodeSessionOptions {
                enabled_plugins: [
                    ("rerun@rerun".to_owned(), false),
                    ("rerun@claude-plugins-official".to_owned(), false),
                ]
                .into(),
                disallowed_tools: vec!["mcp__plugin_rerun_rerun__*".to_owned()],
            })),
            default_config: crate::AgentPreferences {
                config_options: [("mode".into(), "auto".into())].into(),
            },
        },
        AgentProfile {
            id: AgentProfileId::new("codex"),
            name: "Codex".to_owned(),
            description: "OpenAI's Codex, via the official ACP adapter (needs Node.js).".to_owned(),
            command: "npx".to_owned(),
            cli: Some("codex".to_owned()),
            args: npx("@agentclientprotocol/codex-acp"),
            install_hint: "Install Node.js from nodejs.org, then run codex once to log in."
                .to_owned(),
            url: static_url("https://github.com/agentclientprotocol/codex-acp"),
            login_hint: "codex login".to_owned(),
            env: vec![
                // By default codex-acp drops any session MCP server whose name is also in the user's
                // Codex config, so a `[mcp_servers.rerun]` entry there would replace ours.
                // With filtering off, Codex merges our definition over theirs instead.
                ("DISABLE_MCP_CONFIG_FILTERING".to_owned(), "true".to_owned()),
                // Disable the standalone Rerun agent plugin so its pinned MCP server, skills, and
                // hooks do not collide with the viewer-bound server and skills this panel provides.
                // TODO(michael): Remove `default_mode_request_user_input` once Codex enables
                // structured questions in Default mode: https://github.com/openai/codex/issues/24750
                (
                    "CODEX_CONFIG".to_owned(),
                    r#"{"features":{"default_mode_request_user_input":true},"plugins":{"rerun@rerun":{"enabled":false},"rerun@openai-curated-remote":{"enabled":false}}}"#.to_owned(),
                ),
            ],
            session_meta: None,
            // "Auto review"
            default_config: crate::AgentPreferences {
                config_options: [("mode".into(), "agent".into())].into(),
            },
        },
        AgentProfile {
            id: AgentProfileId::new("antigravity"),
            name: "Antigravity CLI".to_owned(),
            description: "Google's Antigravity CLI, native ACP support.".to_owned(),
            command: "agy".to_owned(),
            cli: None,
            args: vec!["acp".to_owned()],
            install_hint: "Download from https://antigravity.google/download#antigravity-cli"
                .to_owned(),
            url: static_url("https://antigravity.google/docs/getting-started?tab=cli"),
            login_hint: "agy acp --login".to_owned(),
            env: Vec::new(),
            session_meta: None,
            default_config: Default::default(),
        },
        AgentProfile {
            id: AgentProfileId::new("copilot"),
            name: "GitHub Copilot CLI".to_owned(),
            description: "GitHub Copilot CLI, native ACP support.".to_owned(),
            command: "copilot".to_owned(),
            cli: None,
            args: vec!["--acp".to_owned()],
            install_hint: "npm install -g @github/copilot".to_owned(),
            url: static_url(
                "https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server",
            ),
            login_hint: "copilot  # then type /login".to_owned(),
            env: Vec::new(),
            session_meta: None,
            default_config: Default::default(),
        },
        AgentProfile {
            id: AgentProfileId::new("opencode"),
            name: "OpenCode".to_owned(),
            description: "OpenCode, native ACP support.".to_owned(),
            command: "opencode".to_owned(),
            cli: None,
            args: vec!["acp".to_owned()],
            install_hint: "curl -fsSL https://opencode.ai/install | bash".to_owned(),
            url: static_url("https://opencode.ai/docs/acp/"),
            login_hint: "opencode auth login".to_owned(),
            env: Vec::new(),
            session_meta: None,
            default_config: Default::default(),
        },
        AgentProfile {
            id: AgentProfileId::new("goose"),
            name: "Goose".to_owned(),
            description: "Block's Goose, native ACP support.".to_owned(),
            command: "goose".to_owned(),
            cli: None,
            args: vec!["acp".to_owned()],
            install_hint: "Download from https://github.com/block/goose/releases".to_owned(),
            url: static_url("https://github.com/block/goose"),
            login_hint: "goose configure".to_owned(),
            env: Vec::new(),
            session_meta: None,
            default_config: Default::default(),
        },
        AgentProfile {
            id: AgentProfileId::new("cursor"),
            name: "Cursor CLI".to_owned(),
            description: "Cursor's CLI agent, native ACP support.".to_owned(),
            command: "cursor-agent".to_owned(),
            cli: None,
            args: vec!["acp".to_owned()],
            install_hint: "curl https://cursor.com/install -fsS | bash".to_owned(),
            url: static_url("https://cursor.com/docs/cli/acp"),
            login_hint: "cursor-agent login".to_owned(),
            env: Vec::new(),
            session_meta: None,
            default_config: Default::default(),
        },
    ];
    profiles.sort_by_key(|profile| profile.name.to_lowercase());
    profiles
}

/// Parses a hard-coded URL. `builtin()` is tested, so an invalid literal fails the tests.
fn static_url(input: &'static str) -> url::Url {
    url::Url::parse(input).expect("static URL is valid")
}

#[cfg(agent_harness_backend)]
fn detect(profile: &AgentProfile) -> AgentInstall {
    if let Some(path) = profile.find_executable() {
        AgentInstall::Ready(path)
    } else if let Some(cli) = profile.cli.as_deref().and_then(find_executable) {
        AgentInstall::NeedsCommand { cli }
    } else {
        AgentInstall::NotInstalled
    }
}

/// Looks for an executable on `PATH`, plus a few directories that installers and Node.js
/// version managers use but that are often missing from the `PATH` of a GUI app.
#[cfg(agent_harness_backend)]
pub fn find_executable(command: &str) -> Option<PathBuf> {
    let command = Path::new(command);

    if command.components().count() > 1 {
        return is_executable(command).then(|| command.to_path_buf());
    }

    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join(".opencode/bin"));
        dirs.push(home.join(".npm-global/bin"));
        dirs.push(home.join(".bun/bin"));
        dirs.push(home.join(".volta/bin"));
        dirs.push(home.join(".asdf/shims"));
        dirs.push(home.join(".local/share/mise/shims"));
        let nvm_dir = std::env::var_os("NVM_DIR").map_or_else(|| home.join(".nvm"), PathBuf::from);
        dirs.extend(newest_nvm_node_bin(&nvm_dir));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));

    let candidates: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };

    dirs.into_iter()
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| {
            candidates.iter().map(move |ext| {
                let mut file_name = command.as_os_str().to_owned();
                file_name.push(ext);
                dir.join(file_name)
            })
        })
        .find(|path| is_executable(path))
}

#[cfg(agent_harness_backend)]
fn newest_nvm_node_bin(nvm_dir: &Path) -> Option<PathBuf> {
    let versions = std::fs::read_dir(nvm_dir.join("versions/node")).ok()?;
    versions
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let version = node_version(path.file_name()?.to_str()?)?;
            Some((version, path.join("bin")))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, bin)| bin)
}

#[cfg(agent_harness_backend)]
fn node_version(dir_name: &str) -> Option<(u32, u32, u32)> {
    let mut parts = dir_name.strip_prefix('v')?.split('.');
    let mut next = || parts.next()?.parse().ok();
    Some((next()?, next()?, next()?))
}

#[cfg(agent_harness_backend)]
fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }

    cfg_select! {
        unix => {
            use std::os::unix::fs::PermissionsExt as _;
            metadata.permissions().mode() & 0o111 != 0
        }
        _ => true,
    }
}

#[cfg(test)]
mod profile_tests {
    use super::{AgentProfile, AgentProfileId, ClaudeCodeSessionOptions, SessionMeta};

    #[test]
    fn claude_profile_disables_standalone_rerun_plugin() {
        let profiles = AgentProfile::builtin();
        let claude = profiles
            .iter()
            .find(|profile| profile.id == AgentProfileId::new("claude"))
            .expect("claude profile");
        let meta = claude
            .session_meta
            .as_ref()
            .expect("claude profile defines session_meta");
        assert_eq!(
            meta,
            &SessionMeta::ClaudeCode(ClaudeCodeSessionOptions {
                enabled_plugins: [
                    ("rerun@rerun".to_owned(), false),
                    ("rerun@claude-plugins-official".to_owned(), false),
                ]
                .into(),
                disallowed_tools: vec!["mcp__plugin_rerun_rerun__*".to_owned()],
            })
        );
        let wire = meta.to_acp_meta();
        let options = &wire["claudeCode"]["options"];
        assert_eq!(options["settings"]["enabledPlugins"]["rerun@rerun"], false);
        assert_eq!(
            options["settings"]["enabledPlugins"]["rerun@claude-plugins-official"],
            false
        );
        assert_eq!(
            options["disallowedTools"],
            serde_json::json!(["mcp__plugin_rerun_rerun__*"])
        );
    }

    #[test]
    fn codex_profile_disables_standalone_rerun_plugin() {
        let profiles = AgentProfile::builtin();
        let codex = profiles
            .iter()
            .find(|profile| profile.id == AgentProfileId::new("codex"))
            .expect("codex profile");
        let (_, codex_config) = codex
            .env
            .iter()
            .find(|(key, _)| key == "CODEX_CONFIG")
            .expect("CODEX_CONFIG env var");
        let parsed: serde_json::Value =
            serde_json::from_str(codex_config).expect("CODEX_CONFIG is valid JSON");
        assert_eq!(parsed["plugins"]["rerun@rerun"]["enabled"], false);
        assert_eq!(
            parsed["plugins"]["rerun@openai-curated-remote"]["enabled"],
            false
        );
    }
}

#[cfg(all(test, agent_harness_backend))]
mod tests {
    use super::{newest_nvm_node_bin, node_version};

    #[test]
    fn nvm_node_versions_compare_as_numbers() {
        assert_eq!(node_version("v22.11.0"), Some((22, 11, 0)));
        assert_eq!(node_version("system"), None);

        let nvm_dir = tempfile::tempdir().expect("a temporary directory");
        for version in ["v9.0.0", "v22.2.0", "v22.11.0", "not-a-version"] {
            std::fs::create_dir_all(nvm_dir.path().join("versions/node").join(version))
                .expect("a version directory");
        }
        assert_eq!(
            newest_nvm_node_bin(nvm_dir.path()),
            Some(nvm_dir.path().join("versions/node/v22.11.0/bin"))
        );
    }
}
