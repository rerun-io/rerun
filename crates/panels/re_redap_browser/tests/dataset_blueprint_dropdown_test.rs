use std::sync::Arc;

use egui_kittest::kittest::{NodeT as _, Queryable as _};
use re_catalog_client::{BlueprintKind, BlueprintName, RegisteredBlueprint};
use re_chunk::{Chunk, RowId};
use re_entity_db::{EntityDb, LogSource, StoreBundle};
use re_log_types::external::re_types_core::SegmentId;
use re_log_types::external::re_types_core::archetypes::Clear;
use re_log_types::{EntryId, StoreId, StoreKind, TimePoint};
use re_redap_browser::{DatasetBlueprints, dataset_blueprint_dropdown_ui};
use re_test_context::TestContext;
use re_ui::testing::step_until;
use re_ui::{ServerValue, UiExt as _};

const DEFAULT_SEGMENT: &str = "overview_segment";
const DEFAULT_NAME: &str = "Overview of every camera and every sensor";
const OTHER_SEGMENT: &str = "detail_segment";
const OTHER_NAME: &str = "Detail";
const UNNAMED_SEGMENT: &str = "unnamed_segment";
const UNLISTED_SEGMENT: &str = "unlisted_segment";

/// The dataset has a blueprint the user picked, and a different default blueprint.
/// The dropdown shows the name of the picked blueprint, and its list marks the default one.
#[test]
fn dataset_blueprint_dropdown_shows_default_marker() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    assert_dropdown_label(&harness, OTHER_NAME);

    harness.get_by_label(OTHER_NAME).click();
    harness.run();
    harness.snapshot("dataset_blueprint_dropdown_open");
}

/// The user edited the copies of two dataset blueprints and the heuristic blueprint, and one of
/// the edited copies is active. The button and the rows of the edited blueprints show the
/// blueprint icon with an asterisk, while the row of the untouched blueprint shows the plain icon.
#[test]
fn dataset_blueprint_dropdown_shows_changed_blueprints() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();

    let heuristic_id = StoreId::heuristic_blueprint(test_context.application_id.clone());
    test_context
        .store_hub
        .lock()
        .insert_entity_db(EntityDb::new(heuristic_id.clone()));
    test_context
        .store_hub
        .lock()
        .add_chunk_for_tests(&heuristic_id, &blueprint_chunk())
        .expect("the heuristic blueprint is in the hub");

    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );
    edit_active_blueprint(&test_context);
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, DEFAULT_SEGMENT),
    );
    edit_active_blueprint(&test_context);

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    harness.get_by_label(DEFAULT_NAME).click();
    harness.run();
    harness.snapshot("dataset_blueprint_dropdown_changed");
}

/// The active blueprint has a menu with the actions for it, which opens on top of the dropdown in
/// the dark and the light theme. Picking an action closes the menu and the dropdown.
#[test]
fn dataset_blueprint_dropdown_actions_menu() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    open_actions_menu(&mut harness, OTHER_NAME);

    harness.get_by_label("Revert changes");
    harness.get_by_label("Export .rbl…");
    harness.snapshot("dataset_blueprint_dropdown_actions");
    harness.ctx.set_theme(egui::Theme::Light);
    harness.run();
    harness.snapshot("dataset_blueprint_dropdown_actions_light");

    harness.get_by_label("Export .rbl…").click();
    harness.run();
    assert!(
        harness.query_by_label("Export .rbl…").is_none(),
        "picking an action should close the actions menu"
    );
    assert!(
        harness.query_by_label("Heuristic").is_none(),
        "picking an action should close the dropdown"
    );
}

/// The active blueprint is a copy of a dataset blueprint without local changes.
/// "Revert changes" is disabled in its actions menu.
#[test]
fn dataset_blueprint_dropdown_revert_disabled_without_changes() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    open_actions_menu(&mut harness, OTHER_NAME);

    assert!(
        harness
            .get_by_label("Revert changes")
            .accesskit_node()
            .is_disabled(),
        "an unedited blueprint should have nothing to revert"
    );
}

/// The active blueprint is a copy of a dataset blueprint that the user edited.
/// "Revert changes" is enabled in its actions menu.
#[test]
fn dataset_blueprint_dropdown_revert_enabled_with_changes() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );
    edit_active_blueprint(&test_context);

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    open_actions_menu(&mut harness, OTHER_NAME);

    assert!(
        !harness
            .get_by_label("Revert changes")
            .accesskit_node()
            .is_disabled(),
        "an edited blueprint should have changes to revert"
    );
}

/// The active blueprint is the heuristic blueprint without local changes.
/// "Revert changes" is enabled in its actions menu, since it reruns the heuristics.
#[test]
fn dataset_blueprint_dropdown_revert_enabled_for_heuristic() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_without_source(
        &test_context,
        StoreId::heuristic_blueprint(test_context.application_id.clone()),
    );

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    open_actions_menu(&mut harness, "Heuristic");

    assert!(
        !harness
            .get_by_label("Revert changes")
            .accesskit_node()
            .is_disabled(),
        "the heuristic blueprint should always be revertable"
    );
}

/// The actions menu is open on top of the dropdown, and the user clicks outside both.
/// One click closes both.
#[test]
fn dataset_blueprint_dropdown_click_outside_closes_both() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    open_actions_menu(&mut harness, OTHER_NAME);

    let outside = egui::pos2(10.0, 280.0);
    harness.hover_at(outside);
    harness.run();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: outside,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
    }

    assert!(
        harness.query_by_label("Export .rbl…").is_none(),
        "the click should close the actions menu"
    );
    assert!(
        harness.query_by_label("Heuristic").is_none(),
        "the click should close the dropdown"
    );
}

/// The active blueprint has no known source and isn't generated by the heuristics, like a
/// blueprint loaded from a file. The dropdown shows a fixed label.
#[test]
fn dataset_blueprint_dropdown_unknown_source() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_without_source(
        &test_context,
        StoreId::random(StoreKind::Blueprint, test_context.application_id.clone()),
    );

    let harness = dropdown_harness(&test_context, &dataset_blueprints);
    assert_dropdown_label(&harness, "Custom");
}

/// The active blueprint is a copy of a dataset blueprint that isn't in the dataset's list of
/// blueprints. The dropdown shows a fixed label.
#[test]
fn dataset_blueprint_dropdown_source_not_in_dataset() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, UNLISTED_SEGMENT),
    );
    {
        let store_hub = test_context.store_hub.lock();
        let active_id = store_hub
            .active_blueprint_id_for_app(&test_context.application_id)
            .expect("a blueprint is active");
        assert_eq!(
            store_hub.copied_dataset_blueprint(active_id),
            Some(SegmentId::from(UNLISTED_SEGMENT)),
            "the active blueprint should be a copy of the unlisted dataset blueprint"
        );
    }

    let harness = dropdown_harness(&test_context, &dataset_blueprints);
    assert_dropdown_label(&harness, "Custom");
}

/// The active blueprint is a copy of a dataset blueprint, and the server is still listing the
/// dataset's blueprints. The button shows the blueprint as unnamed.
#[test]
fn dataset_blueprint_dropdown_unnamed_while_listing() {
    let test_context = TestContext::new();
    let dataset_blueprints = DatasetBlueprints {
        blueprints: ServerValue::Pending { previous: None },
        ..test_dataset_blueprints()
    };
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );

    let harness = dropdown_harness(&test_context, &dataset_blueprints);
    assert_dropdown_label(&harness, "<unnamed>");
}

/// The user picked a dataset blueprint that the viewer is still streaming. The button and the
/// open dropdown show the picked blueprint with a loading indicator, and the picked blueprint has
/// no actions menu yet.
#[test]
fn dataset_blueprint_dropdown_shows_loading_pick() {
    let test_context = TestContext::new();
    let dataset_blueprints = test_dataset_blueprints();
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, DEFAULT_SEGMENT),
    );
    let loading_id = blueprint_store_id(&test_context, OTHER_SEGMENT);

    let mut harness = build_dropdown_harness(&test_context, &dataset_blueprints, Some(&loading_id));
    step_until(
        "the button shows the picked blueprint",
        &mut harness,
        |harness| harness.query_by_label(OTHER_NAME).is_some(),
    );
    harness.get_by_label("Loading the picked blueprint");

    harness.get_by_label(OTHER_NAME).click();
    step_until("the dropdown is open", &mut harness, |harness| {
        harness.query_by_label("Heuristic").is_some()
    });
    assert_eq!(
        harness
            .query_all_by_label("Loading the picked blueprint")
            .count(),
        2,
        "the button and the row of the picked blueprint should show a loading indicator"
    );
    assert!(
        harness.query_by_label("Actions").is_none(),
        "a blueprint that is still loading should have no actions menu"
    );
    harness.snapshot("dataset_blueprint_dropdown_loading");
}

/// The server is listing the blueprints of the dataset again. The open dropdown shows the
/// blueprints it listed before, and a loading indicator next to its heading.
#[test]
fn dataset_blueprint_dropdown_listing_again() {
    let test_context = TestContext::new();
    let listed = test_dataset_blueprints();
    let dataset_blueprints = DatasetBlueprints {
        blueprints: ServerValue::Pending {
            previous: listed.blueprints.get().cloned(),
        },
        ..listed
    };
    activate_clone_of(
        &test_context,
        &blueprint_store_id(&test_context, OTHER_SEGMENT),
    );

    let mut harness = build_dropdown_harness(&test_context, &dataset_blueprints, None);
    step_until("the button is shown", &mut harness, |harness| {
        harness.query_by_label(OTHER_NAME).is_some()
    });
    harness.get_by_label(OTHER_NAME).click();
    step_until("the dropdown is open", &mut harness, |harness| {
        harness.query_by_label("Heuristic").is_some()
    });
    harness.get_by_label("Loading the blueprints registered for this dataset");
    harness.snapshot("dataset_blueprint_dropdown_listing_again");
}

/// The server could not list the blueprints of the dataset.
/// The open dropdown shows the error.
#[test]
fn dataset_blueprint_dropdown_listing_failed() {
    let test_context = TestContext::new();
    let origin = re_uri::Origin::test();
    let dataset_blueprints = DatasetBlueprints {
        blueprints: ServerValue::Unavailable {
            previous: None,
            err: re_redap_client::ApiError::connection(&origin, "Failed to list the blueprints"),
        },
        ..test_dataset_blueprints()
    };

    let mut harness = dropdown_harness(&test_context, &dataset_blueprints);
    harness.get_by_label("Custom").click();
    harness.run();

    assert!(
        harness
            .query_by_label("Loading the blueprints registered for this dataset")
            .is_none(),
        "the dropdown should not show the loading indicator"
    );
    harness.get_by_label_contains("Failed to list the blueprints");
    harness.snapshot("dataset_blueprint_dropdown_listing_failed");
}

// ---

fn test_dataset_blueprints() -> DatasetBlueprints {
    DatasetBlueprints {
        origin: re_uri::Origin::test(),
        blueprint_dataset: EntryId::new(),
        blueprints: ServerValue::Completed(Arc::new(vec![
            recording_blueprint(DEFAULT_SEGMENT, Some(DEFAULT_NAME)),
            recording_blueprint(OTHER_SEGMENT, Some(OTHER_NAME)),
            recording_blueprint(UNNAMED_SEGMENT, None),
        ])),
        default_segment: Some(SegmentId::from(DEFAULT_SEGMENT)),
    }
}

fn recording_blueprint(segment: &str, name: Option<&str>) -> RegisteredBlueprint {
    RegisteredBlueprint {
        segment_id: SegmentId::from(segment),
        name: name.map(|name| BlueprintName::try_new(name).expect("non-empty name")),
        kind: Some(BlueprintKind::Recording),
        registration_time: None,
    }
}

/// The store id of the dataset blueprint in `segment` once it is streamed for the test application.
fn blueprint_store_id(test_context: &TestContext, segment: &str) -> StoreId {
    re_redap_client::blueprint_store_id_for_segment(
        test_context.application_id.clone(),
        &SegmentId::from(segment),
    )
}

/// Adds an empty blueprint store with `source_id`, streamed from a Rerun DB server the way a
/// dataset blueprint is, and activates a clone of it.
fn activate_clone_of(test_context: &TestContext, source_id: &StoreId) {
    let mut store_hub = test_context.store_hub.lock();
    let mut source = EntityDb::new(source_id.clone());
    source.add_data_source(&Arc::new(LogSource::RedapGrpcStream {
        uri: re_uri::DatasetUri {
            origin: re_uri::Origin::test(),
            dataset_id: EntryId::new().id,
            resource: re_uri::DatasetResource::Segments,
            segment_id: Some(SegmentId::from(source_id.recording_id())),
            fragment: Default::default(),
        },
        open_behavior: re_log_channel::RecordingOpenBehavior::Background,
    }));
    store_hub.insert_entity_db(source);
    store_hub
        .set_cloned_blueprint_active_for_app(source_id)
        .expect("the source blueprint is in the hub");
}

/// Writes a row into the active blueprint, so it has local changes.
fn edit_active_blueprint(test_context: &TestContext) {
    let mut store_hub = test_context.store_hub.lock();
    let active_id = store_hub
        .active_blueprint_id_for_app(&test_context.application_id)
        .expect("the test application has an active blueprint")
        .clone();
    store_hub
        .add_chunk_for_tests(&active_id, &blueprint_chunk())
        .expect("the active blueprint is in the hub");
}

/// One row of blueprint data.
fn blueprint_chunk() -> Arc<Chunk> {
    Arc::new(
        Chunk::builder("viewport")
            .with_archetype(RowId::new(), TimePoint::STATIC, &Clear::flat())
            .build()
            .expect("the chunk has one row"),
    )
}

/// Activates an empty blueprint store with `blueprint_id` as is, without cloning it.
fn activate_without_source(test_context: &TestContext, blueprint_id: StoreId) {
    let mut bundle = StoreBundle::default();
    bundle.insert(EntityDb::new(blueprint_id));
    test_context
        .store_hub
        .lock()
        .load_blueprint_store(bundle, &test_context.application_id)
        .expect("the blueprint belongs to the test application");
}

/// The dropdown sits at the right end of a row, like in the top panel.
///
/// Runs the harness before returning it.
fn dropdown_harness<'a>(
    test_context: &'a TestContext,
    dataset_blueprints: &'a DatasetBlueprints,
) -> egui_kittest::Harness<'a> {
    let mut harness = build_dropdown_harness(test_context, dataset_blueprints, None);
    harness.run();
    harness
}

/// Like [`dropdown_harness`], with `loading_blueprint` as the picked blueprint that the viewer is
/// still streaming. Doesn't run the harness.
fn build_dropdown_harness<'a>(
    test_context: &'a TestContext,
    dataset_blueprints: &'a DatasetBlueprints,
    loading_blueprint: Option<&'a StoreId>,
) -> egui_kittest::Harness<'a> {
    test_context
        .setup_kittest_for_rendering_ui([600.0, 300.0])
        .build_ui(move |ui| {
            ui.set_min_size(ui.available_size());
            test_context.run(&ui.ctx().clone(), |viewer_ctx| {
                // Like the top bar. The button aligns its contents with the layout,
                // so `Align::Min` would put them at the top of the button.
                let top_bar_size = egui::vec2(ui.available_width(), ui.tokens().top_bar_height());
                ui.allocate_ui_with_layout(
                    top_bar_size,
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        dataset_blueprint_dropdown_ui(
                            ui,
                            viewer_ctx.store_context,
                            viewer_ctx.store_hub(),
                            viewer_ctx.command_sender(),
                            dataset_blueprints,
                            loading_blueprint,
                        );
                    },
                );
            });

            test_context.handle_system_commands(ui.ctx());
        })
}

/// Opens the dropdown with the button that shows `active_name`, then the actions menu of the
/// active blueprint.
fn open_actions_menu(harness: &mut egui_kittest::Harness<'_>, active_name: &str) {
    harness.get_by_label(active_name).click();
    harness.run();
    harness.get_by_label("Actions").click();
    harness.run();
}

fn assert_dropdown_label(harness: &egui_kittest::Harness<'_>, label: &str) {
    assert!(
        harness.query_by_label(label).is_some(),
        "the blueprint dropdown should show {label:?}"
    );
}
