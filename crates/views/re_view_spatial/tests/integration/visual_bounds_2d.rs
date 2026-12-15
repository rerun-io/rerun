//! How the 2D view maps its visual bounds onto a view with a different aspect ratio.

use re_chunk_store::RowId;
use re_log_types::TimePoint;
use re_sdk_types::archetypes::{Boxes2D, Ellipses2D, LineStrips2D, Points2D};
use re_sdk_types::blueprint::archetypes::VisualBounds2D;
use re_sdk_types::blueprint::components::BoundsFit;
use re_sdk_types::components::Radius;
use re_sdk_types::{Archetype as _, encodings::Range2D};
use re_test_context::TestContext;
use re_test_context::external::egui_kittest::SnapshotResults;
use re_test_viewport::TestContextExt as _;
use re_view_spatial::SpatialView2D;
use re_viewer_context::{BlueprintContext as _, ViewClass as _, ViewId};
use re_viewport_blueprint::ViewBlueprint;

const SNAPSHOT_SIZE: egui::Vec2 = egui::vec2(400.0, 200.0);

/// A circle, in a view with `bounds` stored in the blueprint.
///
/// The circle's line radius is in scene units.
/// A box inside it and points on it have sizes in UI points.
fn setup(bounds: &VisualBounds2D) -> (TestContext, ViewId) {
    let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();

    test_context.log_entity("circle", |builder| {
        builder.with_archetype(
            RowId::new(),
            TimePoint::STATIC,
            &Ellipses2D::from_half_sizes([[100.0, 100.0]])
                .with_line_radii([Radius::new_scene_units(4.0)]),
        )
    });
    test_context.log_entity("box", |builder| {
        builder.with_archetype(
            RowId::new(),
            TimePoint::STATIC,
            &Boxes2D::from_half_sizes([[50.0, 50.0]]).with_radii([Radius::new_ui_points(3.0)]),
        )
    });
    test_context.log_entity("points", |builder| {
        builder.with_archetype(
            RowId::new(),
            TimePoint::STATIC,
            &Points2D::new([[0.0, 100.0], [100.0, 0.0], [0.0, -100.0], [-100.0, 0.0]])
                .with_radii([Radius::new_ui_points(8.0)]),
        )
    });

    let view_id = add_view(&mut test_context, bounds);
    (test_context, view_id)
}

/// Adds a 2D view at the root, with `bounds` stored in the blueprint.
fn add_view(test_context: &mut TestContext, bounds: &VisualBounds2D) -> ViewId {
    test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new_with_root_wildcard(SpatialView2D::identifier());
        let bounds_path = re_viewport_blueprint::entity_path_for_view_property(
            view.id,
            ctx.store_context
                .blueprint
                .storage_engine()
                .store()
                .entity_tree(),
            VisualBounds2D::name(),
        );
        ctx.save_blueprint_archetype(bounds_path, bounds);

        blueprint.add_view_at_root(view)
    })
}

/// Square visual bounds that fit tightly around the circle.
fn square_bounds() -> VisualBounds2D {
    VisualBounds2D::new(Range2D {
        x_range: [-110.0, 110.0].into(),
        y_range: [-110.0, 110.0].into(),
    })
}

/// By default the view letterboxes its visual bounds, so the circle stays round in a wide view.
#[test]
fn test_visual_bounds_2d_letterbox() {
    let (test_context, view_id) = setup(&square_bounds());

    test_context
        .run_view_ui_and_save_renderer_snapshot(
            view_id,
            "visual_bounds_2d_letterbox",
            SNAPSHOT_SIZE,
            None,
        )
        .unwrap();
}

/// With `Stretch`, the bounds fill the wide view and the circle is stretched.
/// Sizes in UI points stay the same in x and y.
#[test]
fn test_visual_bounds_2d_stretch() {
    let (test_context, view_id) = setup(&square_bounds().with_fit(BoundsFit::Stretch));

    test_context
        .run_view_ui_and_save_renderer_snapshot(
            view_id,
            "visual_bounds_2d_stretch",
            SNAPSHOT_SIZE,
            None,
        )
        .unwrap();
}

/// With `Stretch` and no range set, the view shows the whole scene.
#[test]
fn test_visual_bounds_2d_stretch_default_bounds() {
    let (test_context, view_id) =
        setup(&VisualBounds2D::update_fields().with_fit(BoundsFit::Stretch));

    test_context
        .run_view_ui_and_save_renderer_snapshot(
            view_id,
            "visual_bounds_2d_stretch_default_bounds",
            SNAPSHOT_SIZE,
            None,
        )
        .unwrap();
}

/// With `Stretch` and no range set, labeled points with a size in UI points fill the view
/// on both axes, also when their x span is much larger than their y span.
/// A y span of zero, or one that `f32` can barely resolve,
/// shows the points on a line in the middle.
#[test]
fn test_visual_bounds_2d_stretch_default_bounds_wide() {
    let mut snapshot_results = SnapshotResults::new();

    let wide = |y: &dyn Fn(usize) -> f32| -> Vec<[f32; 2]> {
        (0..=20).map(|i| [i as f32 * 1.0e6, y(i)]).collect()
    };
    let cases = [
        (
            "visual_bounds_2d_stretch_default_bounds_wide",
            wide(&|i| 360.0 + 160.0 * (i as f32 * 0.6).sin()),
        ),
        (
            "visual_bounds_2d_stretch_default_bounds_wide_zero_span",
            wide(&|_| 360.0),
        ),
        (
            "visual_bounds_2d_stretch_default_bounds_wide_float_noise",
            wide(&|i| {
                if i % 2 == 0 {
                    360.0
                } else {
                    360.0_f32.next_up()
                }
            }),
        ),
    ];

    for (name, points) in cases {
        let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
        let labels = (0..points.len()).map(|i| if i % 5 == 0 { "label" } else { "" });
        test_context.log_entity("points", |builder| {
            builder.with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &Points2D::new(points)
                    .with_radii([Radius::new_ui_points(5.0)])
                    .with_labels(labels),
            )
        });
        let view_id = add_view(
            &mut test_context,
            &VisualBounds2D::update_fields().with_fit(BoundsFit::Stretch),
        );

        snapshot_results.add(test_context.run_view_ui_and_save_renderer_snapshot(
            view_id,
            name,
            SNAPSHOT_SIZE,
            None,
        ));
    }
}

/// With `Stretch`, hovering a point with a size in UI points picks that point,
/// also away from the center of the view.
/// Hovering elsewhere in the view picks nothing.
#[test]
fn test_visual_bounds_2d_stretch_hover() {
    let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
    test_context.log_entity("point", |builder| {
        builder.with_archetype(
            RowId::new(),
            TimePoint::STATIC,
            &Points2D::new([[80.0, 60.0]]).with_radii([Radius::new_ui_points(8.0)]),
        )
    });
    let view_id = add_view(
        &mut test_context,
        &square_bounds().with_fit(BoundsFit::Stretch),
    );

    let mut harness = test_context
        .setup_kittest_for_rendering_3d(SNAPSHOT_SIZE)
        .build_ui(|ui| {
            test_context.run_with_single_view(ui, view_id);
        });
    harness.run();

    let hovered_entities = || {
        test_context
            .selection_state
            .lock()
            .hovered_items()
            .iter()
            .filter_map(|(item, _)| item.entity_path().cloned())
            .collect::<Vec<re_log_types::EntityPath>>()
    };

    let hover_until = |harness: &mut re_test_context::external::egui_kittest::Harness<'_>,
                       description: &'static str,
                       scene_pos: egui::Pos2,
                       expected: Vec<re_log_types::EntityPath>| {
        // The panel around the view has a margin of 8 points.
        // The bounds go from -110 to 110 on both axes and fill the whole view.
        let view_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, SNAPSHOT_SIZE).shrink(8.0);
        let pointer = view_rect.min
            + egui::vec2(
                (scene_pos.x + 110.0) / 220.0 * view_rect.width(),
                (scene_pos.y + 110.0) / 220.0 * view_rect.height(),
            );
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pointer));

        // GPU picking results arrive after rendered frames.
        re_ui::testing::step_until(description, harness, |harness| {
            harness.render().expect("rendering failed");
            hovered_entities() == expected
        });
    };

    hover_until(
        &mut harness,
        "visual_bounds_2d_stretch_hover_point",
        egui::pos2(80.0, 60.0),
        vec!["point".into()],
    );
    harness.snapshot("visual_bounds_2d_stretch_hover");

    hover_until(
        &mut harness,
        "visual_bounds_2d_stretch_hover_empty",
        egui::pos2(-60.0, -40.0),
        vec![],
    );
}

/// With `Stretch`, a curve whose Y range is many orders of magnitude smaller than its X range fills the view.
/// The curve stays smooth instead of snapping to a few heights.
#[test]
fn test_visual_bounds_2d_stretch_tiny_range() {
    let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();

    let strip: Vec<[f32; 2]> = (0..=200)
        .map(|i| {
            let x = i as f32 * 50.0;
            [x, 1e-3 * (x / 1000.0).sin()]
        })
        .collect();
    test_context.log_entity("curve", |builder| {
        builder.with_archetype(
            RowId::new(),
            TimePoint::STATIC,
            &LineStrips2D::new([strip]).with_radii([Radius::new_ui_points(1.0)]),
        )
    });

    let bounds = VisualBounds2D::new(Range2D {
        x_range: [0.0, 10_000.0].into(),
        y_range: [-1.1e-3, 1.1e-3].into(),
    })
    .with_fit(BoundsFit::Stretch);
    let view_id = add_view(&mut test_context, &bounds);

    test_context
        .run_view_ui_and_save_renderer_snapshot(
            view_id,
            "visual_bounds_2d_stretch_tiny_range",
            SNAPSHOT_SIZE,
            None,
        )
        .unwrap();
}
