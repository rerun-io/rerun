use re_log_types::{EntityPath, Timeline};
use re_sdk_types::archetypes::{Scalars, SeriesLines};
use re_sdk_types::blueprint::encodings::{
    ComponentMappingSource, ComponentSourceKind, VisualizerComponentMapping,
};
use re_sdk_types::{VisualizableArchetype as _, components};
use re_test_context::TestContext;
use re_test_context::VisualizerBlueprintContext as _;
use re_test_viewport::TestContextExt as _;
use re_view_time_series::TimeSeriesView;
use re_viewer_context::{ViewClass as _, ViewId, VisualizerComponentSource, VisualizerInstruction};
use re_viewport_blueprint::ViewBlueprint;

fn two_sources(target: &str) -> VisualizerComponentMapping {
    VisualizerComponentMapping::new_sources(
        target,
        [
            ComponentMappingSource::source_component("other"),
            ComponentMappingSource::of_kind(ComponentSourceKind::Default),
        ],
    )
}

fn instruction(
    test_context: &TestContext,
    view_id: ViewId,
    entity: &EntityPath,
) -> VisualizerInstruction {
    let instructions = &test_context.query_results[&view_id]
        .tree
        .lookup_result_by_path(entity.hash())
        .expect("the entity is in the view")
        .visualizer_instructions;
    assert_eq!(instructions.len(), 1);
    instructions[0].clone()
}

/// A visualizer has two mappings with two sources each, which the viewer can't read.
/// The user then gives the target of one of them an override.
/// The blueprint keeps the other mapping, and the override replaces the edited one.
#[test]
fn unsupported_mappings_survive_unrelated_edits() {
    let entity = EntityPath::from("plots/line");
    let colors = SeriesLines::descriptor_colors();
    let widths = SeriesLines::descriptor_widths();

    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();
    test_context.log_entity(entity.clone(), |builder| {
        builder.with_archetype_auto_row([(Timeline::log_tick(), 1)], &Scalars::single(1.0))
    });

    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new_with_root_wildcard(TimeSeriesView::identifier());
        ctx.save_visualizers(
            &entity,
            view.id,
            [SeriesLines::new().visualizer().with_mappings([
                two_sources(colors.component.as_str()).into(),
                two_sources(widths.component.as_str()).into(),
            ])],
        );
        blueprint.add_view_at_root(view)
    });

    let before = instruction(&test_context, view_id, &entity);
    assert_eq!(
        before.unsupported_component_mappings,
        vec![
            two_sources(colors.component.as_str()),
            two_sources(widths.component.as_str()),
        ]
    );

    test_context.run_once_in_egui_central_panel(|ctx, _ui| {
        before.save_override(ctx, &widths, &[components::StrokeWidth::from(2.0)]);
    });
    test_context.handle_system_commands(&egui::Context::default());
    test_context.setup_viewport_blueprint(|_ctx, _blueprint| {});

    let after = instruction(&test_context, view_id, &entity);
    assert_eq!(
        after.unsupported_component_mappings,
        vec![two_sources(colors.component.as_str())]
    );
    assert_eq!(
        after.component_mappings.get(&widths.component),
        Some(&VisualizerComponentSource::Override)
    );
}
