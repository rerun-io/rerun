//! Live check that each agent profile of the agent panel can use the viewer without connecting.
//!
//! These start the real agent (through its ACP adapter) with `rerun mcp` pointed at a fake viewer
//! that only starts serving after the agent has started, the way a real viewer may. They need
//! Node.js, a logged-in `claude` or `codex`, and a `rerun` executable built from this checkout (`RERUN_BIN`, else `PATH`), and they cost
//! tokens, so they only run with `--ignored`:
//!
//! ```sh
//! cargo nextest run -p re_rerun_mcp --all-features --run-ignored only panel_agents
//! ```

use std::time::{Duration, Instant};

use re_agent::{
    AgentEntry, AgentLaunch, AgentProfileId, AgentSession, AgentSettings, McpStdioServer,
    SessionContext, find_executable,
};
use re_async::{AsyncRuntimeHandle, UiWaker};
use re_rerun_mcp::fake_viewer::FakeViewer;

const TURN_TIMEOUT: Duration = Duration::from_secs(240);
const VIEWER_ID: &str = "fake-viewer";
const VIEWER_START_DELAY: Duration = Duration::from_secs(3);

const PROMPT: &str = "Call the `viewer_get_state` tool of the `rerun` MCP server once, \
and reply with its raw result. Do not call any other tool.";

async fn agent_can_use_the_viewer_without_connecting(profile: &'static str) {
    let rerun = std::env::var_os("RERUN_BIN")
        .map(std::path::PathBuf::from)
        .or_else(|| find_executable("rerun"))
        .expect("a `rerun` executable: set RERUN_BIN, or put one on PATH");
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port");

    let settings = AgentSettings {
        profile_id: AgentProfileId::new(profile),
        ..Default::default()
    };
    let context = SessionContext {
        rerun_mcp_server: Some(McpStdioServer {
            name: "rerun".to_owned(),
            command: rerun,
            args: vec![
                "mcp".to_owned(),
                "--endpoint".to_owned(),
                format!("http://{addr}"),
                "--viewer-id".to_owned(),
                VIEWER_ID.to_owned(),
            ],
        }),
        ..Default::default()
    };
    let launch = settings
        .launch(&AgentEntry::detect_installed(), &context)
        .expect("a launchable agent");
    assert!(matches!(launch, AgentLaunch::AgentHarness(_)));

    let runtime =
        AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen().expect("a tokio runtime");
    let mut session = AgentSession::start(launch, Some(&runtime), UiWaker::noop());

    // Late on purpose: `rerun mcp` has already tried, and failed, to connect at startup.
    tokio::time::sleep(VIEWER_START_DELAY).await;
    let viewer = FakeViewer::serve(addr, Some(VIEWER_ID.into()));

    let start = Instant::now();
    let mut sent = false;
    loop {
        session.poll_events();
        if !sent && session.is_ready() {
            session.set_auto_approve(true);
            assert!(session.send_prompt(PROMPT.into()), "the prompt was sent");
            sent = true;
        }
        if sent && session.has_finished_turn() {
            break;
        }
        assert!(
            start.elapsed() < TURN_TIMEOUT,
            "The agent did not finish in time:\n{}",
            session.transcript().to_plain_text()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    viewer.abort();

    let transcript = session.transcript().to_plain_text();
    assert!(
        transcript.contains("viewer_get_state"),
        "The agent did not call the tool:\n{transcript}"
    );
    assert!(
        !transcript.contains("not connected") && !transcript.contains("viewer_connect"),
        "The agent had to connect by hand:\n{transcript}"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a logged-in `claude`, Node.js, and a `rerun` executable"]
async fn claude_uses_the_viewer_without_connecting() {
    agent_can_use_the_viewer_without_connecting("claude").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a logged-in `codex`, Node.js, and a `rerun` executable"]
async fn codex_uses_the_viewer_without_connecting() {
    agent_can_use_the_viewer_without_connecting("codex").await;
}
