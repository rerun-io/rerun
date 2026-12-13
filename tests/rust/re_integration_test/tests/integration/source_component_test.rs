//! Tests for the source component dropdown in the visualizer UI.
//!
//! This test verifies that:
//! 1. The source component dropdown is visible in the selection panel for entities with visualizers
//! 2. Users can change the source component mapping through the UI
//! 3. The changes are correctly persisted in the blueprint

use std::sync::Arc;

use re_integration_test::HarnessExt as _;
use re_integration_test::ViewerHarnessExt as _;
use re_sdk::TimePoint;
use re_sdk_types::VisualizableArchetype as _;
use re_sdk_types::archetypes::Points3D;
use re_sdk_types::blueprint::encodings::{ComponentMappingSource, VisualizerComponentMapping};
use re_test_context::VisualizerBlueprintContext as _;
use re_viewer::external::re_view_spatial;
use re_viewer::external::re_viewer_context::ViewClass as _;
use re_viewer::external::re_viewer_context::ViewId;
use re_viewer::viewer_test_utils::{self, HarnessOptions};
use re_viewport_blueprint::ViewBlueprint;

/// A viewer harness with the blueprint and selection panels open, without data.
fn empty_harness<'a>() -> egui_kittest::Harness<'a, re_viewer::App> {
    let mut harness = viewer_test_utils::viewer_harness(&HarnessOptions {
        window_size: Some(egui::Vec2::new(1200.0, 800.0)),
        max_steps: Some(10),
        ..Default::default()
    });
    harness.init_recording();
    harness.set_blueprint_panel_opened(true);
    harness.set_selection_panel_opened(true);
    harness
}

/// Replaces the blueprint with a single 3D view of everything.
fn add_3d_view(harness: &mut egui_kittest::Harness<'_, re_viewer::App>) {
    harness.clear_current_blueprint();
    harness.setup_viewport_blueprint(|_viewer_context, blueprint| {
        let mut view_3d =
            ViewBlueprint::new_with_root_wildcard(re_view_spatial::SpatialView3D::identifier());
        view_3d.display_name = Some("3D view".to_owned());
        blueprint.add_view_at_root(view_3d);
    });
}

fn make_harness<'a>() -> egui_kittest::Harness<'a, re_viewer::App> {
    let mut harness = empty_harness();

    // Log 3D points with colors and radii - similar to add_visualizer_test
    harness.log_entity("points3d", |builder| {
        builder
            .with_archetype_auto_row(
                TimePoint::STATIC,
                &re_sdk_types::archetypes::Points3D::new([
                    (0.0, 0.0, 0.0),
                    (1.0, 0.0, 0.0),
                    (0.0, 1.0, 0.0),
                    (1.0, 1.0, 0.0),
                ])
                .with_colors([0xFF0000FF, 0x00FF00FF, 0x0000FFFF, 0xFFFF00FF])
                .with_radii([0.1, 0.15, 0.2, 0.25]),
            )
            .with_archetype_auto_row(
                TimePoint::STATIC,
                &re_sdk_types::DynamicArchetype::new("Custom")
                    .with_component::<re_sdk_types::components::Color>(
                        "my_colors",
                        [re_sdk_types::components::Color::from_rgb(255, 0, 255)],
                    ),
            )
    });

    // Set up a 3D view
    add_3d_view(&mut harness);

    harness
}

/// Logs the scalar components `Custom:x`, `Custom:y` and `Custom:z` with four values each on `entity`.
fn log_coordinates(harness: &mut egui_kittest::Harness<'_, re_viewer::App>, entity: &str) {
    let coordinate = |values: [f32; 4]| {
        Arc::new(arrow::array::Float32Array::from(values.to_vec())) as arrow::array::ArrayRef
    };
    harness.log_entity(entity, |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_sdk_types::DynamicArchetype::new("Custom")
                .with_component_from_data("x", coordinate([0.0, 2.0, 0.0, 2.0]))
                .with_component_from_data("y", coordinate([0.0, 0.0, 2.0, 2.0]))
                .with_component_from_data("z", coordinate([0.0, 1.0, 2.0, 3.0])),
        )
    });
}

/// A mapping that combines `Custom:x`, `Custom:y` and `Custom:z` into `Points3D:positions`.
fn combined_positions() -> VisualizerComponentMapping {
    VisualizerComponentMapping::new_sources(
        Points3D::descriptor_positions().component.as_str(),
        ["Custom:x", "Custom:y", "Custom:z"].map(ComponentMappingSource::source_component),
    )
}

/// Saves a `Points3D` visualizer on `entity` in the first view, with [`combined_positions`].
///
/// Returns the id of the view.
fn save_combined_positions(
    harness: &mut egui_kittest::Harness<'_, re_viewer::App>,
    entity: &'static str,
) -> ViewId {
    let view_id = harness.run_with_viewer_context(|ctx| {
        *ctx.query_results
            .keys()
            .next()
            .expect("the harness has a view")
    });
    harness.setup_viewport_blueprint(move |ctx, _blueprint| {
        ctx.save_visualizers(
            &entity.into(),
            view_id,
            [Points3D::default()
                .visualizer()
                .with_mappings([combined_positions().into()])],
        );
    });
    view_id
}

/// The source picker reads the mapped Boolean as text for the state slot's typed preview.
#[tokio::test(flavor = "multi_thread")]
async fn state_source_picker_previews_mapped_boolean() {
    use egui_kittest::kittest::Queryable as _;
    use re_view_state_timeline::{StateTimelineView, StateVisualizer};
    use re_viewer::external::re_viewer_context::IdentifiedViewSystem as _;

    let mut harness = empty_harness();
    harness.log_entity("switch", |builder| {
        builder.with_archetype_auto_row(
            [(re_sdk::Timeline::log_tick(), 1)],
            &re_sdk_types::DynamicArchetype::new("Switch").with_component_from_data(
                "on",
                Arc::new(arrow::array::BooleanArray::from(vec![true])),
            ),
        )
    });
    harness.clear_current_blueprint();
    harness.setup_viewport_blueprint(|ctx, blueprint| {
        let mut view = ViewBlueprint::new_with_root_wildcard(StateTimelineView::identifier());
        view.display_name = Some("States".to_owned());
        ctx.save_visualizers(
            &"switch".into(),
            view.id,
            [
                re_sdk_types::Visualizer::new(StateVisualizer::identifier().as_str())
                    .with_mappings([VisualizerComponentMapping::new_source_component(
                        "StateChange:state",
                        "Switch:on",
                    )
                    .into()]),
            ],
        );
        blueprint.add_view_at_root(view)
    });
    harness.blueprint_tree().right_click_label("States");
    harness.click_label("Expand all");
    harness.blueprint_tree().click_list_item("switch");
    harness
        .selection_panel()
        .click_label("StateChange:state_$source");
    assert!(
        harness.query_by_label("\"true\"").is_some(),
        "expected the state slot's text preview: {harness:?}"
    );
}

/// Test that the source component dropdown is visible and can be interacted with.
#[tokio::test(flavor = "multi_thread")]
pub async fn test_source_component_dropdown() {
    let mut harness = make_harness();

    // Take initial snapshot
    harness.snapshot_app("source_component_1");

    // Expand the view in the blueprint tree
    harness.blueprint_tree().right_click_label("3D view");
    harness.click_label("Expand all");
    harness.snapshot_app("source_component_2");

    // Click on the points3d entity to select it
    // After selection, the Visualizers section should already be expanded showing components
    harness.blueprint_tree().click_list_item("points3d");
    harness.snapshot_app("source_component_3");

    harness
        .selection_panel()
        .toggle_nth_hierarchical_list("radii", 1);
    harness.snapshot_app("source_component_4");

    // Now we should see the "Source" dropdown showing "Points3D:radii"
    harness
        .selection_panel()
        .click_label("Points3D:radii_$source");
    harness.snapshot_app("source_component_5");

    // Select "View default" from the dropdown options to avoid confusion with the "Override" RadioButton
    harness.click_label("View default");
    harness.snapshot_app("source_component_6");

    // Expand for positions as well - here we should see less items.
    harness
        .selection_panel()
        .toggle_nth_hierarchical_list("positions", 1);
    harness
        .selection_panel()
        .click_label("Points3D:positions_$source");
    harness.snapshot_app("source_component_7");

    // Expand for colors as well - here we should see color previews, including a custom component one.
    harness
        .selection_panel()
        .toggle_nth_hierarchical_list("colors", 1);
    harness
        .selection_panel()
        .click_label("Points3D:colors_$source");
    harness.snapshot_app("source_component_8");
}

/// A mapping with several sources shows as combined in the source dropdown, and the points use
/// the combined positions.
/// Opening the dropdown keeps the mapping, picking another source replaces it.
#[tokio::test(flavor = "multi_thread")]
pub async fn test_source_component_dropdown_combined() {
    let mut harness = make_harness();
    log_coordinates(&mut harness, "points3d");
    let view_id = save_combined_positions(&mut harness, "points3d");
    let positions = Points3D::descriptor_positions().component;

    let positions_mapping = |harness: &mut egui_kittest::Harness<'_, re_viewer::App>| {
        harness.run_with_viewer_context(move |ctx| {
            ctx.query_results[&view_id]
                .tree
                .lookup_result_by_path(re_log_types::EntityPath::from("points3d").hash())
                .expect("the entity is in the view")
                .visualizer_instructions[0]
                .component_mappings
                .get(&positions)
                .cloned()
        })
    };

    harness.blueprint_tree().right_click_label("3D view");
    harness.click_label("Expand all");
    harness.blueprint_tree().click_list_item("points3d");
    harness
        .selection_panel()
        .toggle_nth_hierarchical_list("positions", 1);
    harness.snapshot_app("source_component_combined_1");

    harness
        .selection_panel()
        .click_label("Points3D:positions_$source");
    harness.snapshot_app("source_component_combined_2");
    assert_eq!(
        positions_mapping(&mut harness),
        Some(
            re_viewer_context::VisualizerComponentSource::from_blueprint_mapping(
                &combined_positions()
            )
            .unwrap()
        )
    );

    harness.click_label("Points3D:positions");
    assert_eq!(
        positions_mapping(&mut harness),
        Some(re_viewer_context::VisualizerComponentSource::simple_map(
            positions
        ))
    );
}

/// An entity with only scalar components, and a mapping that combines them into positions,
/// is in the view and draws its points.
#[tokio::test(flavor = "multi_thread")]
pub async fn test_combined_mapping_without_visualizable_components() {
    let mut harness = empty_harness();
    log_coordinates(&mut harness, "coordinates");
    add_3d_view(&mut harness);
    save_combined_positions(&mut harness, "coordinates");

    harness.blueprint_tree().right_click_label("3D view");
    harness.click_label("Expand all");
    harness.blueprint_tree().click_list_item("coordinates");
    harness.snapshot_app("combined_mapping_without_visualizable_components");
}
