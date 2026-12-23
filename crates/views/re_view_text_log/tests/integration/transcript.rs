//! A transcript is a text log with wrapped bodies and a search.

use re_chunk::Chunk;
use re_log_types::Timeline;
use re_sdk_types::Archetype as _;
use re_sdk_types::archetypes::TextLog;
use re_sdk_types::blueprint::archetypes::{TextLogFormat, TextLogRows};
use re_test_context::TestContext;
use re_test_context::external::egui_kittest::SnapshotResults;
use re_test_context::external::egui_kittest::kittest::Queryable as _;
use re_test_viewport::TestContextExt as _;
use re_view_text_log::TextView;
use re_viewer_context::{BlueprintContext as _, ViewClass as _, ViewId};
use re_viewport_blueprint::ViewBlueprint;

fn context(wrap: bool, filter: Option<&str>) -> (TestContext, ViewId) {
    let timeline = Timeline::new_sequence("step");
    let mut user = Chunk::builder("log/user");
    let mut assistant = Chunk::builder("log/assistant");
    let mut tool = Chunk::builder("log/tool");
    for turn in 0..12 {
        let at = [(timeline, turn * 10)];
        user = user.with_archetype_auto_row(
            at,
            &TextLog::new(format!(
                "Observation {turn}\nleft gripper 0.04 m\nright 0.08 m"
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
                "Rejected: target is below the table"
            } else {
                "move_arm: reached target"
            }),
        );
    }
    let mut context = TestContext::new_with_view_class::<TextView>();
    context.add_chunks(
        [user, assistant, tool]
            .into_iter()
            .map(|builder| builder.build().expect("valid chunk")),
    );
    context.set_active_timeline(*timeline.name());
    context.set_time(52); // between turn 5 (step 50) and turn 6
    let view = context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = blueprint
            .add_view_at_root(ViewBlueprint::new_with_root_wildcard(TextView::identifier()));
        let path = |archetype| {
            re_viewport_blueprint::entity_path_for_view_property(
                view,
                ctx.store_context
                    .blueprint
                    .storage_engine()
                    .store()
                    .entity_tree(),
                archetype,
            )
        };
        let format_path = path(TextLogFormat::name());
        let rows_path = path(TextLogRows::name());
        if wrap {
            ctx.save_blueprint_archetype(format_path, &TextLogFormat::new().with_wrap_body(true));
        }
        if let Some(filter) = filter {
            ctx.save_blueprint_archetype(
                rows_path,
                &TextLogRows::new().with_filter_by_text(filter),
            );
        }
        view
    });
    (context, view)
}

#[test]
fn wrapped_rows_keep_the_cursor_in_view() {
    let mut results = SnapshotResults::new();
    let (context, view) = context(true, None);
    let mut harness = context
        .setup_kittest_for_rendering_ui([620.0, 480.0])
        .build_ui(|ui| {
            context.run_with_single_view(ui, view);
            context.handle_system_commands(ui.ctx());
        });
    harness.run_steps(10);
    results.add(harness.try_snapshot("text_log_wrapped"));
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(620.0, 480.0));
    assert!(
        harness
            .query_all_by_label("#50")
            .any(|node| screen.contains_rect(node.rect()))
    );
}

#[test]
fn text_filter_only_shows_matches() {
    let mut results = SnapshotResults::new();
    let (context, view) = context(true, Some("REJECTED"));
    results.add(context.run_view_ui_and_save_snapshot(
        view,
        "text_log_filtered",
        egui::vec2(620.0, 120.0),
        None,
    ));
}

/// Without the new properties, the view keeps showing one line per message.
#[test]
fn defaults_are_unchanged() {
    let (context, view) = context(false, None);
    let mut results = SnapshotResults::new();
    results.add(context.run_view_ui_and_save_snapshot(
        view,
        "text_log_not_wrapped",
        egui::vec2(620.0, 480.0),
        None,
    ));
}
