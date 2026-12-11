//! Snapshot tests for the transforms view.

use egui::Vec2;
use re_log_types::TimePoint;
use re_sdk_types::archetypes;
use re_sdk_types::blueprint::archetypes::TransformGraphOptions;
use re_sdk_types::blueprint::components::{GraphLayoutDirection, TransformFrameFilter};
use re_test_context::TestContext;
use re_test_viewport::TestContextExt as _;
use re_view_transforms::TransformsView;
use re_viewer_context::{RecommendedView, ViewClass as _, ViewId};
use re_viewport_blueprint::{ViewBlueprint, ViewProperty};

/// Named frames `world → base → arm → camera → image` and
/// `world → external_left_rgb_stereo_camera_optical_frame_rectified_and_undistorted`, whose name
/// is too long for a node, with a temporal `base → arm` transform, a pinhole `camera → image`
/// into 2D, a pinhole and a transform between the same frames into the external camera's optical
/// frame, plus an unlinked named frame `lidar`.
/// Also an entity path too long for a node, which only shows up as implicit frames.
#[test]
fn test_help_view() {
    TestContext::test_help_view(|ctx| TransformsView.help(ctx));
}

fn log_robot(test_context: &mut TestContext) {
    let timepoint = TimePoint::from([(
        test_context
            .active_timeline()
            .expect("should have an active timeline"),
        1,
    )]);

    test_context.log_entity("base", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &archetypes::Transform3D::from_translation([1.0, 0.0, 0.0])
                .with_parent_frame("world")
                .with_child_frame("base"),
        )
    });
    test_context.log_entity("arm", |builder| {
        builder.with_archetype_auto_row(
            timepoint,
            &archetypes::Transform3D::from_translation([0.0, 0.0, 0.5])
                .with_parent_frame("base")
                .with_child_frame("arm"),
        )
    });
    test_context.log_entity("camera", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &archetypes::Transform3D::from_translation([0.0, 0.1, 0.0])
                .with_parent_frame("arm")
                .with_child_frame("camera"),
        )
    });
    test_context.log_entity("camera/image", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &archetypes::Pinhole::from_focal_length_and_resolution([500.0, 500.0], [640.0, 480.0])
                .with_parent_frame("camera")
                .with_child_frame("image"),
        )
    });
    let optical_frame = "external_left_rgb_stereo_camera_optical_frame_rectified_and_undistorted";
    test_context.log_entity(optical_frame, |builder| {
        builder
            .with_archetype_auto_row(
                TimePoint::STATIC,
                &archetypes::Transform3D::from_translation([0.0, 2.0, 1.0])
                    .with_parent_frame("world")
                    .with_child_frame(optical_frame),
            )
            .with_archetype_auto_row(
                TimePoint::STATIC,
                &archetypes::Pinhole::from_focal_length_and_resolution(
                    [500.0, 500.0],
                    [640.0, 480.0],
                )
                .with_parent_frame("world")
                .with_child_frame(optical_frame),
            )
    });
    test_context.log_entity(
        "robot_description/visual_geometries_of_the_left_gripper/mesh_of_the_left_gripper_finger_link",
        |builder| {
            builder.with_archetype_auto_row(
                TimePoint::STATIC,
                &archetypes::Transform3D::from_translation([0.0, 0.0, 0.1]),
            )
        },
    );
    test_context.log_entity("lidar", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &archetypes::CoordinateFrame::new("lidar"),
        )
    });
}

fn run_and_save_snapshot(
    test_context: &mut TestContext,
    name: &str,
    size: Vec2,
    hover_pos: Option<egui::Pos2>,
    configure: impl FnOnce(&re_viewer_context::ViewerContext<'_>, ViewId),
) {
    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new(TransformsView::identifier(), RecommendedView::root());
        configure(ctx, view.id);
        blueprint.add_view_at_root(view)
    });

    let mut harness = test_context
        .setup_kittest_for_rendering_ui(size)
        .build_ui(|ui| {
            test_context.run_with_single_view(ui, view_id);
        });

    harness.run();
    if let Some(hover_pos) = hover_pos {
        harness.hover_at(hover_pos);
        // The hover card fades in, which keeps the ui repainting, so step a fixed number of
        // frames rather than `run()`, which bails out on continuous repaints.
        harness.run_steps(20);
    }
    harness.snapshot(name);
}

#[test]
fn named_frames_vertical() {
    let mut test_context = TestContext::new();
    test_context.register_view_class::<TransformsView>();
    log_robot(&mut test_context);

    // Large enough for zoom 1, so the labels are readable.
    run_and_save_snapshot(
        &mut test_context,
        "named_frames_vertical",
        Vec2::new(560.0, 640.0),
        None,
        |_, _| {},
    );
}

#[test]
fn hover_pinhole_frame() {
    let mut test_context = TestContext::new();
    test_context.register_view_class::<TransformsView>();
    log_robot(&mut test_context);

    // Hovers the external camera's optical frame: highlights its path through the fork, and shows
    // the hover card with the frame's full name and 2D subspace.
    run_and_save_snapshot(
        &mut test_context,
        "hover_pinhole_frame",
        Vec2::new(560.0, 640.0),
        Some(egui::pos2(395.0, 220.0)),
        |_, _| {},
    );
}

#[test]
fn all_frames_horizontal() {
    let mut test_context = TestContext::new();
    test_context.register_view_class::<TransformsView>();
    log_robot(&mut test_context);

    run_and_save_snapshot(
        &mut test_context,
        "all_frames_horizontal",
        Vec2::new(1280.0, 800.0),
        None,
        |ctx, view_id| {
            let options =
                ViewProperty::from_archetype_for_view::<TransformGraphOptions>(ctx, view_id);
            options.save_blueprint_component(
                ctx,
                &TransformGraphOptions::descriptor_frame_filter(),
                &TransformFrameFilter::All,
            );
            options.save_blueprint_component(
                ctx,
                &TransformGraphOptions::descriptor_layout_direction(),
                &GraphLayoutDirection::Horizontal,
            );
        },
    );
}
