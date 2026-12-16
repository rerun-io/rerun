use std::sync::Arc;

use re_chunk::{Chunk, ChunkBuilder};
use re_log_types::external::arrow::array::{
    Array, Float32Array, Float64Array, StringArray, StructArray,
};
use re_log_types::external::arrow::datatypes::{DataType, Field};
use re_log_types::{EntityPath, TimeInt, TimePoint, Timeline};
use re_sdk_types::blueprint::{archetypes::PlotLegend, components::Corner2D};
use re_sdk_types::{
    Component as _, ComponentDescriptor, DynamicArchetype, RowId, SerializedComponentBatch,
};
use re_test_context::TestContext;
use re_test_context::external::egui_kittest::SnapshotResults;
use re_test_viewport::TestContextExt as _;
use re_view_time_series::TimeSeriesView;
use re_viewer_context::{BlueprintContext as _, ViewClass as _, ViewId};
use re_viewport_blueprint::{ViewBlueprint, ViewContents, ViewProperty};

fn color_gradient0(step: i64) -> re_sdk_types::components::Color {
    re_sdk_types::components::Color::from_rgb((step * 8) as u8, 255 - (step * 8) as u8, 0)
}

fn color_gradient1(step: i64) -> re_sdk_types::components::Color {
    re_sdk_types::components::Color::from_rgb(255 - (step * 8) as u8, 0, (step * 8) as u8)
}

#[test]
pub fn test_clear_series_points_and_line() {
    let mut snapshot_results = SnapshotResults::new();
    for two_series_per_entity in [false, true] {
        test_clear_series_points_and_line_impl(two_series_per_entity, &mut snapshot_results);
    }
}

fn test_clear_series_points_and_line_impl(
    two_series_per_entity: bool,
    snapshot_results: &mut SnapshotResults,
) {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    // There are some intricacies involved with this test. `SeriesLines` and
    // `SeriesPoints` can both be logged without any associated data (all
    // fields are optional). Now that indicators are gone, no data is logged
    // at all when no fields are specified.
    //
    // The reason why `SeriesLines` still shows up is because it is the fallback
    // visualizer for scalar values. We force `SeriesPoints` to have data, by
    // explicitly setting the marker shape to circle.
    test_context.log_entity("plots/line", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_sdk_types::archetypes::SeriesLines::new(),
        )
    });
    test_context.log_entity("plots/point", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_sdk_types::archetypes::SeriesPoints::new()
                .with_markers([re_sdk_types::components::MarkerShape::Circle]),
        )
    });

    for i in 0..32 {
        let timepoint = TimePoint::from([(timeline, i)]);

        match i {
            15 => {
                test_context.log_entity("plots", |builder| {
                    builder.with_archetype_auto_row(
                        timepoint,
                        &re_sdk_types::archetypes::Clear::new(true),
                    )
                });
            }
            16..18 => {
                // Gap.
            }
            _ => {
                let data = if two_series_per_entity {
                    re_sdk_types::archetypes::Scalars::default().with_scalars([
                        (i as f64 / 5.0).sin(),
                        (i as f64 / 5.0 + 1.0).cos(), // Shifted a bit to make the cap more visible
                    ])
                } else {
                    re_sdk_types::archetypes::Scalars::single((i as f64 / 5.0).sin())
                };

                test_context.log_entity("plots/line", |builder| {
                    builder.with_archetype_auto_row(timepoint.clone(), &data)
                });
                test_context.log_entity("plots/point", |builder| {
                    builder.with_archetype_auto_row(timepoint, &data)
                });
            }
        }
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        &format!(
            "clear_series_points_and_line{}",
            if two_series_per_entity {
                "_two_series_per_entity"
            } else {
                ""
            }
        ),
        egui::vec2(300.0, 300.0),
        None,
    ));
}

/// A single entity carrying multiple `Float64` channels (`a`, `b`, `c`) is auto-spawned as
/// one visualizer instruction per channel, and the channels should render with distinct colors.
#[test]
fn test_multi_channel_scalars_per_entity() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    for i in 0..32 {
        let t = i as f64 / 5.0;
        test_context.log_entity("channels", |builder| {
            builder.with_archetype_auto_row(
                [(timeline, i)],
                &DynamicArchetype::new("channels")
                    .with_component_from_data("a", Arc::new(Float64Array::from(vec![t.sin()])))
                    .with_component_from_data(
                        "b",
                        Arc::new(Float64Array::from(vec![t.cos() + 2.0])),
                    )
                    .with_component_from_data(
                        "c",
                        Arc::new(Float64Array::from(vec![(t * 0.5).sin() - 2.0])),
                    ),
            )
        });
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "multi_channel_scalars_per_entity",
        egui::vec2(400.0, 300.0),
        None,
    ));
}

#[test]
fn test_custom_scalar_component_identifier() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    for i in 0..32 {
        let t = i as f64 / 5.0;
        test_context.log_entity("custom_scalar", |builder| {
            builder.with_archetype_auto_row(
                [(timeline, i)],
                &DynamicArchetype::new("custom")
                    .with_component::<re_sdk_types::components::Scalar>("custom_scalar", [t.sin()]),
            )
        });

        let struct_array = StructArray::from(vec![
            (
                Arc::new(Field::new("sin", DataType::Float64, false)),
                Arc::new(Float64Array::from(vec![t.sin() - 2.0])) as Arc<dyn Array>,
            ),
            (
                Arc::new(Field::new("cos", DataType::Float64, false)),
                Arc::new(Float64Array::from(vec![t.cos() - 4.0])) as Arc<dyn Array>,
            ),
            (
                Arc::new(Field::new("label", DataType::Utf8, false)),
                Arc::new(StringArray::from(vec!["not plottable"])) as Arc<dyn Array>,
            ),
        ]);
        test_context.log_entity("custom_struct_scalar", |builder| {
            builder.with_serialized_batch(
                RowId::new(),
                [(timeline, i)],
                SerializedComponentBatch {
                    descriptor: ComponentDescriptor::partial("custom_struct")
                        .with_archetype("CustomArchetype".into())
                        .with_component_type(re_sdk_types::components::Scalar::name()),
                    array: Arc::new(struct_array),
                },
            )
        });
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "custom_scalar_component_identifier",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

fn scalars_for_properties_test(
    step: i64,
    multiple_scalars: bool,
) -> (
    re_sdk_types::archetypes::Scalars,
    re_sdk_types::archetypes::Scalars,
) {
    if multiple_scalars {
        (
            re_sdk_types::archetypes::Scalars::new([
                (step as f64 / 5.0).sin() + 1.0,
                (step as f64 / 5.0).cos() + 1.0,
            ]),
            re_sdk_types::archetypes::Scalars::new([
                (step as f64 / 5.0).cos(),
                (step as f64 / 5.0).sin(),
            ]),
        )
    } else {
        (
            re_sdk_types::archetypes::Scalars::single((step as f64 / 5.0).sin()),
            re_sdk_types::archetypes::Scalars::single((step as f64 / 5.0).cos()),
        )
    }
}

#[test]
fn test_line_properties() {
    let mut snapshot_results = SnapshotResults::new();
    for multiple_properties in [false, true] {
        let multiple_scalars = true;
        test_line_properties_impl(multiple_properties, multiple_scalars, &mut snapshot_results);
    }
}

#[expect(clippy::fn_params_excessive_bools)] // private function 🤷‍♂️
fn test_line_properties_impl(
    multiple_properties: bool,
    multiple_scalars: bool,
    snapshot_results: &mut SnapshotResults,
) {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    let properties_static = if multiple_properties {
        re_sdk_types::archetypes::SeriesLines::new()
            .with_widths([4.0, 8.0])
            .with_colors([
                re_sdk_types::components::Color::from_rgb(255, 0, 255),
                re_sdk_types::components::Color::from_rgb(0, 255, 0),
            ])
            .with_names(["static_0", "static_1"])
    } else {
        re_sdk_types::archetypes::SeriesLines::new()
            .with_widths([4.0])
            .with_colors([re_sdk_types::components::Color::from_rgb(255, 0, 255)])
            .with_names(["static"])
    };
    test_context.log_entity("entity_static_props", |builder| {
        builder.with_archetype_auto_row(TimePoint::STATIC, &properties_static)
    });

    for step in 0..32 {
        let timepoint = TimePoint::from([(timeline, step)]);

        let properties = if multiple_properties {
            re_sdk_types::archetypes::SeriesLines::new()
                .with_colors([color_gradient0(step), color_gradient1(step)])
                .with_widths([(32.0 - step as f32) * 0.5, step as f32 * 0.5])
                // Only the first set of name will be shown, but should be handled gracefully.
                .with_names([format!("dynamic_{step}_0"), format!("dynamic_{step}_1")])
        } else {
            re_sdk_types::archetypes::SeriesLines::new()
                .with_colors([color_gradient0(step)])
                .with_widths([(32.0 - step as f32) * 0.5])
                .with_names([format!("dynamic_{step}")])
        };

        let (scalars_static, scalars_dynamic) = scalars_for_properties_test(step, multiple_scalars);
        test_context.log_entity("entity_static_props", |builder| {
            builder.with_archetype_auto_row(timepoint.clone(), &scalars_static)
        });
        test_context.log_entity("entity_dynamic_props", |builder| {
            builder
                .with_archetype_auto_row(timepoint.clone(), &properties)
                .with_archetype_auto_row(timepoint, &scalars_dynamic)
        });
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    let mut name = "line_properties".to_owned();
    if multiple_properties {
        name += "_multiple_properties";
    }
    if multiple_scalars {
        name += "_two_series_per_entity";
    }
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        &name,
        egui::vec2(300.0, 300.0),
        None,
    ));
}

/// Test the per series visibility setting
#[test]
fn test_per_series_visibility() {
    let mut snapshot_results = SnapshotResults::new();
    for (name, visibility) in [
        ("per_series_visibility_show_second_only", vec![false, true]),
        ("per_series_visibility_splat_false", vec![false]),
        ("per_series_visibility_splat_true", vec![true]),
    ] {
        let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

        let timeline = Timeline::log_tick();

        test_context.log_entity("plots", |builder| {
            builder.with_archetype_auto_row(
                TimePoint::STATIC,
                &re_sdk_types::archetypes::SeriesLines::new().with_visible_series(visibility),
            )
        });

        for step in 0..32 {
            let timepoint = TimePoint::from([(timeline, step)]);
            let (scalars, _) = scalars_for_properties_test(step, true);
            test_context.log_entity("plots", |builder| {
                builder.with_archetype_auto_row(timepoint.clone(), &scalars)
            });
        }

        test_context.set_active_timeline(*timeline.name());

        let view_id = setup_blueprint(&mut test_context);
        snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
            view_id,
            name,
            egui::vec2(300.0, 300.0),
            None,
        ));
    }
}

const MARKER_LIST: [re_sdk_types::components::MarkerShape; 10] = [
    re_sdk_types::components::MarkerShape::Circle,
    re_sdk_types::components::MarkerShape::Diamond,
    re_sdk_types::components::MarkerShape::Square,
    re_sdk_types::components::MarkerShape::Cross,
    re_sdk_types::components::MarkerShape::Plus,
    re_sdk_types::components::MarkerShape::Up,
    re_sdk_types::components::MarkerShape::Down,
    re_sdk_types::components::MarkerShape::Left,
    re_sdk_types::components::MarkerShape::Right,
    re_sdk_types::components::MarkerShape::Asterisk,
];

#[test]
fn test_point_properties() {
    let mut snapshot_results = SnapshotResults::new();
    for multiple_properties in [false, true] {
        let multiple_scalars = true;
        test_point_properties_impl(multiple_properties, multiple_scalars, &mut snapshot_results);
    }
}

#[expect(clippy::fn_params_excessive_bools)] // private function 🤷‍♂️
fn test_point_properties_impl(
    multiple_properties: bool,
    multiple_scalars: bool,
    snapshot_results: &mut SnapshotResults,
) {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    let static_props = if multiple_properties {
        re_sdk_types::archetypes::SeriesPoints::new()
            .with_marker_sizes([4.0, 8.0])
            .with_markers([
                re_sdk_types::components::MarkerShape::Cross,
                re_sdk_types::components::MarkerShape::Plus,
            ])
            .with_colors([
                re_sdk_types::components::Color::from_rgb(255, 0, 255),
                re_sdk_types::components::Color::from_rgb(0, 255, 0),
            ])
            .with_names(["static_0", "static_1"])
    } else {
        re_sdk_types::archetypes::SeriesPoints::new()
            .with_marker_sizes([4.0])
            .with_markers([re_sdk_types::components::MarkerShape::Cross])
            .with_colors([re_sdk_types::components::Color::from_rgb(255, 0, 255)])
            .with_names(["static"])
    };

    test_context.log_entity("entity_static_props", |builder| {
        builder.with_archetype_auto_row(TimePoint::STATIC, &static_props)
    });

    for step in 0..32 {
        let timepoint = TimePoint::from([(timeline, step)]);

        let properties = if multiple_properties {
            re_sdk_types::archetypes::SeriesPoints::new()
                .with_colors([color_gradient0(step), color_gradient1(step)])
                .with_marker_sizes([(32.0 - step as f32) * 0.5, step as f32 * 0.5])
                .with_markers([
                    MARKER_LIST[step as usize % MARKER_LIST.len()],
                    MARKER_LIST[(step + 1) as usize % MARKER_LIST.len()],
                ])
                .with_names([format!("dynamic_{step}_0"), format!("dynamic_{step}_1")])
        } else {
            re_sdk_types::archetypes::SeriesPoints::new()
                .with_colors([color_gradient0(step)])
                .with_marker_sizes([(32.0 - step as f32) * 0.5])
                .with_markers([MARKER_LIST[step as usize % MARKER_LIST.len()]])
                .with_names([format!("dynamic_{step}")])
        };

        let (scalars_static, scalars_dynamic) = scalars_for_properties_test(step, multiple_scalars);
        test_context.log_entity("entity_static_props", |builder| {
            builder.with_archetype_auto_row(timepoint.clone(), &scalars_static)
        });
        test_context.log_entity("entity_dynamic_props", |builder| {
            builder
                .with_archetype_auto_row(timepoint.clone(), &properties)
                .with_archetype_auto_row(timepoint, &scalars_dynamic)
        });
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    let mut name = "point_properties".to_owned();
    if multiple_properties {
        name += "_multiple_properties";
    }
    if multiple_scalars {
        name += "_two_series_per_entity";
    }
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        &name,
        egui::vec2(300.0, 300.0),
        None,
    ));
}

/// Renders three parallel sine waves that each embed a different non-finite
/// "gap" value (`NaN`, `+inf`, `-inf`) with varying gap density.
///
/// The three series are vertically offset so each is independently visible in the snapshot.
/// Every series is 64 points split into four quarters of the same density pattern:
/// - Q1: all valid — continuous baseline
/// - Q2: `[gap, valid, gap, valid, …]` — 1 gap between each valid point
/// - Q3: `[gap, gap, valid, …]` — 2 gap stride
/// - Q4: `[gap, gap, gap, gap, valid, …]` — 4 gap stride
///
/// This exercises three things at once: NaN's role as a line-break sentinel, aggregation's
/// non-aggregatable handling of non-finite values, and that ±inf values don't hijack the
/// auto-computed y-range and flatten the finite data.
#[test]
fn test_non_finite_islands() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();
    let timeline = Timeline::log_tick();

    let num_points: i64 = 64;
    let quarter = num_points / 4;

    let series = [
        ("plots/nan", f64::NAN, 0.0),
        ("plots/pos_inf", f64::INFINITY, 2.5),
        ("plots/neg_inf", f64::NEG_INFINITY, -2.5),
    ];

    for (entity, gap_value, offset) in series {
        test_context.log_entity(entity, |builder| {
            builder.with_archetype_auto_row(
                TimePoint::STATIC,
                &re_sdk_types::archetypes::SeriesLines::new().with_widths([3.0]),
            )
        });
        for i in 0..num_points {
            let timepoint = TimePoint::from([(timeline, i)]);
            let sine = (i as f64 / 10.0).sin() * 0.5 + offset;

            let value = if i < quarter {
                sine
            } else if i < quarter * 2 {
                let local = (i - quarter) % 2;
                if local == 0 { gap_value } else { sine }
            } else if i < quarter * 3 {
                let local = (i - quarter * 2) % 3;
                if local < 2 { gap_value } else { sine }
            } else {
                let local = (i - quarter * 3) % 5;
                if local < 4 { gap_value } else { sine }
            };

            test_context.log_entity(entity, |builder| {
                builder.with_archetype_auto_row(
                    timepoint,
                    &re_sdk_types::archetypes::Scalars::single(value),
                )
            });
        }
    }

    test_context.set_active_timeline(*timeline.name());

    // Move the legend to the top right corner to avoid covering any of the data.
    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new_with_root_wildcard(TimeSeriesView::identifier());
        ViewProperty::from_archetype_for_view::<PlotLegend>(ctx, view.id).save_blueprint_component(
            ctx,
            &PlotLegend::descriptor_corner(),
            &[Corner2D::RightTop],
        );
        blueprint.add_view_at_root(view)
    });

    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "non_finite_islands",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

#[test]
fn test_line_series_always_show_markers() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();
    let timeline = Timeline::log_tick();

    test_context.log_entity("plots/line", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_sdk_types::archetypes::SeriesLines::new(),
        )
    });
    test_context.log_entity("plots/measurement", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_sdk_types::archetypes::Measurements::update_fields().with_widths([8.0]),
        )
    });

    for (time, value) in [(0, 0.0), (5, 0.4), (10, 1.0), (15, 0.6), (20, 0.0)] {
        test_context.log_entity("plots/line", |builder| {
            builder.with_archetype_auto_row(
                [(timeline, time)],
                &re_sdk_types::archetypes::Scalars::single(value),
            )
        });
        test_context.log_entity("plots/measurement", |builder| {
            builder.with_archetype_auto_row(
                [(timeline, time)],
                &re_sdk_types::archetypes::Measurements::new([value - 1.5]),
            )
        });
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new_with_root_wildcard(TimeSeriesView::identifier());
        ViewProperty::from_archetype_for_view::<
            re_sdk_types::blueprint::archetypes::PlotInteraction,
        >(ctx, view.id)
        .save_blueprint_component(
            ctx,
            &re_sdk_types::blueprint::archetypes::PlotInteraction::descriptor_points_display(),
            &[re_sdk_types::blueprint::components::PointsDisplay::Always],
        );
        blueprint.add_view_at_root(view)
    });

    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "series_lines_always_show_markers",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

#[test]
fn test_series_lines_single_logged_point() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();
    let timeline = Timeline::log_tick();

    test_context.log_entity("plots/line", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_sdk_types::archetypes::SeriesLines::new().with_widths([8.0]),
        )
    });
    test_context.log_entity("plots/line", |builder| {
        builder.with_archetype_auto_row(
            [(timeline, 10)],
            &re_sdk_types::archetypes::Scalars::single(1.0),
        )
    });

    test_context.set_active_timeline(*timeline.name());

    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new_with_root_wildcard(TimeSeriesView::identifier());

        ViewProperty::from_archetype_for_view::<re_sdk_types::blueprint::archetypes::TimeAxis>(
            ctx, view.id,
        )
        .save_blueprint_component(
            ctx,
            &re_sdk_types::blueprint::archetypes::TimeAxis::descriptor_view_range(),
            &re_sdk_types::encodings::TimeRange {
                start: re_sdk_types::encodings::TimeRangeBoundary::Absolute(0.into()),
                end: re_sdk_types::encodings::TimeRangeBoundary::Absolute(20.into()),
            },
        );

        blueprint.add_view_at_root(view)
    });

    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "series_lines_single_logged_point",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

/// Series containing only `±inf` values (no finite data).
///
/// The viewer must not crash and should fall back to a sane y-range.
#[test]
fn test_all_inf_values() {
    let mut snapshot_results = SnapshotResults::new();
    for (name, inf_value) in [
        ("all_pos_inf", f64::INFINITY),
        ("all_neg_inf", f64::NEG_INFINITY),
    ] {
        let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();
        let timeline = Timeline::log_tick();

        for i in 0..8 {
            let timepoint = TimePoint::from([(timeline, i)]);
            test_context.log_entity("plots/all_inf", |builder| {
                builder.with_archetype_auto_row(
                    timepoint,
                    &re_sdk_types::archetypes::Scalars::single(inf_value),
                )
            });
        }

        test_context.set_active_timeline(*timeline.name());

        let view_id = setup_blueprint(&mut test_context);
        snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
            view_id,
            name,
            egui::vec2(300.0, 300.0),
            None,
        ));
    }
}

/// Pins the default [`re_sdk_types::components::AggregationPolicy`] on a plot dense enough
/// for aggregation to kick in.
///
/// The old default, `MinMax`, emitted both extremes of every window and so drew a vertical
/// line per pixel, which read as a jagged band rather than a line. The default is now
/// `MinMaxAverage`, which emits one point per window.
///
/// A lone spike is logged so the snapshot also pins what that does to an outlier: the window
/// holding it plots the midpoint of its two extremes, so the spike is damped but still stands
/// clearly above the signal. Averaging every point in the window instead would nearly erase
/// it, which is why the default is not `Average`. The scalar axis still fits the logged spike.
#[test]
fn test_default_aggregation_on_dense_series() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    // Far more points than the plot is wide, so aggregation runs.
    let num_points = 4096_i64;
    // A single outlier, early enough to fall inside the default visible time range.
    let outlier_step = 256;
    for step in 0..num_points {
        let value = if step == outlier_step {
            3.0
        } else {
            (step as f64 / 50.0).sin() + 0.2 * (step as f64 / 3.0).sin()
        };
        test_context.log_entity("dense", |builder| {
            builder.with_archetype_auto_row(
                TimePoint::from([(timeline, step)]),
                &re_sdk_types::archetypes::Scalars::single(value),
            )
        });
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "default_aggregation_on_dense_series",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

fn setup_blueprint(test_context: &mut TestContext) -> ViewId {
    test_context.setup_viewport_blueprint(|_ctx, blueprint| {
        blueprint.add_view_at_root(ViewBlueprint::new_with_root_wildcard(
            TimeSeriesView::identifier(),
        ))
    })
}

/// Entity paths with special characters (like colons) should display unescaped in the UI.
#[test]
fn test_special_characters_in_entity_path() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    for i in 0..32 {
        let timepoint = TimePoint::from([(timeline, i)]);
        test_context.log_entity("test::data", |builder| {
            builder.with_archetype_auto_row(
                timepoint,
                &re_sdk_types::archetypes::Scalars::single((i as f64 / 5.0).sin()),
            )
        });
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "special_characters_in_entity_path",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

/// Scalars logged with a `Float32` datatype under the native `Scalars:scalars` descriptor must be plotted just like `Float64`.
#[test]
fn test_float32_native_scalars() {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    test_context.log_entity("plots/point", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_sdk_types::archetypes::SeriesPoints::new()
                .with_markers([re_sdk_types::components::MarkerShape::Circle]),
        )
    });

    for i in 0..32 {
        for entity_path in ["plots/line", "plots/point"] {
            test_context.log_entity(entity_path, |builder| {
                builder.with_serialized_batch(
                    RowId::new(),
                    [(timeline, i)],
                    SerializedComponentBatch {
                        descriptor: re_sdk_types::archetypes::Scalars::descriptor_scalars(),
                        array: Arc::new(Float32Array::from(vec![(i as f32 / 5.0).sin()])),
                    },
                )
            });
        }
    }

    test_context.set_active_timeline(*timeline.name());

    let view_id = setup_blueprint(&mut test_context);
    let mut snapshot_results = SnapshotResults::new();
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "float32_native_scalars",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

#[test]
fn test_bootstrapped_secondaries() {
    let mut snapshot_results = SnapshotResults::new();
    for partial_range in [false, true] {
        test_bootstrapped_secondaries_impl(partial_range, &mut snapshot_results);
    }
}

fn test_bootstrapped_secondaries_impl(partial_range: bool, snapshot_results: &mut SnapshotResults) {
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    fn with_scalar(builder: ChunkBuilder, value: i64) -> ChunkBuilder {
        builder.with_archetype_auto_row(
            TimePoint::from([(Timeline::log_tick(), value)]),
            &re_sdk_types::archetypes::Scalars::new([value as f64]),
        )
    }

    test_context.log_entity("scalars", |builder| {
        let mut builder = builder
            .with_archetype_auto_row(
                TimePoint::from([(Timeline::log_tick(), 0)]),
                &re_sdk_types::archetypes::SeriesLines::new()
                    .with_widths([5.0])
                    .with_colors([re_sdk_types::components::Color::from_rgb(0, 255, 255)])
                    .with_names(["muh_scalars_from_0"]),
            )
            .with_archetype_auto_row(
                TimePoint::from([(Timeline::log_tick(), 45)]),
                &re_sdk_types::archetypes::SeriesLines::new()
                    .with_widths([5.0])
                    .with_colors([re_sdk_types::components::Color::from_rgb(255, 0, 255)])
                    .with_names(["muh_scalars_from_45"]),
            );
        for i in 0..10 {
            builder = with_scalar(builder, i * 10);
        }
        builder
    });

    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new_with_root_wildcard(TimeSeriesView::identifier());

        if partial_range {
            let override_path =
                ViewContents::base_override_path_for_entity(view.id, &EntityPath::from("scalars"));
            ctx.save_blueprint_archetype(
                override_path.clone(),
                &re_sdk_types::blueprint::archetypes::VisibleTimeRanges::new([
                    re_sdk_types::blueprint::components::VisibleTimeRange(
                        re_sdk_types::encodings::VisibleTimeRange {
                            timeline: "log_tick".into(),
                            range: re_sdk_types::encodings::TimeRange {
                                start: re_sdk_types::encodings::TimeRangeBoundary::Absolute(
                                    70.into(),
                                ),
                                end: re_sdk_types::encodings::TimeRangeBoundary::Infinite,
                            },
                        },
                    ),
                ]),
            );
        }

        blueprint.add_view_at_root(view)
    });

    test_context.set_active_timeline(*Timeline::log_tick().name());

    let name = if partial_range {
        "bootstrapped_secondaries_partial"
    } else {
        "bootstrapped_secondaries_full"
    };
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        name,
        egui::vec2(300.0, 300.0),
        None,
    ));
}

#[test]
fn temporal_anchor_between_sequence_steps() {
    let mut snapshot_results = SnapshotResults::new();
    let mut test_context = TestContext::new_with_view_class::<TimeSeriesView>();

    let timeline = Timeline::log_tick();

    let chunks = &mut time_series_chunks(timeline);

    // Add the first two ticks so the initial snapshot has a visible segment before the
    // anchored cursor.
    test_context.add_chunks(chunks.take(2));
    test_context.set_active_timeline(*timeline.name());

    // Pin the cursor at 100 — like a `#when` URL anchor would.
    test_context.set_time(TimeInt::new_temporal(100));

    let view_id = setup_blueprint(&mut test_context);
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "time_series_temporal_anchor_between_steps_first_chunk",
        egui::vec2(300.0, 300.0),
        None,
    ));

    // Add the rest
    test_context.add_chunks(chunks);
    snapshot_results.add(test_context.run_view_ui_and_save_snapshot(
        view_id,
        "time_series_temporal_anchor_between_steps_rest",
        egui::vec2(300.0, 300.0),
        None,
    ));
}

fn time_series_chunks(timeline: Timeline) -> impl Iterator<Item = Chunk> {
    (0_i64..=200).step_by(10).map(move |tick| {
        Chunk::builder("scalars")
            .with_archetype_auto_row(
                [(timeline, tick)],
                &re_sdk_types::archetypes::Scalars::single((tick as f64 / 30.0).sin()),
            )
            .build()
            .expect("failed to build chunk")
    })
}
