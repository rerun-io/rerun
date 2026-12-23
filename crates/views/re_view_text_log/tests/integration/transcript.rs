//! A transcript is a text log in the messages layout.

use std::sync::Arc;

use re_chunk::external::arrow::array::{ArrayRef, Float64Array};
use re_chunk::{Chunk, RowId};
use re_log_types::Timeline;
use re_sdk_types::archetypes::TextLog;
use re_sdk_types::blueprint::archetypes::{TextLogFormat, TextLogRows};
use re_sdk_types::blueprint::components::TextLogLayout;
use re_sdk_types::{Archetype as _, AsComponents as _, ComponentDescriptor};
use re_test_context::TestContext;
use re_test_context::external::egui_kittest::kittest::Queryable as _;
use re_test_context::external::egui_kittest::{Harness, SnapshotResults};
use re_test_viewport::TestContextExt as _;
use re_view_text_log::TextView;
use re_viewer_context::{BlueprintContext as _, TimeControlCommand, ViewClass as _, ViewId};
use re_viewport_blueprint::ViewBlueprint;

const SIZE: egui::Vec2 = egui::vec2(620.0, 480.0);

fn context(layout: Option<TextLogLayout>, filter: Option<&str>) -> (TestContext, ViewId) {
    let timeline = Timeline::new_sequence("step");
    // Alphabetical order differs from the order in which these are logged.
    let mut observation = Chunk::builder("log/observation");
    let mut note = Chunk::builder("log/note");
    let mut call = Chunk::builder("log/call");
    let mut guard = Chunk::builder("log/guard");
    for turn in 0..30_i64 {
        let at = [(timeline, turn * 10)];
        observation = observation.with_archetype_auto_row(
            at,
            &TextLog::new(format!("Observation {turn}\nleft 0.04 m\nright 0.08 m"))
                .with_level("DEBUG"),
        );
        // Turns of very different heights.
        let reasoning = "The pen is slightly left of the cap, so I will move the right arm down. ";
        note = note.with_archetype_auto_row(
            at,
            &TextLog::new(reasoning.repeat(1 + turn as usize % 4))
                .with_level("INFO")
                .with_color(0xFFB224FF),
        );
        let value = |name: &'static str, value: f64| {
            (
                ComponentDescriptor::partial(name),
                Arc::new(Float64Array::from(vec![value])) as ArrayRef,
            )
        };
        let text = TextLog::new("move_to").with_level("INFO");
        call = call.with_row(
            RowId::new(),
            at,
            std::iter::chain(
                text.as_serialized_batches()
                    .into_iter()
                    .map(|batch| (batch.descriptor, batch.array)),
                [value("left_gripper", turn as f64), value("left_x", 0.25)],
            ),
        );
        if turn == 5 {
            guard = guard.with_archetype_auto_row(
                at,
                &TextLog::new("Rejected: target is below the table").with_level("WARN"),
            );
        }
    }
    let mut context = TestContext::new_with_view_class::<TextView>();
    context.add_chunks(
        [observation, note, call, guard]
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
        if let Some(layout) = layout {
            ctx.save_blueprint_archetype(format_path, &TextLogFormat::new().with_layout(layout));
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

fn harness(context: &TestContext, view: ViewId) -> Harness<'_> {
    let mut harness = context
        .setup_kittest_for_rendering_ui(SIZE)
        .build_ui(move |ui| {
            context.run_with_single_view(ui, view);
            context.handle_system_commands(ui.ctx());
        });
    harness.run_steps(10);
    harness
}

/// Top of the turn at the given step, if it is drawn.
fn top_of(harness: &Harness<'_>, step: i64) -> Option<f32> {
    harness
        .query_by_label(&format!("step #{step}"))
        .map(|node| node.rect().top())
}

#[test]
fn turns_group_messages_and_their_values() {
    let mut results = SnapshotResults::new();
    let (context, view) = context(Some(TextLogLayout::Messages), None);
    let mut harness = harness(&context, view);
    results.add(harness.try_snapshot("text_log_messages"));
    assert!(top_of(&harness, 50).is_some_and(|top| (0.0..200.0).contains(&top)));
}

/// While playing, the view only moves for turns that are out of view, and then without jumps.
#[test]
fn playback_scrolls_calmly() {
    let (context, view) = context(Some(TextLogLayout::Messages), None);
    let mut harness = harness(&context, view);
    let mut moves = 0;
    let mut was_moving = false;
    for time in 53..250 {
        context.set_time(time);
        let steps = (0..30).map(|turn| turn * 10);
        let before: Vec<_> = steps.clone().map(|step| top_of(&harness, step)).collect();
        harness.step();
        let after = steps.map(|step| top_of(&harness, step));
        let shift = std::iter::zip(before, after)
            .find_map(|(before, after)| Some(before? - after?))
            .expect("a turn stays in view");
        assert!((-0.5..=SIZE.y).contains(&shift), "moved {shift} at {time}");
        let is_moving = shift.abs() > 0.5;
        moves += usize::from(is_moving && !was_moving);
        was_moving = is_moving;
        let active = top_of(&harness, time / 10 * 10);
        assert!(active.is_some(), "the active turn is not drawn at {time}");
    }
    assert!((2..12).contains(&moves), "20 turns took {moves} moves");
}

/// Scrolling away stops following, until the user asks for it.
#[test]
fn scrolling_detaches_from_playback() {
    let (context, view) = context(Some(TextLogLayout::Messages), None);
    let mut harness = harness(&context, view);
    context.send_time_commands(
        context.active_store_id(),
        [TimeControlCommand::SetPlayState(
            re_sdk_types::blueprint::components::PlayState::Playing,
        )],
    );
    harness.step();
    harness.hover_at(egui::pos2(300.0, 240.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 400.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(30);
    let top = top_of(&harness, 20);
    assert!(top.is_some(), "scrolled up to an earlier turn");
    context.set_time(200);
    harness.run_steps(30);
    assert_eq!(top_of(&harness, 20), top, "the view must not move");

    harness.get_by_label("Follow playback").click();
    harness.run_steps(90);
    assert!(harness.query_by_label("Follow playback").is_none());
    assert_eq!(top_of(&harness, 20), None);
}

#[test]
fn text_filter_only_shows_matches() {
    let mut results = SnapshotResults::new();
    let (context, view) = context(Some(TextLogLayout::Messages), Some("REJECTED"));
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
    let (context, view) = context(None, None);
    let mut results = SnapshotResults::new();
    results.add(context.run_view_ui_and_save_snapshot(view, "text_log_table", SIZE, None));
}
