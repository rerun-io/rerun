use re_chunk_store::RowId;
use re_log_types::TimePoint;
use re_sdk_types::archetypes::Image;
use re_test_context::TestContext;
use re_test_context::external::egui_kittest::Harness;
use re_test_context::external::egui_kittest::kittest::Queryable as _;
use re_test_viewport::TestContextExt as _;
use re_ui::testing::step_until;
use re_viewer_context::{ViewClass as _, ViewId};
use re_viewport_blueprint::ViewBlueprint;

/// Hovering a stack of images shows tooltips for the topmost few only, plus one tooltip that
/// counts the rest. Holding the show-extras modifier shows all of them.
#[test]
fn test_image_tooltip_limit() {
    let mut test_context = TestContext::new_with_view_class::<re_view_spatial::SpatialView2D>();
    let view_id = log_stacked_images(&mut test_context, 0.5);

    let mut harness = test_context
        .setup_kittest_for_rendering_3d(egui::vec2(800.0, 900.0))
        .build_ui(|ui| {
            test_context.run_with_single_view(ui, view_id);
        });
    harness.run();

    hover_until(&mut harness, "2 more tooltips");
    harness.snapshot("image_tooltip_limit");

    show_all_tooltips(&mut harness);
}

/// Hovering a stack of opaque images shows a tooltip for the topmost one only, plus one tooltip
/// that counts the rest. Holding the show-extras modifier shows all of them.
#[test]
fn test_image_tooltips_of_covered_images() {
    let mut test_context = TestContext::new_with_view_class::<re_view_spatial::SpatialView2D>();
    let view_id = log_stacked_images(&mut test_context, 1.0);

    let mut harness = test_context
        .setup_kittest_for_rendering_3d(egui::vec2(800.0, 900.0))
        .build_ui(|ui| {
            test_context.run_with_single_view(ui, view_id);
        });
    harness.run();

    hover_until(&mut harness, "5 more tooltips");
    assert_eq!(
        harness.query_all_by_label_contains("image_").count(),
        1,
        "only the topmost image should have a tooltip"
    );

    show_all_tooltips(&mut harness);
}

/// Logs 6 stacked grayscale images with the given opacity, and adds a 2D view showing them.
fn log_stacked_images(test_context: &mut TestContext, opacity: f32) -> ViewId {
    let (width, height) = (8, 8);
    for i in 0..6_u8 {
        test_context.log_entity(format!("image_{i}"), |builder| {
            builder.with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &Image::from_l8(vec![i * 40; width * height], [width as u32, height as u32])
                    .with_opacity(opacity),
            )
        });
    }

    test_context.setup_viewport_blueprint(|_ctx, blueprint| {
        blueprint.add_view_at_root(ViewBlueprint::new_with_root_wildcard(
            re_view_spatial::SpatialView2D::identifier(),
        ))
    })
}

/// Hovers the images and waits until the tooltip counting the hidden ones shows `hint`.
fn hover_until(harness: &mut Harness<'_>, hint: &'static str) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(150.0, 150.0)));
    step_until(hint, harness, |harness| {
        harness.query_by_label(hint).is_some()
    });
}

/// Holds the show-extras modifier and waits until all 6 images have a tooltip.
fn show_all_tooltips(harness: &mut Harness<'_>) {
    harness
        .input_mut()
        .events
        .push(egui::Event::ModifiersChanged(re_ui::SHOW_EXTRAS_MODIFIER));
    step_until("all image tooltips", harness, |harness| {
        harness.query_all_by_label_contains("more tooltip").count() == 0
            && harness.query_all_by_label_contains("image_").count() == 6
    });
}
