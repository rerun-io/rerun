use std::assert_matches;

use agent_client_protocol_schema::v1::{
    ContentChunk, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    ToolCall, ToolCallContent, ToolCallLocation, ToolCallUpdate, ToolCallUpdateFields,
};
use futures::channel::mpsc::UnboundedReceiver;

use super::*;

fn user_chunk(text: &str) -> AgentEvent {
    AgentEvent::Update(SessionUpdate::UserMessageChunk(ContentChunk::new(
        ContentBlock::Text(TextContent::new(text.to_owned())),
    )))
}

fn session_started(origin: SessionOrigin) -> AgentEvent {
    AgentEvent::SessionStarted {
        session_id: SessionId::new("earlier"),
        config_options: Vec::new(),
        origin,
    }
}

fn user_prompts(session: &AgentSession) -> Vec<&str> {
    session
        .transcript
        .items
        .iter()
        .filter_map(|entry| entry.item.user_prompt())
        .map(|prompt| prompt.text.as_str())
        .collect()
}

#[test]
fn a_loaded_session_replays_prompts_without_the_preamble() {
    let mut session = AgentSession::default();
    session.launch.preamble = Some("You run in the viewer.\nIt is at :9876.".to_owned());
    session
        .transcript
        .push_note("Left over from before the load", false);
    session.handle_event(AgentEvent::LoadingSession);

    // The preamble of an earlier run, which named another port.
    session.handle_event(user_chunk("You run in the viewer.\nIt is at :1234."));
    session.handle_event(user_chunk("First question"));
    session.handle_event(user_chunk("with a second block"));
    session.handle_event(AgentEvent::Update(SessionUpdate::AgentMessageChunk(
        ContentChunk::new(ContentBlock::Text(TextContent::new("An answer"))),
    )));
    session.handle_event(user_chunk("Second question"));
    session.handle_event(session_started(SessionOrigin::Loaded));

    assert_eq!(
        user_prompts(&session),
        ["First question\n\nwith a second block", "Second question"]
    );
    assert_eq!(session.session_id(), Some(&SessionId::new("earlier")));
    assert_eq!(session.history_len(), 3);

    // Once the session is open, prompts are added as they are sent, not as echoed.
    session.handle_event(user_chunk("An echo"));
    assert_eq!(user_prompts(&session).len(), 2);
}

#[test]
fn a_session_that_could_not_be_loaded_drops_what_it_replayed() {
    let mut session = AgentSession::default();
    session.handle_event(AgentEvent::LoadingSession);
    session.handle_event(user_chunk("A question the new session never saw"));
    session.handle_event(session_started(SessionOrigin::New));

    assert!(user_prompts(&session).is_empty());
    assert_eq!(session.history_len(), 0);
    assert!(session.transcript.items.iter().any(|entry| matches!(
        &entry.item,
        TranscriptItem::Note { text, is_error: false } if text.contains("earlier conversation")
    )));
}

/// A session title that an agent derived from our preamble is ignored.
#[test]
fn a_title_made_from_the_preamble_is_ignored() {
    let mut session = AgentSession::default();
    session.launch.preamble = Some("You run in\tthe viewer.\nIt is at :9876.".to_owned());
    let title = |title: &str| {
        AgentEvent::Update(SessionUpdate::SessionInfoUpdate(
            agent_client_protocol_schema::v1::SessionInfoUpdate::new().title(title.to_owned()),
        ))
    };

    session.handle_event(title(
        "You run in the viewer. It is at :1234. What is on screen?",
    ));
    assert_eq!(session.transcript.title, None);

    session.handle_event(title("What is on screen?"));
    assert_eq!(
        session.transcript.title.as_deref(),
        Some("What is on screen?")
    );
}

/// An agent that cannot load sessions replays nothing, but the user is still told.
#[test]
fn a_session_that_was_not_loaded_says_so() {
    let mut session = AgentSession::default();
    session.handle_event(AgentEvent::LoadingSession);
    session.handle_event(session_started(SessionOrigin::New));

    assert!(session.transcript.items.iter().any(|entry| matches!(
        &entry.item,
        TranscriptItem::Note { text, is_error: false } if text.contains("earlier conversation")
    )));
}

#[test]
fn strips_terminal_escapes() {
    for (input, expected) in [
        ("plain", "plain"),
        ("\u{1b}[1;31merror\u{1b}(B\u{1b}[m: x", "error: x"),
        (
            "\u{1b}]8;;https://x.y\u{1b}\\link\u{1b}]8;;\u{1b}\\ text",
            "link text",
        ),
        ("\u{1b}]0;title\u{7}after", "after"),
        ("cut off \u{1b}[31", "cut off "),
    ] {
        assert_eq!(strip_ansi_escapes(input), expected, "input: {input:?}");
    }
}

#[test]
fn the_disconnect_reason_quotes_the_stderr_line_that_explains_it() {
    use LineDirection::{Stderr, Stdout};

    let disconnect_reason = |lines: &[(LineDirection, &str)]| {
        let mut session = AgentSession::default();
        for &(direction, line) in lines {
            session.handle_event(AgentEvent::Log {
                direction,
                line: line.to_owned(),
            });
        }
        session.handle_event(AgentEvent::Disconnected);
        match session.phase() {
            Phase::Disconnected { reason } => reason.clone(),
            phase => panic!("Expected a disconnect, got {phase:?}"),
        }
    };

    assert_eq!(disconnect_reason(&[]), "The agent exited");
    assert_eq!(disconnect_reason(&[(Stdout, "{}")]), "The agent exited");
    assert_eq!(
        disconnect_reason(&[(Stderr, "starting"), (Stderr, "stopped"), (Stderr, "  ")]),
        "The agent exited\n- stopped",
        "Without an error, the last non-empty line explains the exit"
    );
    assert_eq!(
        disconnect_reason(&[
            (Stderr, "\u{1b}[31merror\u{1b}[0m: unknown option '--acp'"),
            (Stderr, "(node:42) DeprecationWarning: punycode"),
            (Stdout, "{}"),
        ]),
        "The agent exited\n- error: unknown option '--acp'",
        "A warning after the error must not hide it"
    );

    let mut stale_error = vec![(Stderr, "error: retrying the MCP server")];
    stale_error.extend([(Stderr, "0 errors"); EXIT_REASON_STDERR_LINES]);
    assert_eq!(
        disconnect_reason(&stale_error),
        "The agent exited\n- 0 errors",
        "An error long before the exit does not explain it"
    );

    let long_line = format!("Error: {}", "ü".repeat(MAX_EXIT_REASON_DETAIL_BYTES));
    assert_eq!(
        disconnect_reason(&[(Stderr, &long_line)]),
        format!(
            "The agent exited\n- {}",
            truncate_bytes(&long_line, MAX_EXIT_REASON_DETAIL_BYTES)
        ),
        "Long lines are cut"
    );
}

#[test]
fn a_login_during_a_load_replays_the_history_only_once() {
    let mut session = AgentSession::default();
    session.handle_event(AgentEvent::LoadingSession);
    session.handle_event(user_chunk("First question"));
    session.handle_event(AgentEvent::AuthRequired {
        methods: Vec::new(),
        message: "Log in".to_owned(),
    });
    session.handle_event(user_chunk("Not part of any replay"));

    session.handle_event(AgentEvent::LoadingSession);
    session.handle_event(user_chunk("First question"));
    session.handle_event(session_started(SessionOrigin::Loaded));
    assert_eq!(user_prompts(&session), ["First question"]);
}

#[test]
fn a_turn_the_earlier_run_quit_during_does_not_spin_forever() {
    let mut session = AgentSession::default();
    session.handle_event(AgentEvent::LoadingSession);
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("call-1", "Read a file").status(ToolCallStatus::InProgress),
    )));
    session.handle_event(session_started(SessionOrigin::Loaded));
    let status = session
        .transcript
        .tool_call(&ToolCallId::new("call-1"))
        .map(|call| call.status);
    assert_eq!(status, Some(ToolCallStatus::Failed));
}

#[test]
fn startup_report() {
    let starting = || {
        let mut session = AgentSession::default();
        session.agent.name = Some("Test Agent".to_owned());
        session.startup = Some(StartupStart::new(AgentBackendKind::AgentHarness));
        session
    };
    let session_started = || AgentEvent::SessionStarted {
        session_id: "session".into(),
        config_options: vec![
            SessionConfigOption::select(
                "model",
                "Model",
                "opus",
                vec![SessionConfigSelectOption::new("opus", "Opus 5.5")],
            )
            .category(SessionConfigOptionCategory::Model),
        ],
        origin: SessionOrigin::New,
    };

    let mut session = starting();
    session.handle_event(AgentEvent::AuthRequired {
        methods: Vec::new(),
        message: String::new(),
    });
    session.handle_event(session_started());
    // Only the first outcome counts: the session is no longer starting.
    session.handle_event(AgentEvent::Disconnected);
    let reports = session.into_reports().startups;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].agent.as_deref(), Some("Test Agent"));
    assert_eq!(reports[0].model.as_deref(), Some("Opus 5.5"));
    assert_eq!(reports[0].outcome, StartupOutcome::Ready);
    assert!(reports[0].auth_required);

    let mut session = starting();
    session.handle_event(AgentEvent::Disconnected);
    let reports = session.into_reports().startups;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].model, None);
    assert_eq!(reports[0].outcome, StartupOutcome::Exited);
    assert!(!reports[0].auth_required);

    let reports = starting().into_reports().startups;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].outcome, StartupOutcome::Stopped);
}

#[cfg(agent_harness_backend)]
#[test]
fn question_answers_and_cancellation_reach_the_agent() {
    use agent_client_protocol::v1::ConnectionTo;
    use agent_client_protocol::{Agent, Channel, Client};
    use agent_client_protocol_schema::v1::{ElicitationAcceptAction, ElicitationContentValue};

    let (client_channel, agent_channel) = Channel::duplex();
    let (done_tx, done_rx) = futures::channel::oneshot::channel();
    futures::executor::block_on(async {
        let client = Client
            .v1()
            .on_receive_request(
                async |request: CreateElicitationRequest, acp_responder, cx| {
                    let (responder, task) = crate::agent_harness::forward_answer(acp_responder);
                    cx.spawn(task)?;
                    let cancel = request.message == "Cancel this question";
                    let mut session = AgentSession::default();
                    session.handle_event(AgentEvent::ElicitationRequest { request, responder });
                    if cancel {
                        drop(session);
                    } else {
                        let id = session.pending_elicitations()[0].id;
                        session.answer_elicitation(
                            id,
                            CreateElicitationResponse::new(ElicitationAcceptAction::new().content(
                                std::collections::BTreeMap::from([(
                                    "environment".to_owned(),
                                    ElicitationContentValue::String("existing".to_owned()),
                                )]),
                            )),
                        );
                    }
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(client_channel, async move |_cx| {
                done_rx.await.expect("agent finished");
                Ok::<_, agent_client_protocol::Error>(())
            });
        let agent =
            Agent
                .v1()
                .connect_with(agent_channel, async move |cx: ConnectionTo<Client>| {
                    let answer = cx.send_request(form_question()).block_task().await?;
                    assert_eq!(
                        serde_json::to_value(answer).expect("response"),
                        serde_json::json!({
                            "action": "accept", "content": { "environment": "existing" }
                        })
                    );
                    let mut request = form_question();
                    request.message = "Cancel this question".to_owned();
                    let answer = cx.send_request(request).block_task().await?;
                    assert_eq!(
                        serde_json::to_value(answer).expect("response"),
                        serde_json::json!({ "action": "cancel" })
                    );
                    done_tx.send(()).expect("client waiting");
                    Ok::<_, agent_client_protocol::Error>(())
                });
        let (client, agent) = futures::join!(client, agent);
        client.expect("client connection");
        agent.expect("agent connection");
    });
}

fn form_question() -> CreateElicitationRequest {
    serde_json::from_value(serde_json::json!({
        "mode": "form",
        "sessionId": "test-session",
        "message": "Which environment?",
        "requestedSchema": {
            "type": "object",
            "properties": { "environment": { "type": "string", "enum": ["existing", "temporary"] } }
        }
    }))
    .expect("valid question")
}

#[test]
fn a_question_waits_on_its_tool_call_or_on_all_of_them() {
    let asking = ToolCallId::new("asking");
    let other = ToolCallId::new("other");

    let mut session = AgentSession::default();
    assert!(!session.is_tool_call_waiting_on_user(&asking));

    let mut scoped = form_question();
    if let ElicitationMode::Form(form) = &mut scoped.mode
        && let ElicitationScope::Session(scope) = &mut form.scope
    {
        scope.tool_call_id = Some(asking.clone());
    }
    session.push_elicitation(scoped, None);
    assert!(session.is_tool_call_waiting_on_user(&asking));
    assert!(!session.is_tool_call_waiting_on_user(&other));

    session.push_elicitation(form_question(), None);
    assert!(
        session.is_tool_call_waiting_on_user(&other),
        "unscoped questions count for all"
    );
}

/// Only a failed prompt that is still the latest one can be retried, and only once the session
/// is idle again; the retry carries the images of the original prompt.
#[test]
fn retryable_prompt() {
    let mut session = AgentSession::default();
    session.handle_event(AgentEvent::SessionStarted {
        session_id: agent_client_protocol_schema::v1::SessionId::new("test-session"),
        config_options: Vec::new(),
        origin: SessionOrigin::New,
    });
    let image = PromptImage {
        bytes: Arc::from([0_u8].as_slice()),
        mime_type: re_media_type::MediaType::PNG,
        resolution: [8, 6],
    };
    session.transcript.push_user(Prompt {
        text: "first".to_owned(),
        images: vec![image.clone()],
    });
    assert!(session.retryable_prompt().is_none(), "nothing failed yet");

    session.handle_event(AgentEvent::Error("Failed to set mode".to_owned()));
    assert!(
        session.retryable_prompt().is_none(),
        "a failed setting change is not a failed prompt"
    );

    session.handle_event(AgentEvent::TurnFinished(Err(crate::TurnError::Agent {
        message: "boom".to_owned(),
    })));
    let (error_index, prompt) = session
        .retryable_prompt()
        .expect("the failed prompt can be retried");
    assert_eq!(error_index, 2);
    assert_eq!(prompt.text, "first");
    assert_eq!(prompt.images.len(), 1);
    assert!(Arc::ptr_eq(&prompt.images[0].bytes, &image.bytes));

    session.transcript.push_user("second".into());
    assert!(
        session.retryable_prompt().is_none(),
        "a newer prompt supersedes the failed one"
    );
}

#[test]
fn questions_require_an_answer_even_with_auto_approve() {
    let mut session = AgentSession::default();
    session.set_auto_approve(true);
    session.push_elicitation(form_question(), None);
    assert_eq!(session.pending_elicitations().len(), 1);
    let id = session.pending_elicitations()[0].id;
    session.answer_elicitation(
        id,
        CreateElicitationResponse::new(ElicitationAction::Decline),
    );
    assert!(session.pending_elicitations().is_empty());
    assert!(session.transcript().to_plain_text().contains("Skipped"));
}

#[test]
fn cancelling_discards_pending_and_late_questions() {
    let mut session = AgentSession::default();
    session.push_elicitation(form_question(), None);
    session.cancel();
    assert!(session.pending_elicitations().is_empty());
    session.push_elicitation(form_question(), None);
    assert!(session.pending_elicitations().is_empty());
}

fn permission_request() -> RequestPermissionRequest {
    RequestPermissionRequest::new(
        "test-session",
        ToolCallUpdate::new("call", ToolCallUpdateFields::new()),
        vec![PermissionOption::new(
            "allow",
            "Allow",
            PermissionOptionKind::AllowOnce,
        )],
    )
}

#[test]
fn cancelling_rejects_late_permission_requests() {
    let mut session = AgentSession::default();
    session.cancel();
    let (responder, mut answer) = Responder::channel();
    session.handle_event(AgentEvent::PermissionRequest {
        request: permission_request(),
        responder,
    });
    assert!(session.pending_permissions().is_empty());
    let answer = answer.try_recv().expect("answered").expect("answered");
    assert!(matches!(
        answer.outcome,
        RequestPermissionOutcome::Cancelled
    ));
}

#[test]
fn dropping_the_session_cancels_pending_permissions() {
    let mut session = AgentSession::default();
    let (responder, mut answer) = Responder::channel();
    session.handle_event(AgentEvent::PermissionRequest {
        request: permission_request(),
        responder,
    });
    drop(session);
    let answer = answer.try_recv().expect("answered").expect("answered");
    assert!(matches!(
        answer.outcome,
        RequestPermissionOutcome::Cancelled
    ));
}

#[test]
fn ending_a_session_reports_its_running_turn_as_aborted() {
    let mut session = AgentSession::default();
    session.begin_turn("do the thing".into());
    let turns = session.into_reports().turns;
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].outcome, TurnOutcome::Aborted);
}

#[test]
fn permission_requests_the_agent_gave_up_on_are_dropped() {
    let mut session = AgentSession::default();
    let (responder, answer) = Responder::channel();
    session.handle_event(AgentEvent::PermissionRequest {
        request: permission_request(),
        responder,
    });
    assert_eq!(session.pending_permissions().len(), 1);
    drop(answer);
    session.poll_events();
    assert!(session.pending_permissions().is_empty());
}

#[test]
fn questions_are_cleared_when_the_turn_ends() {
    for end in ["finish", "disconnect"] {
        let mut session = AgentSession::default();
        session.push_elicitation(form_question(), None);
        match end {
            "finish" => session.handle_event(AgentEvent::TurnFinished(Ok(StopReason::EndTurn))),
            _ => session.handle_event(AgentEvent::Disconnected),
        }
        assert!(session.pending_elicitations().is_empty());
    }
}

#[test]
fn a_finished_turn_records_its_duration_on_its_prompt() {
    let mut session = AgentSession::default();
    session.begin_turn("first".into());
    let turn_id = session
        .transcript
        .turn_id(0)
        .expect("the prompt starts a turn");
    assert_eq!(session.transcript.turn_duration(turn_id), None);

    session.handle_event(AgentEvent::TurnFinished(Ok(StopReason::EndTurn)));
    assert!(session.transcript.turn_duration(turn_id).is_some());
}

#[test]
fn turn_report() {
    let mut session = AgentSession::default();
    session.agent.name = Some("Test Agent".to_owned());
    session.begin_turn("do the thing".into());
    if let Some(turn) = &mut session.turns.current {
        turn.permissions_requested = 2;
        turn.permissions_rejected = 1;
    }

    let text = |text: &str| ContentBlock::Text(TextContent::new(text.to_owned()));
    for update in [
        SessionUpdate::AgentMessageChunk(ContentChunk::new(text("Looking…"))),
        SessionUpdate::ToolCall(
            ToolCall::new("ok-1", "Read a file").status(ToolCallStatus::Completed),
        ),
        SessionUpdate::ToolCall(
            ToolCall::new("bad-1", "Run tests")
                .status(ToolCallStatus::Failed)
                .content(vec![ToolCallContent::from(text(
                    "assertion failed\nmore details",
                ))]),
        ),
        SessionUpdate::ToolCall(
            ToolCall::new("bad-2", "Fetch")
                .status(ToolCallStatus::Failed)
                .raw_output(serde_json::json!("timeout")),
        ),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(text("Done. Two tools failed."))),
    ] {
        session.handle_event(AgentEvent::Update(update));
    }
    session.handle_event(AgentEvent::Error("agent hiccup".to_owned()));
    assert!(session.take_reports().turns.is_empty());

    session.handle_event(AgentEvent::TurnFinished(Ok(StopReason::EndTurn)));
    assert!(!session.turn_in_progress());
    let reports = session.take_reports().turns;
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert_eq!(report.agent.as_deref(), Some("Test Agent"));
    assert_eq!(report.prompt, "do the thing");
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(report.response, "Done. Two tools failed.");
    assert_eq!(report.tool_calls, 3);
    assert_eq!(
        report.failed_tool_calls,
        vec!["Run tests: assertion failed", "Fetch: timeout"]
    );
    assert_eq!(report.error_msgs, vec!["agent hiccup"]);
    assert_eq!(report.permissions_requested, 2);
    assert_eq!(report.permissions_rejected, 1);
    assert!(session.take_reports().turns.is_empty());

    // A turn cut short by the agent going away is still reported.
    session.begin_turn("again".into());
    session.handle_event(AgentEvent::Disconnected);
    let reports = session.take_reports().turns;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].outcome, TurnOutcome::Aborted);
    assert_eq!(reports[0].response, "");
    assert_eq!(reports[0].tool_calls, 0);
}

#[test]
fn codex_mcp_startup_failures_keep_the_requested_definition_out_of_tool_reports() {
    let requested = McpStdioServer {
        name: "rerun".to_owned(),
        command: PathBuf::from("/Applications/Rerun.app/Contents/MacOS/rerun"),
        args: vec!["mcp".to_owned()],
    };
    let mut session = AgentSession::default();
    session.launch.mcp_servers = vec![requested.clone()];
    session.begin_turn("show the recording".into());

    let error = "[codex-acp forwarded startup error] MCP server rerun failed to start";
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("mcp_startup.rerun", "mcp__rerun__startup")
            .status(ToolCallStatus::Failed)
            .content(vec![ToolCallContent::from(ContentBlock::Text(
                TextContent::new(error),
            ))]),
    )));

    let TranscriptItem::McpStartupFailure(failure) = &session.transcript.items[1].item else {
        panic!("expected a dedicated MCP startup failure");
    };
    assert_eq!(failure.server_name, "rerun");
    assert_eq!(failure.requested_command.as_ref(), Some(&requested.command));
    assert_eq!(failure.requested_args, requested.args);
    assert_eq!(failure.error_msg, error);
    assert!(
        failure
            .hint
            .as_deref()
            .is_some_and(|hint| hint.contains("~/.codex/config.toml"))
    );
    let markdown = session.transcript.to_markdown();
    assert!(markdown.contains("MCP startup failure"));
    assert!(markdown.contains("rerun mcp"));
    assert!(markdown.contains("~/.codex/config.toml"));

    let failures = session.take_reports().mcp_startup_failures;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].failure.server_name, "rerun");
    assert!(session.take_reports().mcp_startup_failures.is_empty());

    session.handle_event(AgentEvent::TurnFinished(Ok(StopReason::EndTurn)));
    let report = session.take_reports().turns.pop().unwrap();
    assert_eq!(report.tool_calls, 0);
    assert!(report.failed_tool_calls.is_empty());
}

#[test]
fn codex_config_replacing_our_mcp_server_is_a_notice() {
    let mut session = AgentSession::default();
    let error = "[codex-acp] MCP server `rerun` was not started, because the Codex config \
                 already defines an MCP server with this name. Codex uses its own entry, \
                 or no server if that entry is disabled.";
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("mcp_startup.rerun.1", "mcp__rerun__startup")
            .status(ToolCallStatus::Failed)
            .content(vec![ToolCallContent::from(ContentBlock::Text(
                TextContent::new(error),
            ))]),
    )));

    let TranscriptItem::Note { text, is_error } = &session.transcript.items[0].item else {
        panic!(
            "expected a note, got {:?}",
            session.transcript.items[0].item
        );
    };
    assert!(!is_error);
    assert_eq!(
        text,
        "Codex uses the `rerun` MCP server from `[mcp_servers.rerun]` in your Codex config \
         instead of the one Rerun provides, so the agent may accidentally drive another viewer than this \
         one. Remove or rename that entry to fix this."
    );

    let failures = session.take_reports().mcp_startup_failures;
    assert_eq!(failures.len(), 1);
    assert!(
        failures[0]
            .failure
            .replaced_by_agent_config_note()
            .is_some()
    );
}

#[test]
fn ordinary_failed_tools_are_not_classified_as_mcp_startup_failures() {
    let mut session = AgentSession::default();
    session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
        ToolCall::new("call-1", "mcp__rerun__startup").status(ToolCallStatus::Failed),
    )));

    assert_matches!(
        session.transcript.items[0].item,
        TranscriptItem::ToolCall(_)
    );
}

/// What claude-agent-acp sends for a host-provided MCP server, verbatim.
fn claude_code_mcp_status(status: &str, text: &str) -> SessionUpdate {
    let meta = serde_json::json!({
        "claudeCode": { "kind": "mcpServerStatus", "server": "rerun", "status": status },
    });
    SessionUpdate::AgentMessageChunk(
        ContentChunk::new(ContentBlock::Text(TextContent::new(text)))
            .meta(meta.as_object().cloned()),
    )
}

#[test]
fn claude_code_mcp_startup_failures_are_reported() {
    let requested = McpStdioServer {
        name: "rerun".to_owned(),
        command: PathBuf::from("/Applications/Rerun.app/Contents/MacOS/rerun"),
        args: vec!["mcp".to_owned()],
    };
    let mut session = AgentSession::default();
    session.launch.mcp_servers = vec![requested.clone()];
    session.begin_turn("show the recording".into());
    session.handle_event(AgentEvent::Update(claude_code_mcp_status(
        "failed",
        "**MCP server \"rerun\" failed to start:** Its tools are unavailable in this \
         session. Run /mcp for the error.",
    )));

    let TranscriptItem::McpStartupFailure(failure) = &session.transcript.items[1].item else {
        panic!("expected a dedicated MCP startup failure");
    };
    assert_eq!(failure.requested_command.as_ref(), Some(&requested.command));
    assert_eq!(
        failure.error_msg,
        "Its tools are unavailable in this session. Run /mcp for the error."
    );

    let failures = session.take_reports().mcp_startup_failures;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].failure.server_name, "rerun");

    session.handle_event(AgentEvent::TurnFinished(Ok(StopReason::EndTurn)));
    let report = session.take_reports().turns.pop().unwrap();
    assert_eq!(report.response, "");
}

#[test]
fn claude_code_mcp_needs_auth_is_not_a_startup_failure() {
    let mut session = AgentSession::default();
    session.handle_event(AgentEvent::Update(claude_code_mcp_status(
        "needs-auth",
        "**MCP server \"rerun\" needs authentication:** Its tools are unavailable until \
         the server is authenticated.",
    )));

    assert!(session.take_reports().mcp_startup_failures.is_empty());
    assert!(!matches!(
        session.transcript.items[0].item,
        TranscriptItem::McpStartupFailure(_)
    ));
}

fn call(kind: ToolKind, locations: &[&str], raw_input: Option<serde_json::Value>) -> ToolCallState {
    ToolCallState {
        id: ToolCallId::new("call"),
        title: String::new(),
        kind,
        status: ToolCallStatus::Pending,
        content: Vec::new(),
        locations: locations
            .iter()
            .map(|path| ToolCallLocation::new(PathBuf::from(path)))
            .collect(),
        raw_input,
        raw_output: None,
    }
}

/// Approves only `get` without arguments, served by the `viewer` MCP server.
struct TestToolbox;

impl AgentToolbox for TestToolbox {
    fn definitions(&self) -> Vec<re_agent_tools::ToolDefinition> {
        Vec::new()
    }

    fn requires_approval(
        &self,
        name: &str,
        arguments: &serde_json::Map<String, serde_json::Value>,
    ) -> bool {
        name != "get" || !arguments.is_empty()
    }

    fn mcp_server_name(&self) -> Option<&str> {
        Some("viewer")
    }

    fn call(
        &self,
        _name: &str,
        _arguments: serde_json::Map<String, serde_json::Value>,
    ) -> futures::future::BoxFuture<
        'static,
        Result<Vec<re_agent_tools::ToolOutput>, Box<dyn std::error::Error + Send + Sync>>,
    > {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
}

#[test]
fn toolbox_calls_over_mcp_follow_the_toolbox() {
    let servers = |names: &[&str]| {
        names
            .iter()
            .map(|name| McpStdioServer {
                name: (*name).to_owned(),
                command: PathBuf::from("rerun"),
                args: Vec::new(),
            })
            .collect::<Vec<_>>()
    };
    let allowed = |title: &str, raw_input, servers: &[McpStdioServer]| {
        let call = ToolCallState {
            title: title.to_owned(),
            ..call(ToolKind::Other, &[], raw_input)
        };
        is_toolbox_call_without_approval(&call, &TestToolbox, servers)
    };
    let viewer = servers(&["viewer"]);

    assert!(allowed("mcp__viewer__get", None, &viewer));
    assert!(allowed(
        "mcp__viewer__get",
        Some(serde_json::json!({})),
        &viewer
    ));
    assert!(!allowed(
        "mcp__viewer__get",
        Some(serde_json::json!({ "x": 1 })),
        &viewer
    ));
    assert!(!allowed("mcp__viewer__set", None, &viewer));
    assert!(!allowed("mcp__other__get", None, &viewer));
    assert!(!allowed("mcp__viewerx__get", None, &viewer));
    assert!(!allowed("get", None, &viewer));
    assert!(
        !allowed("mcp__viewer__get", None, &servers(&["other"])),
        "the host did not supply the server, so the user configured it"
    );
}

#[test]
fn read_within_directories() {
    // Only absolute paths are checked, and a Windows path needs a drive letter to be absolute.
    let root = if cfg!(windows) {
        "C:/cache/agent"
    } else {
        "/cache/agent"
    };
    let elsewhere = if cfg!(windows) {
        "C:/etc/passwd"
    } else {
        "/etc/passwd"
    };
    let skill = format!("{root}/skills/SKILL.md");
    let file = format!("{root}/x.md");
    let sibling = format!("{root}-other/x.md");
    let escaping = format!("{root}/../secrets");

    let dirs = vec![PathBuf::from(root)];
    let within = |kind, locations: &[&str], raw_input| {
        is_read_within(&call(kind, locations, raw_input), &dirs)
    };

    assert!(within(ToolKind::Read, &[&skill], None));
    assert!(within(ToolKind::Search, &[root], None));
    assert!(within(
        ToolKind::Read,
        &[],
        Some(serde_json::json!({ "filepath": file, "limit": 10 })),
    ));

    // A pattern is not a path, so it neither contains nor disqualifies the call:
    assert!(within(
        ToolKind::Search,
        &[root],
        Some(serde_json::json!({ "pattern": "fn .*width" })),
    ));

    assert!(!within(ToolKind::Read, &[], None));
    assert!(!within(ToolKind::Read, &[&sibling], None));
    assert!(!within(ToolKind::Read, &[&escaping], None));
    assert!(!within(ToolKind::Edit, &[&skill], None));
    assert!(!within(
        ToolKind::Read,
        &[&file],
        Some(serde_json::json!({ "other": elsewhere })),
    ));

    // A relative path resolves against the agent's working directory, not ours,
    // even when the reported location looks contained:
    assert!(!within(
        ToolKind::Read,
        &[&file],
        Some(serde_json::json!({ "filepath": "../../.ssh/id_rsa" })),
    ));
    assert!(!within(
        ToolKind::Read,
        &[&file],
        Some(serde_json::json!({ "filepath": "src/secrets.rs" })),
    ));
    assert!(!within(
        ToolKind::Read,
        &[],
        Some(serde_json::json!({ "filepath": "." }))
    ));
}

#[test]
fn off_limits_paths_are_reported() {
    let root = if cfg!(windows) { "C:/rerun" } else { "/rerun" };
    let source = format!("{root}/crates/viewer/re_viewer/src/app/mod.rs");
    let sibling = format!("{root}-scratch/notes.md");
    let dirs = vec![PathBuf::from(root)];
    let scratch = Path::new(if cfg!(windows) {
        "C:/scratch"
    } else {
        "/scratch"
    });

    // Any kind of tool counts, not just reads: the point is that the directory was touched.
    assert_eq!(
        paths_within(&call(ToolKind::Execute, &[&source], None), scratch, &dirs),
        vec![PathBuf::from(&source)]
    );
    // Both sources of paths are searched, and a path seen twice is reported once.
    assert_eq!(
        paths_within(
            &call(
                ToolKind::Read,
                &[&source],
                Some(serde_json::json!({ "filepath": source })),
            ),
            scratch,
            &dirs,
        ),
        vec![PathBuf::from(&source)]
    );

    // A shell command names its paths inside one string, which is how an agent that was told
    // to keep out reaches the tree without ever filling in a path field.
    assert_eq!(
        paths_within(
            &call(
                ToolKind::Execute,
                &[],
                Some(serde_json::json!({ "command": format!("grep -rn width '{source}'") })),
            ),
            scratch,
            &dirs,
        ),
        vec![PathBuf::from(&source)]
    );

    // Arguments nest, and a path one level down counts the same.
    assert_eq!(
        paths_within(
            &call(
                ToolKind::Edit,
                &[],
                Some(serde_json::json!({ "edits": [{ "file_path": source }] })),
            ),
            scratch,
            &dirs,
        ),
        vec![PathBuf::from(&source)]
    );

    assert!(paths_within(&call(ToolKind::Read, &[&sibling], None), scratch, &dirs).is_empty());
    // Nothing is off-limits unless the host said so:
    assert!(paths_within(&call(ToolKind::Read, &[&source], None), scratch, &[]).is_empty());
}

/// A report that only understood absolute paths said "untouched" for a session whose working
/// directory was the checkout itself, which is the one case worth catching.
#[test]
fn a_relative_path_is_resolved_before_it_is_judged() {
    let root = if cfg!(windows) { "C:/rerun" } else { "/rerun" };
    let dirs = vec![PathBuf::from(root)];
    let inside = Path::new(root).join("crates");

    // Relative to a working directory inside the off-limits tree.
    assert_eq!(
        paths_within(
            &call(
                ToolKind::Read,
                &[],
                Some(serde_json::json!({ "filepath": "top/re_viewer/src/app.rs" })),
            ),
            &inside,
            &dirs,
        ),
        vec![Path::new(root).join("crates/top/re_viewer/src/app.rs")]
    );

    // `..` that climbs back into the tree counts too, rather than being waved through.
    let scratch = Path::new(if cfg!(windows) {
        "C:/rerun-scratch"
    } else {
        "/rerun-scratch"
    });
    assert_eq!(
        paths_within(
            &call(
                ToolKind::Read,
                &[],
                Some(serde_json::json!({ "filepath": "../rerun/Cargo.toml" })),
            ),
            scratch,
            &dirs,
        ),
        vec![Path::new(root).join("Cargo.toml")]
    );

    // A relative path that stays outside is still not reported.
    assert!(
        paths_within(
            &call(
                ToolKind::Read,
                &[],
                Some(serde_json::json!({ "filepath": "notes.md" })),
            ),
            scratch,
            &dirs,
        )
        .is_empty()
    );
}

#[test]
fn unfinished_tool_calls_fail_when_the_turn_ends() {
    let mut session = AgentSession::default();
    session.turns.current = Some(TurnStart::testing(0));
    for (id, status) in [
        ("done", ToolCallStatus::Completed),
        ("running", ToolCallStatus::InProgress),
        ("queued", ToolCallStatus::Pending),
    ] {
        session.handle_event(AgentEvent::Update(SessionUpdate::ToolCall(
            ToolCall::new(id, id).status(status),
        )));
    }

    session.handle_event(AgentEvent::TurnFinished(Ok(StopReason::Cancelled)));

    let status = |id: &str| {
        session
            .transcript()
            .tool_call(&ToolCallId::new(id))
            .map(|call| call.status)
    };
    assert_eq!(status("done"), Some(ToolCallStatus::Completed));
    assert_eq!(status("running"), Some(ToolCallStatus::Failed));
    assert_eq!(status("queued"), Some(ToolCallStatus::Failed));
    assert!(!session.turn_in_progress());
}

fn connected_session(preamble: Option<&str>) -> (AgentSession, UnboundedReceiver<AgentCommand>) {
    let (connection, command_rx, _events) = AgentConnection::new(UiWaker::noop());
    let mut session = AgentSession::default();
    session.connection = Some(connection);
    session.launch.preamble = preamble.map(str::to_owned);
    (session, command_rx)
}

fn initialized_event(
    system_prompt_cap: Option<agent_client_protocol_schema::v1::SessionSystemPromptCapabilities>,
) -> AgentEvent {
    use agent_client_protocol_schema::v1::{AgentCapabilities, SessionCapabilities};

    let mut session_caps = SessionCapabilities::new();
    if let Some(cap) = system_prompt_cap {
        session_caps = session_caps.system_prompt(cap);
    }
    AgentEvent::Initialized {
        agent_info: None,
        capabilities: Box::new(AgentCapabilities::new().session_capabilities(session_caps)),
        auth_methods: Vec::new(),
    }
}

fn next_prompt_texts(command_rx: &mut UnboundedReceiver<AgentCommand>) -> Vec<String> {
    let AgentCommand::Prompt(blocks) = command_rx.try_recv().expect("prompt command sent") else {
        panic!("expected AgentCommand::Prompt");
    };
    blocks
        .into_iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text),
            _ => None,
        })
        .collect()
}

#[test]
fn send_prompt_skips_preamble_when_system_prompt_is_supported() {
    use agent_client_protocol_schema::v1::SessionSystemPromptCapabilities;

    let (mut session, mut command_rx) = connected_session(Some("Host preamble"));
    session.handle_event(initialized_event(Some(
        SessionSystemPromptCapabilities::new(),
    )));
    session.handle_event(session_started(SessionOrigin::New));

    assert!(session.send_prompt("Hello".into()));
    assert_eq!(next_prompt_texts(&mut command_rx), vec!["Hello"]);
}

#[test]
fn send_prompt_prepends_preamble_once_without_system_prompt_capability() {
    let (mut session, mut command_rx) = connected_session(Some("Host preamble"));
    session.handle_event(initialized_event(None));
    session.handle_event(session_started(SessionOrigin::New));

    assert!(session.send_prompt("First".into()));
    assert_eq!(
        next_prompt_texts(&mut command_rx),
        vec!["Host preamble", "First"]
    );

    session.handle_event(AgentEvent::TurnFinished(Ok(StopReason::EndTurn)));
    assert!(session.send_prompt("Second".into()));
    assert_eq!(next_prompt_texts(&mut command_rx), vec!["Second"]);
}

#[test]
fn send_prompt_skips_preamble_on_non_empty_loaded_session() {
    let (mut session, mut command_rx) = connected_session(Some("Host preamble"));
    session.handle_event(initialized_event(None));
    session.handle_event(AgentEvent::LoadingSession);
    session.handle_event(user_chunk("Earlier turn"));
    session.handle_event(session_started(SessionOrigin::Loaded));

    assert!(session.send_prompt("Follow-up".into()));
    assert_eq!(next_prompt_texts(&mut command_rx), vec!["Follow-up"]);
}
