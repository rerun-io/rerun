//! Test the view layout of the `DataFusionTableWidget`.

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use arrow::array::{
    Array as _, ArrayRef, BooleanArray, FixedSizeListArray, Float32Array, Float64Array, Int64Array,
    ListArray, StringArray,
};
use arrow::buffer::OffsetBuffer;
use arrow::datatypes::{DataType, Field, Schema};
use datafusion::prelude::SessionContext;
use egui::accesskit::{Role, Toggled};
use egui::emath::RectTransform;
use egui::mutex::Mutex;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use re_async::AsyncRuntimeHandle;
use re_chunk_store::external::re_chunk::Chunk;
use re_dataframe_ui::{DataFusionTableWidget, TableBlueprints};
use re_entity_db::entity_db::EntityDbClass;
use re_log_types::{EntityPath, StoreId, StoreKind};
use re_sdk_types::archetypes::Points2D;
use re_sdk_types::blueprint::archetypes::{
    ActiveVisualizers, TableBlueprint, TableColumn, TableColumnPreview, ViewBlueprint,
    ViewContents, ViewLayout, VisualBounds2D, VisualizerInstruction,
};
use re_sdk_types::blueprint::components::{TableLayoutKind, VisualizerInstructionId};
use re_sdk_types::blueprint::encodings::VisualizerComponentMapping;
use re_sdk_types::components::Flag;
use re_test_context::TestContext;
use re_types_core::Component as _;
use re_ui::testing::HarnessClickExt as _;
use re_view_spatial::{SpatialView2D, SpatialViewState};
use re_viewer_context::{TableReference, ViewId, blueprint_timepoint_for_writes};

/// The position of each record in the test table.
const POSITIONS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 3.0], [2.5, 2.0], [4.0, 4.0]];

/// A position in the visual bounds of the view without a record.
const EMPTY_POSITION: [f32; 2] = [-4.0, 4.0];

/// The columns of the card shown when a record is hovered.
const HOVER_FIELDS: &[&str] = &["name", "size"];

/// The link of each record in the test table.
const LINKS: [&str; 4] = [
    "rerun+http://localhost:1234/entry/00000000000000000000000000000001",
    "rerun+http://localhost:1234/entry/00000000000000000000000000000002",
    "rerun+http://localhost:1234/entry/00000000000000000000000000000003",
    "rerun+http://localhost:1234/entry/00000000000000000000000000000004",
];

/// The view layout that [`run_view_layout_test`] writes to the table blueprint, and the
/// segment links of the table.
#[derive(Clone, Copy, Default)]
struct ViewLayoutSetup<'a> {
    link: Option<&'a str>,

    /// A column of the table layout that shows previews.
    preview_column: Option<&'a str>,

    /// The column of segment ids that the table generates segment links from.
    segment_id_column: Option<&'a str>,

    /// `None` leaves the fields of the view layout unset.
    fields: Option<&'a [&'a str]>,

    view_tooltips: Option<bool>,

    /// A field of the card that is an editable `Flag`.
    editable_flag: Option<&'a str>,

    /// The column that the radii of the points come from through a component mapping.
    radius_column: Option<&'a str>,

    /// Leaves the visual bounds of the view unset, so that the view fits them to the records.
    /// Otherwise the visual bounds are fixed.
    fit_bounds_to_records: bool,
}

/// A 2D view in the view layout draws one point per record, placed by the `position` column.
#[tokio::test(flavor = "multi_thread")] // `multi_thread` required because `ConnectionRegistryHandle::credentials` uses `block_in_place`.
async fn test_view_layout_positions() {
    run_view_layout_test(
        setup_test_table(),
        ViewLayoutSetup {
            fit_bounds_to_records: true,
            ..Default::default()
        },
        |_, harness| harness.snapshot("view_layout_positions"),
    )
    .await;
}

/// The point radii come from a column through a component mapping.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_radii_from_column() {
    run_view_layout_test(
        setup_test_table(),
        ViewLayoutSetup {
            radius_column: Some("size"),
            fit_bounds_to_records: true,
            ..Default::default()
        },
        |_, harness| harness.snapshot("view_layout_radii_from_column"),
    )
    .await;
}

/// The position column holds a list per record, and the list of one record is empty.
/// That record draws no point.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_empty_position() {
    let (_, values) = position_column(&[[1.0, 1.0], [3.0, 2.0], [4.0, 4.0]]);
    let item_field = Arc::new(Field::new("item", values.data_type().clone(), false));
    let position = ListArray::new(
        item_field,
        OffsetBuffer::new(vec![0, 1, 1, 2, 3].into()),
        values,
        None,
    );
    let schema = Arc::new(Schema::new_with_metadata(
        vec![Field::new("position", position.data_type().clone(), false)],
        Default::default(),
    ));
    let table = common::register_test_table(
        "view_layout_empty_position_table",
        schema,
        vec![Arc::new(position)],
    );

    run_view_layout_test(
        table,
        ViewLayoutSetup {
            fit_bounds_to_records: true,
            ..Default::default()
        },
        |_, harness| harness.snapshot("view_layout_empty_position"),
    )
    .await;
}

/// Hovering a point shows a card with the values of its record.
/// Clicking it selects the record and shows a bar with the number of selected records.
/// While a record is selected, hovering another record shows the card of the hovered record.
///
/// A click with the command modifier adds a record to the selection, and Enter opens the link of
/// each selected record in a new tab.
/// Another such click on a selected record deselects it.
/// The close button of the bar and a new query of the table each deselect all records.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_selection() {
    run_view_layout_test(
        setup_test_table(),
        ViewLayoutSetup {
            link: Some("link"),
            fields: Some(HOVER_FIELDS),
            ..Default::default()
        },
        |test_context, harness| {
            let point_a = record_point(test_context, harness, POSITIONS[0]);
            hover_record(test_context, harness, point_a);
            wait_for_card(harness, "a");
            harness.run();
            harness.snapshot("view_layout_hover");

            harness.click_at(point_a);
            wait_for_selected_records(test_context, harness, 1);
            harness.get_by_label("1 selected");

            let point_b = record_point(test_context, harness, POSITIONS[1]);
            hover_record(test_context, harness, point_b);
            wait_for_card(harness, "b");
            assert!(
                harness.query_by_label("a").is_none(),
                "the card should switch to the hovered record"
            );
            harness.run();
            harness.snapshot("view_layout_selection");

            let opened_urls = record_opened_urls(&harness.ctx);
            harness.click_at_with_modifiers(point_b, egui::Modifiers::COMMAND);
            wait_for_selected_records(test_context, harness, 2);
            harness.key_press(egui::Key::Enter);
            wait_for_opened_urls(test_context, harness, &opened_urls, 2);
            assert_eq!(
                *opened_urls.lock(),
                [
                    egui::OpenUrl::new_tab(LINKS[0]),
                    egui::OpenUrl::new_tab(LINKS[1])
                ]
            );

            // A click next to the center of the record has another position in the same space.
            let next_to_b = point_b + egui::vec2(2.0, 0.0);
            hover_record(test_context, harness, next_to_b);
            harness.click_at_with_modifiers(next_to_b, egui::Modifiers::COMMAND);
            wait_for_selected_records(test_context, harness, 1);

            harness.get_by_label("Clear selection").click();
            wait_for_selected_records(test_context, harness, 0);
            assert!(
                harness.query_by_label("1 selected").is_none(),
                "the selection pill should be gone after clearing the selection"
            );

            hover_record(test_context, harness, point_a);
            harness.click_at(point_a);
            wait_for_selected_records(test_context, harness, 1);
            harness.get_by_label("Refresh table").click();
            wait_for_selected_records(test_context, harness, 0);
            assert!(
                harness.query_by_label("1 selected").is_none(),
                "the selection pill should be gone after a new query"
            );
        },
    )
    .await;
}

/// Without fields and a title, hovering a point shows a card with the name of the record and the
/// columns that the view reads.
/// After a field is shown through the columns menu, the card keeps the name of the record as its
/// title.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_card_fields() {
    run_view_layout_test(
        setup_test_table(),
        ViewLayoutSetup::default(),
        |test_context, harness| {
            let point = record_point(test_context, harness, POSITIONS[0]);
            hover_record(test_context, harness, point);
            wait_for_card(harness, "a");
            harness.get_by_label("Position");
            assert!(
                harness.query_by_label("Size").is_none(),
                "the card should only show the columns that the view reads"
            );

            edit_columns(test_context, harness, "Show column Size");
            let point = record_point(test_context, harness, POSITIONS[1]);
            hover_record(test_context, harness, point);
            wait_for_card(harness, "b");
            harness.get_by_label("Size");
        },
    )
    .await;
}

/// A view that turns its tooltips on still shows the card for a hovered point, and no tooltip
/// of its own.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_view_tooltips() {
    run_view_layout_test(
        setup_test_table(),
        ViewLayoutSetup {
            fields: Some(HOVER_FIELDS),
            view_tooltips: Some(true),
            ..Default::default()
        },
        |test_context, harness| {
            let point = record_point(test_context, harness, POSITIONS[0]);
            hover_record(test_context, harness, point);

            // Step until no repaint is due within a second, so the card and tooltips had the
            // time to show.
            // `run` stops at a repaint that is due later.
            harness.run();
            // The bottom bar asks for a repaint every second to update its timestamp.
            re_ui::testing::step_until("wait for the hover delays", harness, |harness| {
                harness
                    .output()
                    .viewport_output
                    .get(&egui::ViewportId::ROOT)
                    .is_some_and(|output| output.repaint_delay >= Duration::from_secs(1))
            });

            assert!(
                harness.query_by_label("a").is_some(),
                "the card should show"
            );
            assert!(
                harness.query_by_label_contains("Hover position").is_none(),
                "the view should show no tooltip while the table shows the card"
            );
        },
    )
    .await;
}

/// In a table without a name column, hiding all fields through the columns menu leaves the card
/// without content.
/// Hovering a point then shows the view's own tooltip.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_hide_all_fields_keeps_view_tooltips() {
    run_view_layout_test(
        setup_link_table(&POSITIONS),
        ViewLayoutSetup::default(),
        |test_context, harness| {
            edit_columns(test_context, harness, "Hide all");
            let point = record_point(test_context, harness, POSITIONS[0]);
            hover_record(test_context, harness, point);
            re_ui::testing::step_until("show the view's tooltip", harness, |harness| {
                harness.query_by_label_contains("Hover position").is_some()
            });
        },
    )
    .await;
}

/// The "Open" button of the bar opens the link of the selected record, in a new tab with the
/// command modifier.
/// Without a `link`, it opens the link of the table's preview column, else the segment link of
/// the record.
/// In a table with one row, the view picks the record as the whole entity, and the bar still
/// opens its link.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_open_link() {
    let segment_link =
        "rerun+http://localhost:1234/dataset/00000000000000000000000000000001?segment_id=a";
    let link = ViewLayoutSetup {
        link: Some("link"),
        ..Default::default()
    };
    let cases = [
        (
            "link",
            setup_test_table(),
            link,
            egui::Modifiers::NONE,
            egui::OpenUrl::same_tab(LINKS[0]),
        ),
        (
            "link with the command modifier",
            setup_test_table(),
            link,
            egui::Modifiers::COMMAND,
            egui::OpenUrl::new_tab(LINKS[0]),
        ),
        (
            "preview column",
            setup_test_table(),
            ViewLayoutSetup {
                preview_column: Some("link"),
                ..Default::default()
            },
            egui::Modifiers::NONE,
            egui::OpenUrl::same_tab(LINKS[0]),
        ),
        (
            "segment link",
            setup_test_table(),
            ViewLayoutSetup {
                segment_id_column: Some("name"),
                ..Default::default()
            },
            egui::Modifiers::NONE,
            egui::OpenUrl::same_tab(segment_link),
        ),
        (
            "table with one row",
            setup_link_table(&[POSITIONS[0]]),
            link,
            egui::Modifiers::NONE,
            egui::OpenUrl::same_tab(LINKS[0]),
        ),
    ];

    for (case, table, setup, modifiers, expected_url) in cases {
        run_view_layout_test(table, setup, |test_context, harness| {
            let opened_urls = record_opened_urls(&harness.ctx);
            let point = record_point(test_context, harness, POSITIONS[0]);
            hover_record(test_context, harness, point);
            harness.click_at(point);
            wait_for_selected_records(test_context, harness, 1);

            harness
                .get_by_label_contains("Open")
                .click_modifiers(modifiers);
            wait_for_opened_urls(test_context, harness, &opened_urls, 1);
            assert_eq!(*opened_urls.lock(), [expected_url], "{case}");
        })
        .await;
    }
}

/// The card stays open while the pointer moves from the record to the card, and the editable
/// flag in the header of the card can be changed there.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_card_edits_flag() {
    run_view_layout_test(
        setup_flag_table(),
        ViewLayoutSetup {
            fields: Some(&["name"]),
            editable_flag: Some("flag"),
            ..Default::default()
        },
        |test_context, harness| {
            let point = record_point(test_context, harness, POSITIONS[0]);
            hover_record(test_context, harness, point);
            wait_for_card(harness, "a");
            // Between the record and the card, the pointer moves for longer than the card lingers.
            let flag = harness.get_by_role_and_label(egui::Role::CheckBox, "Flag");
            let target = flag.rect().center();
            move_pointer(test_context, harness, point, target, 240);
            harness.run();

            let flag = harness.get_by_role_and_label(egui::Role::CheckBox, "Flag");
            assert_eq!(flag.accesskit_node().toggled(), Some(Toggled::False));
            flag.click();
            harness.run();
            let flag = harness.get_by_role_and_label(egui::Role::CheckBox, "Flag");
            assert_eq!(flag.accesskit_node().toggled(), Some(Toggled::True));
        },
    )
    .await;
}

/// Zooming or panning the view closes the card at once, also while the pointer stays on the
/// record.
/// The card also closes while the pointer moves away from it, before the pointer stops.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_card_closes() {
    type CloseCard = fn(&TestContext, &mut Harness<'_>, egui::Pos2);
    let cases: [(&str, CloseCard); 3] = [
        ("zooming", |_, harness, _| {
            harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 50.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
        }),
        ("panning", |_, harness, point| {
            harness.drag_at(point);
            harness.hover_at(point + egui::vec2(40.0, 0.0));
            harness.step();
        }),
        ("moving away", |test_context, harness, point| {
            // The card shows above the record, and the pointer moves down, away from it.
            let target = record_point(test_context, harness, EMPTY_POSITION);
            move_pointer(test_context, harness, point, target, 60);
        }),
    ];

    for (case, close_card) in cases {
        run_view_layout_test(
            setup_test_table(),
            ViewLayoutSetup::default(),
            |test_context, harness| {
                let point = record_point(test_context, harness, POSITIONS[0]);
                hover_record(test_context, harness, point);
                wait_for_card(harness, "a");

                close_card(test_context, harness, point);
                assert!(
                    harness.query_by_label("a").is_none(),
                    "{case} should close the card"
                );
            },
        )
        .await;
    }
}

/// The point of the record at `position`, from the part of the scene that the 2D view showed in
/// the last frame.
fn record_point(
    test_context: &TestContext,
    harness: &Harness<'_>,
    position: [f32; 2],
) -> egui::Pos2 {
    let rows_store_id = test_context
        .store_hub
        .lock()
        .store_bundle()
        .entity_dbs()
        .find(|entity_db| entity_db.store_class() == EntityDbClass::TableRows)
        .expect("the view layout should have a rows recording")
        .store_id()
        .clone();
    let visible_scene_rect = test_context
        .view_states
        .lock()
        .get(&rows_store_id, layout_view_id(), &SpatialView2D)
        .and_then(|state| state.as_any().downcast_ref::<SpatialViewState>())
        .and_then(|state| state.screen_space_2d)
        .expect("the 2D view should have been shown")
        .visible_scene_rect;
    // The 2D view is the only widget of the view layout without a role.
    let view_rect = harness.get_by_role(egui::Role::Unknown).rect();
    RectTransform::from_to(visible_scene_rect, view_rect).transform_pos(position.into())
}

/// Moves the pointer to `point` and waits until the view hovers a record, at another record or
/// position than before.
fn hover_record(test_context: &TestContext, harness: &mut Harness<'_>, point: egui::Pos2) {
    let hovered_before = test_context.selection_state.lock().hovered_items().clone();
    harness.hover_at(point);
    re_ui::testing::step_until("hover the record", harness, |harness| {
        // Picking reads back the GPU frame, which only exists after rendering.
        harness.render().expect("the harness renders");
        test_context.handle_system_commands(&harness.ctx);
        let selection_state = test_context.selection_state.lock();
        let hovered = selection_state.hovered_items();
        *hovered != hovered_before
            && matches!(
                hovered.single_item(),
                Some(re_viewer_context::Item::DataResult(_))
            )
    });
}

/// Steps the harness until the card with `title` shows.
fn wait_for_card(harness: &mut Harness<'_>, title: &str) {
    re_ui::testing::step_until("show the card", harness, |harness| {
        harness.query_by_label(title).is_some()
    });
}

/// Moves the pointer from `from` to `to` in `frames` frames of a sixtieth of a second each, and
/// updates the hovered record in each frame.
fn move_pointer(
    test_context: &TestContext,
    harness: &mut Harness<'_>,
    from: egui::Pos2,
    to: egui::Pos2,
    frames: usize,
) {
    // egui only measures the pointer velocity from several positions within a tenth of a
    // second, so the frames are shorter than the step time of the harness.
    let mut time = harness.ctx.input(|input| input.time);
    for frame in 1..=frames {
        time += 1.0 / 60.0;
        harness.input_mut().time = Some(time);
        harness.hover_at(from.lerp(to, frame as f32 / frames as f32));
        harness.step();
        // Picking reads back the GPU frame, which only exists after rendering.
        harness.render().expect("the harness renders");
        test_context.handle_system_commands(&harness.ctx);
    }
    // Later steps advance the time by the step time of the harness.
    harness.input_mut().time = None;
}

/// Opens the columns menu, clicks the button with `label` and closes the menu again.
fn edit_columns(test_context: &TestContext, harness: &mut Harness<'_>, label: &str) {
    harness.get_by_label("Columns").click();
    harness.run();
    harness.get_by_label(label).click();
    harness.key_press(egui::Key::Escape);
    harness.run();
    // The columns menu writes to the blueprint through a system command.
    test_context.handle_system_commands(&harness.ctx);
    harness.run();
}

/// Steps the harness until `count` records are selected and the table has loaded.
///
/// Like the viewer, each step removes the selected records that the table no longer shows.
fn wait_for_selected_records(test_context: &TestContext, harness: &mut Harness<'_>, count: usize) {
    re_ui::testing::step_until("select the records", harness, |harness| {
        test_context.handle_system_commands(&harness.ctx);
        let mut selection_state = test_context.selection_state.lock();
        let mut shown = selection_state.selected_items().clone();
        shown.retain(|item, _| re_dataframe_ui::is_shown_record(&harness.ctx, item) != Some(false));
        selection_state.set_selection(shown);
        let num_selected = selection_state
            .selected_items()
            .iter_items()
            .filter(|item| matches!(item, re_viewer_context::Item::DataResult(_)))
            .count();
        num_selected == count && harness.query_by_role(Role::ProgressIndicator).is_none()
    });
    harness.run();
}

/// Every URL that the UI opens from now on, in the order it opens them.
fn record_opened_urls(egui_ctx: &egui::Context) -> Arc<Mutex<Vec<egui::OpenUrl>>> {
    let opened_urls = Arc::new(Mutex::new(Vec::new()));
    let opened_urls_in_pass = Arc::clone(&opened_urls);
    egui_ctx.on_end_pass(
        "record_opened_urls",
        Arc::new(move |ui| {
            ui.ctx().output(|output| {
                let mut opened_urls = opened_urls_in_pass.lock();
                for command in &output.commands {
                    if let egui::OutputCommand::OpenUrl(url) = command {
                        opened_urls.push(url.clone());
                    }
                }
            });
        }),
    );
    opened_urls
}

/// Steps the harness until the UI has opened `count` URLs.
fn wait_for_opened_urls(
    test_context: &TestContext,
    harness: &mut Harness<'_>,
    opened_urls: &Mutex<Vec<egui::OpenUrl>>,
    count: usize,
) {
    re_ui::testing::step_until("open the link", harness, |harness| {
        test_context.handle_system_commands(&harness.ctx);
        opened_urls.lock().len() >= count
    });
}

/// The view of the view layout.
fn layout_view_id() -> ViewId {
    ViewId::hashed_from_str("view_layout")
}

/// Shows `table` in a 2D view of a view layout set up by `setup`, and runs `then` once the table
/// is loaded.
///
/// The `Points2D` visualizer of the view reads its positions from the `position` column.
async fn run_view_layout_test(
    (session_context, table_ref): (Arc<SessionContext>, &'static str),
    setup: ViewLayoutSetup<'_>,
    then: impl FnOnce(&TestContext, &mut Harness<'_>),
) {
    let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
    test_context.component_ui_registry = re_component_ui::create_component_ui_registry();
    let runtime_handle = AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()
        .expect("the test runs on a tokio runtime");
    let entry_uri = LINKS[0]
        .parse::<re_uri::EntryUri>()
        .expect("test entry URI should be valid");
    // Only the values of a remote table can be edited.
    let table_reference = TableReference::from(entry_uri.clone());

    let table_blueprints = {
        let blueprint_id = StoreId::random(StoreKind::Blueprint, "view-layout-blueprint-test");
        let mut store_hub = test_context.store_hub.lock();
        let store = store_hub.store_bundle_mut().blueprint_entry(&blueprint_id);
        let timepoint = blueprint_timepoint_for_writes(store);
        let mut log = |path: EntityPath, archetype: &dyn re_types_core::AsComponents| {
            let chunk = Chunk::builder(path)
                .with_archetype_auto_row(timepoint.clone(), archetype)
                .build()
                .expect("blueprint chunk should build");
            store
                .add_chunk(&Arc::new(chunk))
                .expect("blueprint chunk should be added");
        };

        let view_id = layout_view_id();
        let view_path = view_id.as_entity_path();
        let mut view_blueprint = ViewBlueprint::new("2D").with_space_origin("/rows");
        if let Some(tooltips) = setup.view_tooltips {
            view_blueprint = view_blueprint.with_tooltips(tooltips);
        }
        log(view_path.clone(), &view_blueprint);
        log(
            view_path.join(&"ViewContents".into()),
            &ViewContents::new(["+ /rows"]),
        );
        log(
            view_path.join(&"defaults".into()),
            &Points2D::update_fields().with_radii([0.1]),
        );
        if !setup.fit_bounds_to_records {
            log(
                view_path.join(&"VisualBounds2D".into()),
                &VisualBounds2D::new(re_sdk_types::encodings::Range2D {
                    x_range: [-5.0, 5.0].into(),
                    y_range: [-3.0, 5.0].into(),
                }),
            );
        }

        let mapping = |target: re_types_core::ComponentDescriptor, column: &str| {
            VisualizerComponentMapping::new_column(target.component.as_str(), column)
        };
        let mappings = std::iter::chain(
            [mapping(Points2D::descriptor_positions(), "position")],
            setup
                .radius_column
                .map(|column| mapping(Points2D::descriptor_radii(), column)),
        );
        let rows = EntityPath::from("/rows");
        let instruction_id = VisualizerInstructionId::new_deterministic(&rows, 0);
        let base_path =
            ViewContents::blueprint_base_visualizer_path_for_entity(view_id.uuid(), &rows);
        log(
            base_path.join(&EntityPath::from_single_string(instruction_id.to_string())),
            &VisualizerInstruction::new("Points2D").with_component_map(mappings),
        );
        log(base_path, &ActiveVisualizers::new([instruction_id]));

        let mut view_layout = ViewLayout::new(view_path.to_string());
        if let Some(fields) = setup.fields {
            view_layout = view_layout.with_field_order(std::iter::chain(
                fields.iter().copied(),
                setup.editable_flag,
            ));
        }
        if let Some(link) = setup.link {
            view_layout = view_layout.with_link(link);
        }
        log("table/layouts/view".into(), &view_layout);
        if let Some(flag) = setup.editable_flag {
            log(
                format!("table/layouts/view/fields/{flag}").into(),
                &TableColumn::new()
                    .with_column_type(Flag::name())
                    .with_editable(true),
            );
        }
        if let Some(preview_column) = setup.preview_column {
            log(
                format!("table/layouts/table/columns/{preview_column}").into(),
                &TableColumnPreview::new([view_path.to_string()]),
            );
        }
        log(
            "table".into(),
            &TableBlueprint::update_fields().with_layout(TableLayoutKind::View),
        );

        let mut table_blueprints = TableBlueprints::default();
        table_blueprints
            .set_default_blueprint(&table_reference, &blueprint_id, &mut store_hub)
            .expect("default table blueprint should be set");
        table_blueprints
    };

    let mut harness = test_context
        .setup_kittest_for_rendering_3d([600.0, 500.0])
        .build_ui(|ui| {
            test_context.run_recording(&ui.ctx().clone(), |ctx| {
                ui.set_style(ui.ctx().global_style());
                let mut widget = DataFusionTableWidget::new(
                    Arc::clone(&session_context),
                    table_ref,
                    table_reference.clone(),
                );
                if let Some(segment_id_column) = setup.segment_id_column {
                    widget = widget.generate_segment_links(
                        "segment_link".into(),
                        segment_id_column.into(),
                        entry_uri.origin.clone(),
                        entry_uri.entry_id,
                    );
                }
                widget.show(
                    ctx.app_ctx,
                    &runtime_handle,
                    ui,
                    &table_blueprints,
                    &mut test_context.view_states.lock(),
                );
            });
        });
    common::run_async_harness(&test_context, &mut harness).await;
    harness.run();

    assert!(harness.query_by_label("2D view").is_some());
    then(&test_context, &mut harness);
}

/// A table with a position column, a size column, a name column, and a link column.
fn setup_test_table() -> (Arc<SessionContext>, &'static str) {
    let (position_field, position) = position_column(&POSITIONS);
    let schema = Arc::new(Schema::new_with_metadata(
        vec![
            position_field,
            Field::new("size", DataType::Float64, false),
            Field::new("name", DataType::Utf8, false),
            Field::new("link", DataType::Utf8, false),
        ],
        Default::default(),
    ));
    common::register_test_table(
        "view_layout_table",
        schema,
        vec![
            position,
            Arc::new(Float64Array::from(vec![0.1, 0.2, 0.4, 0.3])),
            Arc::new(StringArray::from(vec!["a", "b", "c", "d"])),
            Arc::new(StringArray::from(LINKS.to_vec())),
        ],
    )
}

/// A table without a name column, with a `position` and a `link` column, with one record per
/// position.
fn setup_link_table(positions: &[[f32; 2]]) -> (Arc<SessionContext>, &'static str) {
    let (position_field, position) = position_column(positions);
    let schema = Arc::new(Schema::new_with_metadata(
        vec![position_field, Field::new("link", DataType::Utf8, false)],
        Default::default(),
    ));
    common::register_test_table(
        "view_layout_link_table",
        schema,
        vec![
            position,
            Arc::new(StringArray::from(LINKS[..positions.len()].to_vec())),
        ],
    )
}

/// A table with two records, each with an `id` index, a `position`, a `name`, and an unset `flag`.
fn setup_flag_table() -> (Arc<SessionContext>, &'static str) {
    let (position_field, position) = position_column(&POSITIONS[..2]);
    let id_field = Field::new("id", DataType::Int64, false).with_metadata(
        [(
            re_sorbet::metadata::SORBET_IS_TABLE_INDEX.to_owned(),
            "true".to_owned(),
        )]
        .into(),
    );
    let schema = Arc::new(Schema::new_with_metadata(
        vec![
            id_field,
            position_field,
            Field::new("name", DataType::Utf8, false),
            Field::new("flag", DataType::Boolean, false),
        ],
        Default::default(),
    ));
    common::register_test_table(
        "view_layout_flag_table",
        schema,
        vec![
            Arc::new(Int64Array::from(vec![1, 2])),
            position,
            Arc::new(StringArray::from(vec!["a", "b"])),
            Arc::new(BooleanArray::from(vec![false, false])),
        ],
    )
}

/// The `position` column of a table, a fixed size list of two floats per row.
fn position_column(positions: &[[f32; 2]]) -> (Field, ArrayRef) {
    let item_field = Arc::new(Field::new("item", DataType::Float32, false));
    let position = FixedSizeListArray::new(
        Arc::clone(&item_field),
        2,
        Arc::new(Float32Array::from_iter_values(
            positions.iter().flatten().copied(),
        )),
        None,
    );
    let field = Field::new("position", DataType::FixedSizeList(item_field, 2), false);
    (field, Arc::new(position))
}
