use re_log_types::{EntityPath, EntityPathFilter, TimePoint};
use re_sdk_types::archetypes::{self, Boxes3D, Image, LineStrips2D, Pinhole, Points2D};
use re_sdk_types::blueprint::archetypes::{SpatialInformation, VisualBounds2D};
use re_sdk_types::blueprint::components::Enabled;
use re_sdk_types::components::{FillMode, Radius, ViewCoordinates};
use re_test_context::TestContext;
use re_test_viewport::TestContextExt as _;
use re_view_spatial::SpatialView2D;
use re_viewer_context::ViewId;
use re_viewer_context::{BlueprintContext as _, RecommendedView, ViewClass as _, ViewContext};
use re_viewport_blueprint::{ViewBlueprint, ViewProperty};

/// Renders a 2D scene under a pinhole in image coordinates.
/// The scene has an image, points, a line strip, the origin axes and a solid box in front of the
/// camera.
#[test]
fn test_axes_direction_2d() {
    run_axes_direction_2d("axes_direction_2d", None);
}

/// Renders the scene with Y pointing up and X pointing left.
/// The scene is mirrored along both axes compared to image coordinates.
#[test]
fn test_axes_direction_2d_mirrored() {
    run_axes_direction_2d("axes_direction_2d_mirrored", Some(ViewCoordinates::LUF));
}

/// Renders the scene with Y pointing up and X pointing right.
/// The scene is mirrored along Y only, and looks the same as in image coordinates otherwise.
/// Lines, points and the solid box keep their size and stay visible.
#[test]
fn test_axes_direction_2d_mirrored_y() {
    run_axes_direction_2d("axes_direction_2d_mirrored_y", Some(ViewCoordinates::RUB));
}

/// Renders the scene with Y pointing down and X pointing left.
/// The scene is mirrored along X only, and looks the same as in image coordinates otherwise.
/// Lines, points and the solid box keep their size and stay visible.
#[test]
fn test_axes_direction_2d_mirrored_x() {
    run_axes_direction_2d("axes_direction_2d_mirrored_x", Some(ViewCoordinates::LDB));
}

/// Logs Y-up view coordinates on the entity of a 2D view's target frame.
/// The view uses them as its default axes.
#[test]
fn test_axes_direction_2d_logged_view_coordinates() {
    let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
    log_points(&mut test_context, "world");
    test_context.log_entity("world", |builder| {
        builder.with_archetype_auto_row(TimePoint::STATIC, &archetypes::ViewCoordinates::RUB())
    });

    assert_eq!(
        resolved_axes(&mut test_context, "world"),
        ViewCoordinates::RUB
    );
}

/// Logs Y-up view coordinates on a parent of a 2D view's origin.
/// The view only reads its target frame, so it keeps image coordinates as its default axes.
#[test]
fn test_axes_direction_2d_ignores_parent_view_coordinates() {
    let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
    log_points(&mut test_context, "world/points");
    test_context.log_entity("world", |builder| {
        builder.with_archetype_auto_row(TimePoint::STATIC, &archetypes::ViewCoordinates::RUB())
    });

    assert_eq!(
        resolved_axes(&mut test_context, "world/points"),
        ViewCoordinates::RDF
    );
}

fn log_points(test_context: &mut TestContext, entity_path: &str) {
    test_context.log_entity(entity_path, |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &Points2D::new([[0.0, 0.0], [10.0, 0.0], [0.0, 5.0], [10.0, 5.0]]),
        )
    });
}

/// Runs a 2D view with the given origin and returns the `axes` it resolves without a blueprint
/// value.
fn resolved_axes(test_context: &mut TestContext, origin: &str) -> ViewCoordinates {
    let origin = EntityPath::from(origin);
    let view_id = test_context.setup_viewport_blueprint(|_ctx, blueprint| {
        blueprint.add_view_at_root(ViewBlueprint::new(
            SpatialView2D::identifier(),
            RecommendedView {
                origin: origin.clone(),
                query_filter: EntityPathFilter::all(),
            },
        ))
    });

    let mut harness = test_context
        .setup_kittest_for_rendering_3d([300.0, 200.0])
        .build_ui(|ui| test_context.run_with_single_view(ui, view_id));
    harness.run();
    drop(harness);

    let mut view_states = test_context.view_states.lock();
    let view_state =
        view_states.get_mut_or_create(&test_context.recording_store_id, view_id, &SpatialView2D);
    let mut axes = None;
    test_context.run(&egui::Context::default(), |viewer_ctx| {
        let view_ctx = ViewContext {
            viewer_ctx,
            view_id,
            view_class_identifier: SpatialView2D::identifier(),
            space_origin: &origin,
            view_state: &*view_state,
            query_result: &test_context.query_results[&view_id],
        };
        axes = Some(
            ViewProperty::from_archetype::<SpatialInformation>(&view_ctx)
                .component_or_fallback::<ViewCoordinates>(
                    &view_ctx,
                    SpatialInformation::descriptor_axes().component,
                )
                .expect("axes should resolve"),
        );
    });

    axes.expect("axes were resolved")
}

const VIEW_SIZE: egui::Vec2 = egui::vec2(400.0, 300.0);

/// Drags the view with X pointing left and Y pointing up.
/// The scene moves along with the cursor, to the right and down.
#[test]
fn test_axes_direction_2d_mirrored_drag() {
    let (test_context, view_id) = setup_axes_direction_2d(Some(ViewCoordinates::LUF));
    let mut harness = test_context
        .setup_kittest_for_rendering_3d(VIEW_SIZE)
        .build_ui(|ui| test_context.run_with_single_view(ui, view_id));
    harness.run();

    let start = egui::pos2(200.0, 150.0);
    let end = start + egui::vec2(60.0, 40.0);
    harness.event(egui::Event::PointerMoved(start));
    harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    harness.event(egui::Event::PointerMoved(end));
    harness.run();
    harness.event(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.event(egui::Event::PointerGone);
    harness.run();

    harness.snapshot("axes_direction_2d_mirrored_drag");
}

/// Hovers the image in the view with X pointing left and Y pointing up.
/// The tooltip shows the pixel under the cursor, with the magnified image mirrored like the view.
#[test]
fn test_axes_direction_2d_mirrored_hover() {
    let (mut test_context, view_id) = setup_axes_direction_2d(Some(ViewCoordinates::LUF));
    test_context.component_ui_registry = re_component_ui::create_component_ui_registry();
    re_data_ui::register_component_uis(&mut test_context.component_ui_registry);

    let mut harness = test_context
        .setup_kittest_for_rendering_3d(VIEW_SIZE)
        .build_ui(|ui| test_context.run_with_single_view(ui, view_id));
    harness.run();

    // The white pixel of the image.
    harness.event(egui::Event::PointerMoved(egui::pos2(312.0, 182.0)));
    harness.try_run_realtime().ok();

    harness.snapshot("axes_direction_2d_mirrored_hover");
}

fn run_axes_direction_2d(snapshot_name: &str, axes: Option<ViewCoordinates>) {
    let (test_context, view_id) = setup_axes_direction_2d(axes);
    test_context
        .run_view_ui_and_save_renderer_snapshot(view_id, snapshot_name, VIEW_SIZE, None)
        .expect("snapshot matches");
}

/// Logs the 2D scene and adds a 2D view of it with the given `axes`.
fn setup_axes_direction_2d(axes: Option<ViewCoordinates>) -> (TestContext, ViewId) {
    let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();

    test_context.log_entity("world/cam", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &Pinhole::from_focal_length_and_resolution([10.0, 10.0], [10.0, 5.0]),
        )
    });

    // Red, green, blue and white pixels, so the orientation of the image is visible.
    test_context.log_entity("world/cam/image", |builder| {
        let pixels = ndarray::Array3::<u8>::from_shape_vec(
            (2, 2, 3),
            vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255],
        )
        .expect("valid shape");
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &Image::from_color_model_and_tensor(re_sdk_types::encodings::ColorModel::RGB, pixels)
                .expect("valid image"),
        )
    });

    test_context.log_entity("world/cam/points", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &Points2D::new([[0.0, 0.0], [10.0, 0.0], [0.0, 5.0], [10.0, 5.0]])
                .with_colors([[0, 122, 255]])
                .with_radii([Radius::new_ui_points(6.0)]),
        )
    });

    // An "L" shape, so the orientation of the lines is visible.
    test_context.log_entity("world/cam/lines", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &LineStrips2D::new([[[3.0, 1.0], [3.0, 4.0], [5.0, 4.0]]])
                .with_colors([[255, 200, 0]])
                .with_radii([Radius::new_ui_points(3.0)]),
        )
    });

    // A box in front of the camera, which projects into the right half of the image.
    test_context.log_entity("world/box", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &Boxes3D::from_centers_and_half_sizes([(1.5, 0.0, 5.0)], [(0.5, 0.5, 0.5)])
                .with_colors([[255, 0, 255]])
                .with_fill_mode(FillMode::Solid),
        )
    });

    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new(
            SpatialView2D::identifier(),
            RecommendedView {
                origin: "world/cam".into(),
                query_filter: EntityPathFilter::all(),
            },
        );

        ctx.save_blueprint_archetype(
            re_viewport_blueprint::entity_path_for_view_property(
                view.id,
                ctx.store_context
                    .blueprint
                    .storage_engine()
                    .store()
                    .entity_tree(),
                <VisualBounds2D as re_sdk_types::Archetype>::name(),
            ),
            &VisualBounds2D::new(re_sdk_types::encodings::Range2D {
                x_range: [-1.0, 11.0].into(),
                y_range: [-1.0, 6.0].into(),
            }),
        );

        let spatial_information =
            ViewProperty::from_archetype_for_view::<SpatialInformation>(ctx, view.id);
        spatial_information.save_blueprint_component(
            ctx,
            &SpatialInformation::descriptor_show_axes(),
            &Enabled::from(true),
        );
        if let Some(axes) = axes {
            spatial_information.save_blueprint_component(
                ctx,
                &SpatialInformation::descriptor_axes(),
                &axes,
            );
        }

        blueprint.add_view_at_root(view)
    });

    (test_context, view_id)
}
