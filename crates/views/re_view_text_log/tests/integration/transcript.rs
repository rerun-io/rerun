//! Follows, searches and seeks in the transcript through the real UI.

use re_chunk::Chunk;
use re_log_types::Timeline;
use re_sdk_types::archetypes::TextLog;
use re_test_context::TestContext;
use re_test_context::external::egui_kittest::SnapshotResults;
use re_test_context::external::egui_kittest::kittest::Queryable as _;
use re_test_viewport::TestContextExt as _;
use re_view_text_log::TextView;
use re_viewer_context::ViewClass as _;
use re_viewport_blueprint::ViewBlueprint;

const TURNS: i64 = 12;

fn conversation(timeline: Timeline) -> Vec<Chunk> {
    let mut user = Chunk::builder("agent/log/user");
    let mut assistant = Chunk::builder("agent/log/assistant");
    let mut tool = Chunk::builder("agent/log/tool");
    for turn in 0..TURNS {
        let at = [(timeline, turn * 10)];
        user = user.with_archetype_auto_row(
            at,
            &TextLog::new(format!(
                "Observation {turn}: three camera images attached.\nleft gripper 0.04 m, right gripper 0.08 m"
            )),
        );
        assistant = assistant.with_archetype_auto_row(
            at,
            &TextLog::new(format!(
                "Turn {turn}: the pen is slightly left of the cap, so I will move the right arm \
                 down by two centimeters, check the wrist camera again, and only then close the \
                 gripper around the barrel."
            )),
        );
        tool = tool.with_archetype_auto_row(
            at,
            &TextLog::new(if turn == 7 {
                "Rejected: target is below the table".to_owned()
            } else {
                "move_arm: reached target".to_owned()
            }),
        );
    }
    [user, assistant, tool]
        .into_iter()
        .map(|builder| builder.build().expect("valid chunk"))
        .collect()
}

#[test]
fn transcript_follows_searches_and_seeks() {
    let mut results = SnapshotResults::new();
    let timeline = Timeline::new_sequence("step");
    let mut context = TestContext::new_with_view_class::<TextView>();
    context.add_chunks(conversation(timeline).into_iter());
    context.set_active_timeline(*timeline.name());
    context.set_time(52); // between turn 5 (step 50) and turn 6
    let view = context.setup_viewport_blueprint(|_, blueprint| {
        blueprint.add_view_at_root(ViewBlueprint::new_with_root_wildcard(TextView::identifier()))
    });

    let mut harness = context
        .setup_kittest_for_rendering_ui([560.0, 520.0])
        .build_ui(|ui| {
            context.run_with_single_view(ui, view);
            context.handle_system_commands(ui.ctx());
        });
    harness.run_steps(10);
    results.add(harness.try_snapshot("transcript_off"));

    harness.get_by_label("Transcript").click();
    harness.run_steps(10);
    results.add(harness.try_snapshot("transcript_follow"));

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run_steps(2);
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("rejected");
    harness.run_steps(10);
    results.add(harness.try_snapshot("transcript_search"));

    // Clicking the body of the only match moves the time cursor to its turn.
    let hit = harness
        .get_by_role_and_label(
            egui::accesskit::Role::Button,
            "Rejected: target is below the table",
        )
        .rect();
    harness.hover_at(hit.center());
    harness.run_steps(2);
    harness.drag_at(hit.center());
    harness.drop_at(hit.center());
    harness.run_steps(10);
    drop(harness);
    assert_eq!(
        context.time_ctrl.read().time_int(),
        Some(re_log_types::TimeInt::new_temporal(70))
    );
}
