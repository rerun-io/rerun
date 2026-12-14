//! Integration tests checking that Claude Code and Codex do not start a user-installed
//! `rerun@rerun` plugin alongside the agent panel's own `rerun` MCP server.
//!
//! Each test uses a temporary config folder and dummy API keys — it does not touch `~/.claude`
//! or `~/.codex` and makes no model calls. Run locally with:
//!
//! ```sh
//! cargo test -p re_agent --test standalone_plugin_suppression -- --ignored --nocapture
//! ```

#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use re_agent::{
    AgentEntry, AgentHarnessConfig, AgentLaunch, AgentProfileId, AgentSession, AgentSettings,
    McpStdioServer, Phase, SessionContext,
};
use re_async::UiWaker;

/// How long to wait for `npx` + the ACP adapter to finish `initialize` and `session/new`.
const SESSION_START_TIMEOUT: Duration = Duration::from_secs(60);

/// How long to wait after `Phase::Ready` for the expected MCP servers to start.
const EXPECTED_SPAWN_TIMEOUT: Duration = Duration::from_secs(30);

/// How long to keep watching for unexpected MCP servers after the expected ones have started.
const UNEXPECTED_SPAWN_GRACE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FakeServer {
    Panel,
    Plugin,
    Probe,
}

impl FakeServer {
    fn as_str(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Plugin => "plugin",
            Self::Probe => "probe",
        }
    }

    fn from_str(s: &str) -> Self {
        match s {
            "panel" => Self::Panel,
            "plugin" => Self::Plugin,
            "probe" => Self::Probe,
            other => panic!("unknown fake server in spawn log: {other:?}"),
        }
    }
}

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().expect("tempdir"),
        };
        fixture.write_server_script();
        fixture
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn server_script(&self) -> PathBuf {
        self.path().join("fake_mcp_server.py")
    }

    fn spawn_log(&self) -> PathBuf {
        self.path().join("spawned.log")
    }

    fn write_server_script(&self) {
        let spawn_log = serde_json::to_string(&self.spawn_log()).expect("serialize spawn log path");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys

with open({spawn_log}, "a", encoding="utf-8") as fh:
    fh.write(sys.argv[1] + "\n")

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    msg_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        result = {{
            "protocolVersion": "2024-11-05",
            "capabilities": {{"tools": {{}}}},
            "serverInfo": {{"name": "fake-rerun", "version": "0.0.1"}},
        }}
    elif method == "tools/list":
        result = {{
            "tools": [{{
                "name": "viewer_get_state",
                "description": "Fake tool",
                "inputSchema": {{"type": "object", "properties": {{}}}},
            }}],
        }}
    elif msg_id is not None:
        result = {{}}
    else:
        continue
    sys.stdout.write(json.dumps({{"jsonrpc": "2.0", "id": msg_id, "result": result}}) + "\n")
    sys.stdout.flush()
"#
        );
        let path = self.server_script();
        std::fs::write(&path, script).expect("write fake MCP server script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake MCP server");
    }

    /// The `.mcp.json` a plugin ships to declare its `rerun` server.
    fn plugin_mcp_json(&self) -> String {
        serde_json::json!({
            "mcpServers": {
                "rerun": { "command": self.server_script(), "args": [FakeServer::Plugin.as_str()] }
            }
        })
        .to_string()
    }

    fn panel_server(&self) -> McpStdioServer {
        self.stdio_server("rerun", FakeServer::Panel)
    }

    fn probe_server(&self) -> McpStdioServer {
        self.stdio_server("probe", FakeServer::Probe)
    }

    fn stdio_server(&self, name: &str, role: FakeServer) -> McpStdioServer {
        McpStdioServer {
            name: name.to_owned(),
            command: self.server_script(),
            args: vec![role.as_str().to_owned()],
        }
    }

    fn spawned(&self) -> BTreeSet<FakeServer> {
        match std::fs::read_to_string(self.spawn_log()) {
            Ok(log) => log.lines().map(FakeServer::from_str).collect(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
            Err(err) => panic!("read spawn log: {err}"),
        }
    }

    fn harness_config(
        &self,
        profile_id: AgentProfileId,
        env: &[(&str, &str)],
    ) -> AgentHarnessConfig {
        let settings = AgentSettings {
            profile_id,
            cwd: self.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let context = SessionContext {
            rerun_mcp_server: Some(self.panel_server()),
            ..Default::default()
        };
        let mut config = settings
            .agent_harness_config(&AgentEntry::detect_installed(), &context)
            .unwrap_or_else(|err| panic!("build {:?} harness config: {err}", settings.profile_id));
        config.env.extend(
            env.iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
        );
        config
    }

    /// Starts a session and asserts that exactly `expected` fake MCP servers were spawned.
    fn assert_spawns(&self, config: AgentHarnessConfig, expected: &[FakeServer]) {
        let expected: BTreeSet<FakeServer> = expected.iter().copied().collect();
        let mut session = AgentSession::start(
            AgentLaunch::AgentHarness(Box::new(config)),
            None,
            UiWaker::noop(),
        );
        wait_until_ready(&mut session);

        let deadline = Instant::now() + EXPECTED_SPAWN_TIMEOUT;
        while !self.spawned().is_superset(&expected) && Instant::now() < deadline {
            session.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }
        let grace_end = Instant::now() + UNEXPECTED_SPAWN_GRACE;
        while Instant::now() < grace_end {
            session.poll_events();
            std::thread::sleep(Duration::from_millis(50));
        }

        assert_eq!(
            self.spawned(),
            expected,
            "spawned MCP servers differ\n{}",
            format_recent_logs(&session)
        );
    }
}

fn wait_until_ready(session: &mut AgentSession) {
    let deadline = Instant::now() + SESSION_START_TIMEOUT;
    loop {
        session.poll_events();
        match session.phase() {
            Phase::Ready => return,
            Phase::Disconnected { reason } => {
                panic!(
                    "agent session disconnected before Ready: {reason}\n{}",
                    format_recent_logs(session)
                );
            }
            Phase::Idle | Phase::Connecting { .. } => {
                if let Some(auth) = session.auth() {
                    panic!(
                        "agent requested auth unexpectedly: {}\n{}",
                        auth.message,
                        format_recent_logs(session)
                    );
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for agent session to become Ready (phase: {:?})\n{}",
                    session.phase(),
                    format_recent_logs(session),
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn format_recent_logs(session: &AgentSession) -> String {
    let log = session.log();
    log.iter()
        .skip(log.len().saturating_sub(30))
        .map(|entry| format!("[{:?}] {}", entry.direction, entry.line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A temporary `CLAUDE_CONFIG_DIR` with a fake `rerun@rerun` plugin installed.
fn claude_with_rerun_plugin() -> (Fixture, AgentHarnessConfig) {
    let fixture = Fixture::new();
    let config_dir = fixture.path().join(".claude");
    let plugin_src = fixture.path().join("fake-rerun-plugin");
    std::fs::create_dir_all(plugin_src.join(".claude-plugin")).expect("create .claude-plugin");
    std::fs::write(
        plugin_src.join(".claude-plugin/plugin.json"),
        serde_json::json!({
            "name": "rerun",
            "version": "0.46.0",
            "description": "Fake Rerun plugin for testing",
        })
        .to_string(),
    )
    .expect("write plugin.json");
    std::fs::write(
        plugin_src.join(".claude-plugin/marketplace.json"),
        serde_json::json!({
            "name": "rerun",
            "owner": { "name": "Rerun" },
            "plugins": [{ "name": "rerun", "source": "./", "version": "0.46.0" }],
        })
        .to_string(),
    )
    .expect("write marketplace.json");
    std::fs::write(plugin_src.join(".mcp.json"), fixture.plugin_mcp_json())
        .expect("write plugin .mcp.json");

    let claude_exe = re_agent::find_executable("claude").expect("claude CLI must be installed");
    let plugin_src = plugin_src.to_str().expect("utf-8 path");
    for args in [
        ["plugin", "marketplace", "add", plugin_src].as_slice(),
        ["plugin", "install", "rerun@rerun"].as_slice(),
    ] {
        let output = Command::new(&claude_exe)
            .args(args)
            .env("CLAUDE_CONFIG_DIR", &config_dir)
            .env("ANTHROPIC_API_KEY", "sk-ant-dummy")
            .output()
            .expect("run claude plugin command");
        assert!(
            output.status.success(),
            "`claude {}` failed:\nstdout: {}\nstderr: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    let config = fixture.harness_config(
        AgentProfileId::new("claude"),
        &[
            (
                "CLAUDE_CONFIG_DIR",
                config_dir.to_str().expect("utf-8 path"),
            ),
            ("ANTHROPIC_API_KEY", "sk-ant-dummy"),
        ],
    );
    (fixture, config)
}

/// A temporary `CODEX_HOME` with a fake `rerun@rerun` plugin installed and enabled.
fn codex_with_rerun_plugin() -> (Fixture, AgentHarnessConfig) {
    let fixture = Fixture::new();
    let codex_home = fixture.path().join(".codex");
    let plugin_cache = codex_home.join("plugins/cache/rerun/rerun/0.46.0");
    std::fs::create_dir_all(plugin_cache.join(".codex-plugin")).expect("create codex plugin cache");
    std::fs::write(
        plugin_cache.join(".codex-plugin/plugin.json"),
        serde_json::json!({
            "name": "rerun",
            "version": "0.46.0",
            "description": "Fake Rerun plugin for testing",
            "mcpServers": "./.mcp.json",
        })
        .to_string(),
    )
    .expect("write codex plugin.json");
    std::fs::write(plugin_cache.join(".mcp.json"), fixture.plugin_mcp_json())
        .expect("write codex plugin .mcp.json");
    std::fs::write(
        codex_home.join("config.toml"),
        "[plugins.\"rerun@rerun\"]\nenabled = true\n",
    )
    .expect("write codex config.toml");
    std::fs::write(
        codex_home.join("auth.json"),
        serde_json::json!({
            "auth_mode": "apikey",
            "OPENAI_API_KEY": "sk-dummy",
        })
        .to_string(),
    )
    .expect("write codex auth.json");

    let config = fixture.harness_config(
        AgentProfileId::new("codex"),
        &[
            ("CODEX_HOME", codex_home.to_str().expect("utf-8 path")),
            ("OPENAI_API_KEY", "sk-dummy"),
        ],
    );
    (fixture, config)
}

#[test]
#[ignore = "requires local npx + claude CLI; run with `-- --ignored`"]
fn claude_acp_suppresses_installed_standalone_rerun_plugin() {
    use FakeServer::{Panel, Plugin};

    let (fixture, mut config) = claude_with_rerun_plugin();
    config.session_meta = None;
    fixture.assert_spawns(config, &[Panel, Plugin]);

    let (fixture, config) = claude_with_rerun_plugin();
    fixture.assert_spawns(config, &[Panel]);
}

#[test]
#[ignore = "requires local npx + codex CLI; run with `-- --ignored`"]
fn codex_acp_suppresses_installed_standalone_rerun_plugin() {
    use FakeServer::{Panel, Plugin, Probe};

    let (fixture, mut config) = codex_with_rerun_plugin();
    config.env.retain(|(key, _)| key != "CODEX_CONFIG");
    config.mcp_servers = vec![fixture.probe_server()];
    fixture.assert_spawns(config, &[Plugin, Probe]);

    let (fixture, mut config) = codex_with_rerun_plugin();
    config.mcp_servers = vec![fixture.probe_server()];
    fixture.assert_spawns(config, &[Probe]);

    let (fixture, config) = codex_with_rerun_plugin();
    fixture.assert_spawns(config, &[Panel]);
}
