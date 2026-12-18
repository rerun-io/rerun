//! Snapshot tests for the agent panel, fed with a scripted session instead of a real agent.

use std::path::PathBuf;

use egui::Vec2;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use re_agent::LineDirection;
use re_agent::acp::schema::v1::{
    AuthMethod, AuthMethodTerminal, ConfigOptionUpdate, ContentBlock, ContentChunk, Diff,
    Implementation, PermissionOption, PermissionOptionKind, Plan, PlanEntry, PlanEntryPriority,
    PlanEntryStatus, RequestPermissionRequest, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigSelectOption, SessionId, SessionUpdate, TextContent, ToolCall, ToolCallContent,
    ToolCallLocation, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind, UsageUpdate,
};
use re_agent::{
    AgentEntry, AgentEvent, AgentProfile, AgentProfileId, AgentSession, AgentSettings,
    McpStdioServer, ModelApiProvider, Prompt, PromptImage, SessionContext,
};
use re_agent_ui::{AgentPanel, RECOMMENDED_WIDTH};

/// As wide as a host is meant to make the panel, so the snapshots show what users see.
const SIZE: Vec2 = Vec2::new(RECOMMENDED_WIDTH, 800.0);

fn harness(panel: AgentPanel) -> egui_kittest::Harness<'static, AgentPanel> {
    re_ui::testing::new_harness(re_ui::testing::TestOptions::Gui, SIZE).build_ui_state(
        |ui, panel: &mut AgentPanel| {
            panel.ui(ui);
        },
        panel,
    )
}

/// Runs a fixed number of steps, for a test that snapshots a loading indicator.
///
/// The indicator repaints every frame, so the harness never settles, and
/// [`egui_kittest::Harness::run`] would panic.
///
/// The indicator is animated by time, and the harness advances time by a fixed amount per step.
/// So a snapshot of the indicator depends on every wait since the harness was built,
/// including the waits before the indicator shows.
fn run_with_loading_indicator(harness: &mut egui_kittest::Harness<'_, AgentPanel>) {
    // The default `max_steps` of the harness.
    harness.run_steps(4);
}

fn snapshot(name: &str, panel: AgentPanel) {
    let mut harness = harness(panel);
    // Some of the panels show a loading indicator, e.g. while the agent is busy.
    run_with_loading_indicator(&mut harness);
    harness.snapshot(name);
}

/// Snapshots the composer's settings menu with its submenu for `setting` open.
///
/// `summary` is part of the settings button's text, e.g. the current model.
fn snapshot_settings_submenu(name: &str, panel: AgentPanel, summary: &str, setting: &str) {
    let mut harness = harness(panel);
    harness.run();
    super::open_settings_submenu(&mut harness, summary, setting);
    harness.snapshot(name);
}

fn settings() -> AgentSettings {
    AgentSettings {
        profile_id: AgentProfileId::new("claude"),
        cwd: "/home/user/robot-project".to_owned(),
        ..Default::default()
    }
}

/// A fixed set of agents, so the snapshot does not depend on what is installed on the machine.
fn panel() -> AgentPanel {
    let agents = AgentProfile::builtin()
        .into_iter()
        .map(|profile| {
            let installed = matches!(profile.id.as_str(), "claude" | "codex");
            AgentEntry {
                install: if installed {
                    re_agent::AgentInstall::Ready(
                        PathBuf::from("/usr/local/bin").join(&profile.command),
                    )
                } else {
                    re_agent::AgentInstall::NotInstalled
                },
                profile,
            }
        })
        .collect();
    let mut panel = AgentPanel::with_agents(settings(), None, agents, Vec::new());
    panel.set_example_prompts(crate::example_prompts());
    panel.set_context(SessionContext {
        rerun_mcp_server: Some(McpStdioServer {
            name: "rerun".to_owned(),
            command: PathBuf::from("rerun"),
            args: vec!["mcp".to_owned()],
        }),
        ..Default::default()
    });
    panel
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text(TextContent::new(text))
}

/// Opens a session so the chat view is shown, with the mode picker populated.
fn open_session(session: &mut AgentSession) {
    session.handle_event(AgentEvent::Initialized {
        agent_info: None,
        capabilities: Box::default(),
        auth_methods: Vec::new(),
    });
    session.handle_event(AgentEvent::SessionStarted {
        session_id: SessionId::new("test-session"),
        origin: re_agent::SessionOrigin::New,
        config_options: vec![mode_config_option()],
    });
}

fn mode_config_option() -> SessionConfigOption {
    SessionConfigOption::select(
        "mode",
        "Mode",
        "default",
        vec![
            SessionConfigSelectOption::new("default", "Manual"),
            SessionConfigSelectOption::new("acceptEdits", "Accept edits"),
            SessionConfigSelectOption::new("bypassPermissions", "Bypass permissions"),
        ],
    )
    .category(SessionConfigOptionCategory::Mode)
}

/// Clicking into the custom command selects "Custom command", so what is typed there is used.
#[test]
fn clicking_the_custom_command_selects_it() {
    let mut harness = harness(panel());
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        AgentProfileId::new("claude")
    );

    harness
        .get_by_label("Other agents and custom command")
        .click();
    harness.run();
    harness.get_by_role(egui::Role::TextInput).click();
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        AgentProfileId::CUSTOM
    );
}

/// A first run on a machine with none of the agents installed, and keys for `model_apis`.
fn first_run_without_agents(available_model_apis: Vec<ModelApiProvider>) -> AgentPanel {
    let agents = AgentProfile::builtin()
        .into_iter()
        .map(|profile| AgentEntry {
            profile,
            install: re_agent::AgentInstall::NotInstalled,
        })
        .collect();
    let settings = AgentSettings {
        profile_id: AgentProfileId::default(),
        ..settings()
    };
    AgentPanel::with_agents(settings, None, agents, available_model_apis)
}

/// With no agent and no key, a model API is preselected, and the screen says how to get a key.
#[test]
fn setup_screen_without_agents_or_keys() {
    let mut harness = harness(first_run_without_agents(Vec::new()));
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        ModelApiProvider::Anthropic.profile_id()
    );
    assert!(harness.get_by_label("Start").accesskit_node().is_disabled());
    harness.snapshot("setup_screen_without_agents_or_keys");
}

/// With no agent found, picking the local card lists every agent and a custom command.
#[test]
fn setup_screen_local_card_without_agents() {
    let mut harness = harness(first_run_without_agents(Vec::new()));
    harness.run();
    harness
        .get_by_label("A coding agent on this machine")
        .click();
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        AgentProfileId::CUSTOM
    );
    harness.snapshot("setup_screen_local_card_without_agents");
}

/// An agent that is not installed can still be picked, to see how to install it.
#[test]
fn picking_an_agent_that_is_not_installed() {
    let mut harness = harness(first_run_without_agents(Vec::new()));
    harness.run();
    harness
        .get_by_label("A coding agent on this machine")
        .click();
    harness.run();
    harness.get_by_label("Antigravity CLI").click();
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        AgentProfileId::new("antigravity")
    );
    harness.get_by_label("Antigravity CLI is not installed.");
    harness.get_by_label("Download from https://antigravity.google/download#antigravity-cli");
    assert!(
        harness
            .get_by_label("Finish setup to start")
            .accesskit_node()
            .is_disabled()
    );
}

/// Claude Code installed without Node.js: the local card picks it and says what is missing.
#[test]
fn setup_screen_agent_needs_setup() {
    let agents = AgentProfile::builtin()
        .into_iter()
        .map(|profile| AgentEntry {
            install: if profile.id == AgentProfileId::new("claude") {
                re_agent::AgentInstall::NeedsCommand {
                    cli: PathBuf::from("/home/user/.local/bin/claude"),
                }
            } else {
                re_agent::AgentInstall::NotInstalled
            },
            profile,
        })
        .collect();
    let settings = AgentSettings {
        profile_id: AgentProfileId::default(),
        ..settings()
    };
    let mut harness = harness(AgentPanel::with_agents(settings, None, agents, Vec::new()));
    harness.run();
    harness
        .get_by_label("A coding agent on this machine")
        .click();
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        AgentProfileId::new("claude")
    );
    harness.get_by_label(
        "Claude Code is installed, but the panel starts it with npx, which was not found.",
    );
    assert!(
        harness
            .get_by_label("Finish setup to start")
            .accesskit_node()
            .is_disabled()
    );
    harness.snapshot("setup_screen_agent_needs_setup");
}

/// A saved agent that is no longer found shows how to install it again.
#[test]
fn saved_agent_no_longer_found() {
    let agents = AgentProfile::builtin()
        .into_iter()
        .map(|profile| AgentEntry {
            profile,
            install: re_agent::AgentInstall::NotInstalled,
        })
        .collect();
    let mut harness = harness(AgentPanel::with_agents(
        settings(),
        None,
        agents,
        Vec::new(),
    ));
    harness.run();
    assert!(
        harness
            .get_by_label("Finish setup to start")
            .accesskit_node()
            .is_disabled()
    );
    harness.get_by_label("Claude Code is not installed.");
}

/// With no agent but a key, the model API with the key is preselected, ready to start.
#[test]
fn setup_screen_without_agents_with_a_key() {
    let mut harness = harness(first_run_without_agents(vec![ModelApiProvider::OpenAi]));
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        ModelApiProvider::OpenAi.profile_id()
    );
    assert!(!harness.get_by_label("Start").accesskit_node().is_disabled());
}

/// Picking the model-API card selects a provider even without a key, so the screen can say
/// which variable to set.
#[test]
fn picking_the_model_api_card_without_a_key() {
    let mut harness = harness(panel());
    harness.run();

    harness
        .get_by_label("A model API with your own key")
        .click();
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        ModelApiProvider::Anthropic.profile_id()
    );
    harness.snapshot("setup_screen_model_api");
}

/// Picking the local card back must not be undone by the model-API card in the same frame.
#[test]
fn picking_the_local_card_after_the_model_api_card() {
    let mut harness = harness(panel());
    harness.run();

    harness
        .get_by_label("A model API with your own key")
        .click();
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        ModelApiProvider::Anthropic.profile_id()
    );

    harness
        .get_by_label("A coding agent on this machine")
        .click();
    harness.run();
    assert_eq!(
        harness.state().settings().profile_id,
        AgentProfileId::new("claude")
    );
}

#[test]
fn setup_screen() {
    snapshot("setup_screen", panel());
}

/// Clicking "Advanced" opens it without leaving a focus outline behind.
#[test]
fn setup_screen_advanced() {
    let mut harness = harness(panel());
    harness.run();
    harness.get_by_label("Advanced").click();
    harness.run();
    harness.snapshot("setup_screen_advanced");

    harness.get_by_label("MCP servers").scroll_to_me();
    harness.remove_cursor();
    harness.run();
    harness.snapshot("setup_screen_advanced_scrolled");
}

/// A phrase that only appears once the particulars are on screen.
const DETAILS_FRAGMENT: &str = "processed on Rerun's behalf by PostHog";

fn snapshot_hovering(name: &str, label: &str) {
    let mut harness = harness(panel());
    harness.run();
    harness.get_by_label_contains(label).hover();
    harness.try_run_realtime().ok();
    harness.snapshot(name);
}

/// The particulars are only ever a hover away, so snapshot them where the reader meets them.
#[test]
fn prompt_sharing_details_from_the_checkbox() {
    snapshot_hovering(
        "prompt_sharing_details_checkbox",
        "Share anonymized prompts with Rerun",
    );
}

#[test]
fn prompt_sharing_details_from_the_link() {
    snapshot_hovering("prompt_sharing_details_link", "Details");
}

/// Clicking "Details" opens the particulars, for readers without a steady hover.
#[test]
fn analytics_details_open_on_click() {
    let mut harness = harness(panel());
    harness.run();
    assert_eq!(
        harness
            .query_all_by_label_contains(DETAILS_FRAGMENT)
            .count(),
        0,
        "the details should start closed"
    );

    harness.get_by_label("Details").click();
    harness.run();
    assert_eq!(
        harness
            .query_all_by_label_contains(DETAILS_FRAGMENT)
            .count(),
        1,
        "clicking should open the details"
    );
}

/// Sharing starts off, the checkbox turns it on, and both states say what they mean.
///
/// The unticked state is in the `setup_screen` snapshot, which is where the panel starts.
#[test]
fn redacted_prompt_sharing_is_opt_in() {
    let mut harness = harness(panel());
    harness.run();

    // The checkbox must be reachable without expanding "Advanced":
    assert!(!harness.state().settings().share_redacted_prompts);
    harness
        .get_by_label_contains("Share anonymized prompts with Rerun")
        .click();
    harness.run();

    assert!(harness.state().settings().share_redacted_prompts);
    harness.snapshot("setup_screen_prompt_sharing_on");
}

#[test]
fn chat_conversation() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    let updates = [
        SessionUpdate::AgentThoughtChunk(ContentChunk::new(text(
            "The user wants the camera to show up. I should look at the logging code first.",
        ))),
        SessionUpdate::ToolCall(
            ToolCall::new("read-1", "Read log_cameras.py")
                .kind(ToolKind::Read)
                .status(ToolCallStatus::Completed)
                .locations(vec![
                    ToolCallLocation::new(PathBuf::from("src/log_cameras.py")).line(42),
                ]),
        ),
        SessionUpdate::ToolCall(
            ToolCall::new("edit-1", "Fix the entity path")
                .kind(ToolKind::Edit)
                .status(ToolCallStatus::Completed)
                .content(vec![ToolCallContent::from(
                    Diff::new(
                        PathBuf::from("src/log_cameras.py"),
                        "rr.log(\"world/camera/left\", rr.Image(left))\n",
                    )
                    .old_text("rr.log(\"world/camera_left\", rr.Image(left))\n"),
                )]),
        ),
        SessionUpdate::ToolCall(
            ToolCall::new("mcp-1", "mcp__rerun__viewer_state")
                .kind(ToolKind::Other)
                .status(ToolCallStatus::Failed)
                .raw_input(serde_json::json!({}))
                .raw_output(serde_json::json!(
                    "transport error: no viewer listening on http://127.0.0.1:9876"
                )),
        ),
        SessionUpdate::ToolCall(
            ToolCall::new("search-1", "Grep for camera_left")
                .kind(ToolKind::Search)
                .status(ToolCallStatus::InProgress),
        ),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(text(
            "Found it. The left camera was logged under `world/camera_left`, but the blueprint expects `world/camera/left`.\n\n",
        ))),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(text(
            "I changed the entity path:\n\n```python\nrr.log(\"world/camera/left\", rr.Image(left))\n```\n\nNext steps:\n\n1. Re-run the script\n2. Check the viewer\n\nSee https://rerun.com/docs/concepts/entity-path for the entity path rules.\n", // NOLINT: test input; changing it changes the snapshot
        ))),
        SessionUpdate::Plan(Plan::new(vec![
            PlanEntry::new(
                "Find where the camera is logged",
                PlanEntryPriority::High,
                PlanEntryStatus::Completed,
            ),
            PlanEntry::new(
                "Fix the entity path",
                PlanEntryPriority::High,
                PlanEntryStatus::InProgress,
            ),
            PlanEntry::new(
                "Verify in the viewer",
                PlanEntryPriority::Medium,
                PlanEntryStatus::Pending,
            ),
        ])),
        SessionUpdate::UsageUpdate(UsageUpdate::new(21_300, 1_000_000)),
    ];

    // The user's own prompt is added by the UI, not by the agent:
    session
        .transcript_mut()
        .push_user("The left camera doesn't show up in the viewer. Fix it.".into());
    for update in updates {
        session.handle_event(AgentEvent::Update(update));
    }

    let mut harness = harness(panel);
    // The last snapshot of this test shows the loading indicator of the running tool call.
    run_with_loading_indicator(&mut harness);
    // No example prompts should be visible in this non-empty chat.
    assert!(harness.query_by_label("Example prompt one").is_none());
    harness.snapshot("chat_conversation");

    // The plan is one line until clicked.
    harness.get_by_label("Plan (1/3)").click();
    run_with_loading_indicator(&mut harness);
    harness.snapshot("chat_plan_expanded");

    // The folded tool calls, with the failed one in red.
    harness.get_by_label("Used 4 tools").click();
    // Off the transcript, so no hover times (which depend on the clock) show up.
    harness.hover_at(egui::pos2(1.0, SIZE.y - 1.0));
    run_with_loading_indicator(&mut harness);
    harness.snapshot("chat_tool_calls_expanded");
}

/// Once a turn has ended, its tool calls fold into one row.
#[test]
fn chat_finished_turn() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    session
        .transcript_mut()
        .push_user("Help me detect missing frames".into());

    let updates = [
        SessionUpdate::AgentMessageChunk(ContentChunk::new(text(
            "I'll start by looking at what's in this recording.",
        ))),
        SessionUpdate::ToolCall(
            ToolCall::new("schema-1", "Read recording schema").status(ToolCallStatus::Completed),
        ),
        SessionUpdate::ToolCall(
            ToolCall::new("blueprint-1", "Check blueprint").status(ToolCallStatus::Completed),
        ),
        SessionUpdate::ToolCall(
            ToolCall::new("run-1", "Run detect_gaps.py")
                .kind(ToolKind::Execute)
                .status(ToolCallStatus::Completed),
        ),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(text(
            "Found 3 gaps in `/camera/wrist`. The other cameras are complete.",
        ))),
    ];
    for update in updates {
        session.handle_event(AgentEvent::Update(update));
    }

    snapshot("chat_finished_turn", panel);
}

#[test]
fn chat_opencode_upgrade_recommendation() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    session.handle_event(AgentEvent::Initialized {
        agent_info: Some(Implementation::new("opencode", "1.19.5").title("OpenCode")),
        capabilities: Box::default(),
        auth_methods: Vec::new(),
    });

    let mut harness = harness(panel);
    harness.run();
    harness.snapshot("chat_opencode_upgrade_recommendation");

    harness.get_by_label("Dismiss").click();
    harness.run();
    assert!(harness.query_by_label("OpenCode v2 recommended").is_none());
}

/// A failed turn shows the error summary, with its details folded away until asked for.
#[test]
fn chat_turn_error() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    session.handle_event(AgentEvent::Initialized {
        agent_info: Some(Implementation::new("opencode", "1.4.2").title("OpenCode")),
        capabilities: Box::default(),
        auth_methods: Vec::new(),
    });
    session
        .transcript_mut()
        .push_user("Help me detect missing frames".into());
    session.handle_event(AgentEvent::TurnFinished(Err(re_agent::TurnError::Agent {
        message: "tools.12.custom.input_schema: input_schema does not support oneOf, allOf, or anyOf at the top level\n- service: session\n- errorName: APIError".to_owned(),
    })));

    let mut harness = harness(panel);
    harness.run();
    harness.snapshot("chat_turn_error");

    harness.get_by_label("Details").click();
    // Off the transcript, so no hover times (which depend on the clock) show up.
    harness.hover_at(egui::pos2(1.0, SIZE.y - 1.0));
    harness.run();
    harness.snapshot("chat_turn_error_details");
}

/// A rejected API key offers to restart the session, which reads the key again.
#[test]
fn chat_model_api_key_rejected() {
    model_api_error_snapshot(
        "chat_model_api_key_rejected",
        "The API key was rejected: invalid x-api-key",
        true,
    );
}

/// Any other model API error offers a plain retry in the same session.
#[test]
fn chat_model_api_rate_limited() {
    model_api_error_snapshot(
        "chat_model_api_rate_limited",
        "The model API is rate limiting requests: rate limit exceeded",
        false,
    );
}

fn model_api_error_snapshot(name: &str, message: &str, api_key_rejected: bool) {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    let transcript = session.transcript_mut();
    transcript.push_user("plot length vs joint spread".into());
    transcript.push_agent_error(re_agent::AgentError {
        source: re_agent::AgentErrorSource::ModelApi {
            provider: re_agent::ModelApiProvider::Anthropic,
        },
        request: re_agent::FailedRequest::Prompt,
        message: message.to_owned(),
        api_key_rejected,
    });

    let mut harness = harness(panel);
    harness.run_steps(4);
    harness.snapshot(name);

    assert_eq!(
        harness.query_by_label("Restart and resend").is_some(),
        api_key_rejected
    );
    assert_eq!(harness.query_by_label("Retry").is_some(), !api_key_rejected);
}

/// Tool calls fold once the turn has ended, failed or not, and expand again on click.
#[test]
fn tool_calls_fold_when_turn_ended() {
    for (second_status, turn_running, folded) in [
        (ToolCallStatus::Completed, false, true),
        (ToolCallStatus::Failed, false, true),
        (ToolCallStatus::Completed, true, false),
    ] {
        let mut panel = panel();
        panel.show_chat();
        let session = panel.session_mut();
        open_session(session);
        session
            .transcript_mut()
            .push_user("Check the recording".into());
        if turn_running {
            session.begin_test_turn();
        }
        for call in [
            ToolCall::new("schema-1", "Read recording schema").status(ToolCallStatus::Completed),
            ToolCall::new("blueprint-1", "Check blueprint").status(second_status),
        ] {
            session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(call)));
        }

        let mut harness = harness(panel);
        assert_eq!(
            harness.query_by_label("Check blueprint").is_none(),
            folded,
            "{second_status:?}, turn running: {turn_running}",
        );

        if folded {
            harness.get_by_label("Used 2 tools").click();
            harness.run();
            harness.get_by_label("Check blueprint");
        }
    }
}

/// Clicking the title of a tool call expands it, not just the triangle.
#[test]
fn tool_call_expands_on_title_click() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    session
        .transcript_mut()
        .push_user("Check the recording".into());
    session.begin_test_turn();
    let call = ToolCall::new("schema-1", "Read recording schema")
        .status(ToolCallStatus::Completed)
        .raw_input(serde_json::json!({ "entity": "/world" }));
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(call)));

    let mut harness = harness(panel);
    assert!(
        harness.query_by_label("Input").is_none(),
        "a completed tool call starts collapsed"
    );

    harness.get_by_label("Read recording schema").click();
    re_ui::testing::step_until("the tool call is expanded", &mut harness, |harness| {
        harness.query_by_label("Input").is_some()
    });
}

/// Hovering an entry shows when it was created.
#[test]
fn chat_hover_timestamp() {
    crate::use_utc();

    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    session.transcript_mut().push_user("open a dataset".into());
    session.handle_event(AgentEvent::Update(SessionUpdate::AgentMessageChunk(
        ContentChunk::new(text("Check viewer for servers and datasets first.\n")),
    )));
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("search-1", "ToolSearch")
            .kind(ToolKind::Search)
            .status(ToolCallStatus::Completed),
    )));
    session.transcript_mut().push_user(
        "The left camera doesn't show up in the viewer. Fix it. \
         And here is a much longer sentence so that the prompt wraps over several lines."
            .into(),
    );
    crate::pin_entry_times(session);

    let mut harness = harness(panel);
    harness.run();

    harness.get_by_label_contains("ToolSearch").hover();
    harness.try_run_realtime().ok();
    harness.snapshot("chat_hover_timestamp_one_line");

    // The header shows the same text, so pick the message below it.
    harness
        .get_all_by_label("open a dataset")
        .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .expect("the user message")
        .hover();
    harness.try_run_realtime().ok();
    harness.snapshot("chat_hover_timestamp_user");

    harness
        .get_by_label_contains("much longer sentence")
        .hover();
    harness.try_run_realtime().ok();
    harness.snapshot("chat_hover_timestamp_multi_line");
}

/// A user message taller than the panel still shows its timestamp when its top is scrolled away.
///
/// Scrolled up by a line and a half, so the snapshot also shows the conversation being clipped
/// at both the header and the composer frame.
#[test]
fn chat_hover_timestamp_user_scrolled() {
    crate::use_utc();

    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    let lines = (1..=80).map(|i| format!("Line {i}")).collect::<Vec<_>>();
    session.transcript_mut().push_user(lines.join("\n").into());
    crate::pin_entry_times(session);

    let mut harness = harness(panel);
    harness.run();

    let bubble = harness.get_by_label_contains("Line 80").rect();
    harness.hover_at(egui::pos2(bubble.center().x, bubble.bottom() - 100.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 30.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    harness.try_run_realtime().ok();
    harness.snapshot("chat_hover_timestamp_user_scrolled");
}

/// A long paste scrolls inside the input instead of pushing the transcript out of the panel.
#[test]
fn chat_long_prompt() {
    let mut panel = panel();
    panel.show_chat();
    open_session(panel.session_mut());

    let mut harness = harness(panel);
    harness.run();
    let lines = (1..=100).map(|i| format!("row {i}")).collect::<Vec<_>>();
    let input = harness.get_by_role(egui::Role::MultilineTextInput);
    input.focus();
    input.type_text(&lines.join("\n"));
    harness.run();
    harness
        .get_by_role(egui::Role::MultilineTextInput)
        .type_text("x");
    harness.run();
    harness.snapshot("chat_long_prompt");
}

/// A small solid image, standing in for a pasted screenshot.
fn pasted_image() -> PromptImage {
    let resolution = [64, 48];
    let pixels = image::RgbImage::from_pixel(64, 48, image::Rgb([90, 120, 160]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(pixels)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("a solid PNG always encodes");
    PromptImage {
        bytes: bytes.into(),
        mime_type: re_media_type::MediaType::PNG,
        resolution,
    }
}

/// A pasted image stays in the history, so the conversation still reads as a whole later on.
#[test]
fn chat_pasted_image() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    session.transcript_mut().push_user(Prompt {
        text: "What is wrong with this plot?".to_owned(),
        images: vec![pasted_image()],
    });

    snapshot("chat_pasted_image", panel);
}

/// An MCP server that failed to start is an error in the transcript, with what Rerun asked for.
#[test]
fn chat_mcp_startup_failure() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    session
        .transcript_mut()
        .push_mcp_startup_failure(re_agent::McpStartupFailure {
            server_name: "rerun".to_owned(),
            error_msg: "missing field `cacheScope`".to_owned(),
            requested_command: Some(PathBuf::from("rerun")),
            requested_args: vec![
                "mcp".to_owned(),
                "--endpoint".to_owned(),
                "rerun+http://127.0.0.1:9876/relay".to_owned(),
            ],
            hint: Some("Update the agent's ACP adapter, then restart the agent.".to_owned()),
        });

    snapshot("chat_mcp_startup_failure", panel);
}

#[test]
fn chat_permission_request() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    session
        .transcript_mut()
        .push_user("Create a file /tmp/probe.txt containing the word 'probe'.".into());
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("exec-1", "Write probe file")
            .kind(ToolKind::Execute)
            .status(ToolCallStatus::Pending)
            .raw_input(serde_json::json!({
                "command": "echo probe > /tmp/probe.txt",
                "description": "Write probe file",
            })),
    )));
    session.push_test_permission_request(RequestPermissionRequest::new(
        SessionId::new("test-session"),
        ToolCallUpdate::new("exec-1", ToolCallUpdateFields::new()),
        vec![
            PermissionOption::new("allow", "Yes", PermissionOptionKind::AllowOnce),
            PermissionOption::new(
                "allow-always",
                "Yes, and allow access to tmp/",
                PermissionOptionKind::AllowAlways,
            ),
            PermissionOption::new("reject", "No", PermissionOptionKind::RejectOnce),
        ],
    ));

    snapshot("chat_permission_request", panel);
}

#[test]
fn chat_permission_request_long_paths() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    let directory = "/Users/example/Library/Caches/io.rerun.Rerun/agent/agent_context/skills";
    session.push_test_permission_request(RequestPermissionRequest::new(
        SessionId::new("test-session"),
        ToolCallUpdate::new(
            "read-1",
            ToolCallUpdateFields::new()
                .title(directory)
                .raw_input(serde_json::json!({
                    "filepath": format!("{directory}/query-catalog/SKILL.md"),
                    "parentDir": directory,
                })),
        ),
        vec![
            PermissionOption::new("allow", "Yes", PermissionOptionKind::AllowOnce),
            PermissionOption::new(
                "allow-always",
                "Always allow",
                PermissionOptionKind::AllowAlways,
            ),
            PermissionOption::new("reject", "No", PermissionOptionKind::RejectOnce),
        ],
    ));

    let mut harness = harness(panel);
    harness.run();
    assert_answer_buttons_visible(&harness);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE);
    let button = harness.get_by_label("Always allow").rect();
    assert!(
        screen.contains_rect(button),
        "Always allow button at {button:?} is outside the panel {screen:?}"
    );
    harness.snapshot("chat_permission_request_long_paths");
}

fn long_command_panel(extra_fields: serde_json::Map<String, serde_json::Value>) -> AgentPanel {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    let body = (0..36)
        .map(|index| format!("print(\"step {index}\")"))
        .collect::<Vec<_>>()
        .join("\n");
    let command = format!(
        "mkdir -p /tmp/arm_speed && cat > /tmp/arm_speed/arm_speed.py <<'EOF'\n{body}\nEOF\nuv run python /tmp/arm_speed/arm_speed.py 2>&1 | tail -40"
    );
    let mut raw_input = serde_json::Map::new();
    raw_input.insert("command".to_owned(), command.clone().into());
    raw_input.insert("timeout".to_owned(), 300_000.into());
    raw_input.insert(
        "description".to_owned(),
        "Run arm speed query via uv".into(),
    );
    raw_input.extend(extra_fields);

    session
        .transcript_mut()
        .push_user("Which episodes have the fastest arm?".into());
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("exec-1", command)
            .kind(ToolKind::Execute)
            .status(ToolCallStatus::Pending)
            .raw_input(serde_json::Value::Object(raw_input)),
    )));
    session.push_test_permission_request(RequestPermissionRequest::new(
        SessionId::new("test-session"),
        ToolCallUpdate::new("exec-1", ToolCallUpdateFields::new()),
        vec![
            PermissionOption::new("allow", "Yes", PermissionOptionKind::AllowOnce),
            PermissionOption::new("reject", "No", PermissionOptionKind::RejectOnce),
        ],
    ));
    panel
}

fn assert_answer_buttons_visible(harness: &egui_kittest::Harness<'_, AgentPanel>) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE);
    for label in ["Yes", "No"] {
        let button = harness.get_by_label(label).rect();
        assert!(
            screen.contains_rect(button),
            "{label} button at {button:?} is outside the panel {screen:?}"
        );
    }
}

#[test]
fn chat_permission_request_long_command() {
    let mut harness = harness(long_command_panel(serde_json::Map::new()));
    harness.run();
    assert_answer_buttons_visible(&harness);
    harness.snapshot("chat_permission_request_long_command");
}

#[test]
fn chat_permission_request_long_command_many_fields() {
    let extra_fields = (0..60)
        .map(|index| (format!("env_{index}"), format!("value {index}").into()))
        .collect();
    let mut harness = harness(long_command_panel(extra_fields));
    harness.run();
    assert_answer_buttons_visible(&harness);
}

/// The agent log with its direction markers and a stderr line, expanded via the footer toggle.
///
/// Also guards the non-ASCII glyphs the chat relies on (arrows here, `⏎`, `⇧`, `…`, `·` in the
/// other snapshots): a font change that drops one of them shows up as a tofu box.
#[test]
fn chat_agent_log() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    for (direction, line) in [
        (
            LineDirection::Stdin,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#,
        ),
        (
            LineDirection::Stdout,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"claude-agent-acp"}}}"#,
        ),
        (
            LineDirection::Stderr,
            "warning: falling back to the bundled Node.js",
        ),
    ] {
        session.handle_event(AgentEvent::Log {
            direction,
            line: line.to_owned(),
        });
    }

    let mut harness = re_ui::testing::new_harness(re_ui::testing::TestOptions::Gui, SIZE)
        .build_ui_state(
            |ui, panel: &mut AgentPanel| {
                panel.ui(ui);
            },
            panel,
        );
    harness.run();
    harness.get_by_label("Manual").click();
    harness.run();
    harness.snapshot("chat_agent_log_menu");
    harness.get_by_label("Show agent log").click();
    harness.remove_cursor();
    harness.run();
    harness.snapshot("chat_agent_log");

    // Dragging the top edge of the log panel to the bottom closes it.
    let log_top = harness.get_by_label_contains("initialize").rect().top() - 8.0;
    let edge = egui::pos2(SIZE.x / 2.0, log_top);
    harness.hover_at(edge);
    harness.run();
    harness.drag_at(edge);
    harness.run();
    harness.hover_at(egui::pos2(edge.x, SIZE.y));
    harness.run();
    harness.drop_at(egui::pos2(edge.x, SIZE.y));
    harness.run();
    harness.get_by_label("Manual").click();
    harness.run();
    assert_eq!(
        harness
            .get_by_label("Show agent log")
            .accesskit_node()
            .toggled(),
        Some(egui::accesskit::Toggled::False),
        "dragging the log panel closed should uncheck it"
    );
}

/// A table wider than the panel must scroll on its own, not widen the messages after it.
#[test]
fn chat_wide_table() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    session
        .transcript_mut()
        .push_user("List the recordings.".into());
    // NOLINT_START: agents write decimal units too
    let table = "| Recording | Application | Timelines | Duration | Size on disk | Notes |\n\
                 |-----------|-------------|-----------|----------|--------------|-------|\n\
                 | `episode_000001` | `warehouse_pick` | `frame`, `time` | 2m 13s | 1.2 GB | left camera missing after frame 800 |\n\
                 | `episode_000002` | `warehouse_pick` | `frame`, `time` | 1m 58s | 1.1 GB | ok |\n";
    // NOLINT_END
    session.handle_event(AgentEvent::Update(SessionUpdate::AgentMessageChunk(
        ContentChunk::new(text(&format!(
            "Two recordings are open:\n\n{table}\nThe first one is the interesting one: the left camera \
             stops being logged after frame 800, which is why the view goes blank there."
        ))),
    )));

    snapshot("chat_wide_table", panel);
}

/// Claude Code's plan mode asks for approval with the whole plan in the tool input.
#[test]
fn chat_plan_approval() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    session
        .transcript_mut()
        .push_user("Make the left camera show up in the viewer.".into());
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("plan-1", "Exit plan mode")
            .kind(ToolKind::SwitchMode)
            .status(ToolCallStatus::Pending)
            .raw_input(serde_json::json!({
                "plan": "# Fix the left camera\n\n## Steps\n\n1. Rename the entity to `world/camera/left`.\n2. Re-run `log_cameras.py`.\n\n| File | Change |\n|------|--------|\n| `log_cameras.py` | entity path |\n",
                "planFilePath": "~/.claude/plans/fix-left-camera.md",
                "allowedPrompts": [{"tool": "Bash", "prompt": "run the script"}],
            })),
    )));
    session.push_test_permission_request(RequestPermissionRequest::new(
        SessionId::new("test-session"),
        ToolCallUpdate::new("plan-1", ToolCallUpdateFields::new()),
        vec![
            PermissionOption::new("allow", "Yes, start", PermissionOptionKind::AllowOnce),
            PermissionOption::new(
                "reject",
                "No, keep planning",
                PermissionOptionKind::RejectOnce,
            ),
        ],
    ));

    let mut harness = re_ui::testing::new_harness(re_ui::testing::TestOptions::Gui, SIZE)
        .build_ui_state(
            |ui, panel: &mut AgentPanel| {
                panel.ui(ui);
            },
            panel,
        );
    harness.run();
    harness.snapshot("chat_plan_approval");

    harness.get_by_label_contains("plan (").click();
    harness.run();
    harness.snapshot("chat_plan_approval_expanded");
}

#[test]
fn chat_empty() {
    let mut panel = panel();
    panel.show_chat();
    open_session(panel.session_mut());

    snapshot("chat_empty", panel);
}

#[test]
fn chat_login_required() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    session.handle_event(AgentEvent::Status("Starting session…".to_owned()));
    session.handle_event(AgentEvent::AuthRequired {
        methods: vec![AuthMethod::Terminal(
            AuthMethodTerminal::new("claude-login", "Log in with Claude Code")
                .description("Opens the browser to sign in to your Anthropic account.")
                .args(vec!["claude".to_owned(), "/login".to_owned()]),
        )],
        message: "Authentication required".to_owned(),
    });

    snapshot("chat_login_required", panel);
}

/// The conversation list, with one conversation in each status.
#[test]
fn conversation_list() {
    enum State {
        NeedsInput,
        Errored,
        Working,
        NewMessage,
        NothingNew,
    }

    let mut panel = panel();
    for (prompt, state) in [
        ("Plot the IMU", State::NothingNew),
        ("Make the rectangle green", State::NewMessage),
        ("Export the wrist camera", State::Working),
        ("Load the dataset", State::Errored),
        ("Find failed grasps", State::NeedsInput),
    ] {
        panel.new_conversation();
        panel.show_chat();
        let session = panel.session_mut();
        open_session(session);
        session.transcript_mut().push_user(prompt.into());
        match state {
            State::NeedsInput => {
                session.begin_test_turn();
                session.push_test_permission_request(RequestPermissionRequest::new(
                    SessionId::new("test-session"),
                    ToolCallUpdate::new("exec-1", ToolCallUpdateFields::new()),
                    vec![PermissionOption::new(
                        "allow",
                        "Yes",
                        PermissionOptionKind::AllowOnce,
                    )],
                ));
            }
            State::Errored => {
                session
                    .transcript_mut()
                    .push_note("The agent stopped: rate limit reached", true);
            }
            State::Working => session.begin_test_turn(),
            State::NewMessage | State::NothingNew => {}
        }
        panel.poll_events();
        if matches!(state, State::NewMessage) {
            // Arrives after the user left, so it is unseen.
            panel
                .session_mut()
                .handle_event(AgentEvent::Update(SessionUpdate::AgentMessageChunk(
                    ContentChunk::new(text("Done!")),
                )));
        }
    }
    panel.new_conversation();
    panel.show_chat();
    open_session(panel.session_mut());

    let mut harness = harness(panel);
    // The snapshot shows the loading indicator of the conversation that is working.
    run_with_loading_indicator(&mut harness);
    harness.get_by_label("Back to conversations").click();
    run_with_loading_indicator(&mut harness);
    // The empty draft still offers prompts alongside conversations with history.
    assert!(harness.query_by_label("Example prompt one").is_some());
    // Hovering shows the close button next to the status.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Make the rectangle green")
        .hover();
    run_with_loading_indicator(&mut harness);
    harness.snapshot("conversation_list");
}

#[test]
fn chat_queued_prompts() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    session
        .transcript_mut()
        .push_user("Make the left camera show up in the viewer.".into());
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("read-1", "Read log_cameras.py")
            .kind(ToolKind::Read)
            .status(ToolCallStatus::InProgress),
    )));
    session.begin_test_turn();
    assert!(session.send_prompt("Then also fix the tests.".into()));
    assert!(session.send_prompt("And update the README:\n- mention the new entity path".into()));

    snapshot("chat_queued_prompts", panel);
}

/// Right after the user sends a prompt, before the agent's first reply, the transcript shows that
/// the agent is working.
#[test]
fn chat_waiting_for_the_first_reply() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);

    session
        .transcript_mut()
        .push_user("Make the left camera show up in the viewer.".into());
    session.begin_test_turn();

    snapshot("chat_waiting_for_the_first_reply", panel);
}

/// The model menu resolves the selected alias and distinguishes Rerun's recommendation.
#[test]
fn chat_model_picker() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    let models = vec![
        SessionConfigSelectOption::new("default", "Default (recommended)")
            .description("Opus 5.5".to_owned()),
        SessionConfigSelectOption::new("opus", "Opus 5.5")
            .description("For complex work and everyday tasks".to_owned()),
        SessionConfigSelectOption::new("sonnet", "Sonnet 5.5")
            .description("Most efficient for simpler tasks".to_owned()),
        SessionConfigSelectOption::new("haiku", "Haiku 4.5")
            .description("Fastest for quick answers".to_owned()),
    ];
    session.handle_event(AgentEvent::Update(SessionUpdate::ConfigOptionUpdate(
        ConfigOptionUpdate::new(vec![
            SessionConfigOption::select("model", "Model", "default", models)
                .category(SessionConfigOptionCategory::Model),
            SessionConfigOption::select(
                "fast",
                "Fast mode",
                "on",
                vec![
                    SessionConfigSelectOption::new("off", "Off"),
                    SessionConfigSelectOption::new("on", "On"),
                ],
            ),
            mode_config_option(),
        ]),
    )));

    snapshot_settings_submenu("chat_model_picker", panel, "Opus 5.5", "Model");
}

#[test]
fn chat_effort_picker() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    let levels = vec![
        SessionConfigSelectOption::new("low", "Low"),
        SessionConfigSelectOption::new("medium", "Medium"),
        SessionConfigSelectOption::new("high", "High"),
        SessionConfigSelectOption::new("max", "Max"),
    ];
    session.handle_event(AgentEvent::Update(SessionUpdate::ConfigOptionUpdate(
        ConfigOptionUpdate::new(vec![
            SessionConfigOption::select(
                "model",
                "Model",
                "opus",
                vec![SessionConfigSelectOption::new("opus", "Opus 5.5")],
            )
            .category(SessionConfigOptionCategory::Model),
            SessionConfigOption::select("effort", "Effort", "high", levels)
                .category(SessionConfigOptionCategory::ThoughtLevel),
            mode_config_option(),
        ]),
    )));

    snapshot_settings_submenu("chat_effort_picker", panel, "Opus 5.5", "Effort");
}

/// The settings button's padding reaches into the composer margin, so its hover background must
/// still stay inside the composer.
#[test]
fn chat_settings_button_hovered() {
    let mut panel = panel();
    panel.show_chat();
    open_session(panel.session_mut());

    let mut harness = harness(panel);
    harness.run();
    harness.get_by_label("Manual").hover();
    harness.run();
    harness.snapshot("chat_settings_button_hovered");
}

/// An agent offering dozens of models gets a scrolling model submenu.
#[test]
fn chat_model_picker_long() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    let models: Vec<_> = (1..=40)
        .map(|index| {
            SessionConfigSelectOption::new(format!("model-{index}"), format!("Gizmo {index}"))
        })
        .collect();
    session.handle_event(AgentEvent::Update(SessionUpdate::ConfigOptionUpdate(
        ConfigOptionUpdate::new(vec![
            SessionConfigOption::select("model", "Model", "model-1", models)
                .category(SessionConfigOptionCategory::Model),
            mode_config_option(),
        ]),
    )));

    snapshot_settings_submenu("chat_model_picker_long", panel, "Gizmo 1", "Model");
}

/// In a narrow panel, the composer footer truncates instead of running under the stop button.
#[test]
fn chat_narrow_composer() {
    let mut panel = panel();
    panel.show_chat();
    let session = panel.session_mut();
    open_session(session);
    session.handle_event(AgentEvent::Update(SessionUpdate::ConfigOptionUpdate(
        ConfigOptionUpdate::new(vec![
            SessionConfigOption::select(
                "model",
                "Model",
                "default",
                vec![SessionConfigSelectOption::new(
                    "default",
                    "Default (recommended)",
                )],
            )
            .category(SessionConfigOptionCategory::Model),
            mode_config_option(),
        ]),
    )));
    session.handle_event(AgentEvent::Update(SessionUpdate::UsageUpdate(
        UsageUpdate::new(21_300, 1_000_000),
    )));
    session.handle_event(AgentEvent::Log {
        direction: LineDirection::Stderr,
        line: "warning: falling back to the bundled Node.js".to_owned(),
    });
    session.begin_test_turn();

    let mut harness =
        re_ui::testing::new_harness(re_ui::testing::TestOptions::Gui, Vec2::new(260.0, 400.0))
            .build_ui_state(
                |ui, panel: &mut AgentPanel| {
                    panel.ui(ui);
                },
                panel,
            );
    harness.run();
    harness.snapshot("chat_narrow_composer");
}
