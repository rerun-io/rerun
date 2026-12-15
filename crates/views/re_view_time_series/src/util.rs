use std::num::NonZeroU64;

use nohash_hasher::IntMap;
use re_log_types::AbsoluteTimeRange;
use re_log_types::external::arrow;
use re_sdk_types::ComponentIdentifier;
use re_sdk_types::blueprint::archetypes::TimeAxis;
use re_sdk_types::blueprint::components::{LinkAxis, VisualizerInstructionId};
use re_sdk_types::components::{AggregationPolicy, Range1D};
use re_view::ComponentCastRule;
use re_viewer_context::external::re_entity_db::InstancePath;
use re_viewer_context::{ViewContext, ViewQuery, ViewerContext};
use re_viewport_blueprint::{ViewProperty, ViewPropertyQueryError};

use crate::aggregation::{AverageAggregator, MinMaxAggregator};
use crate::{PlotPoint, PlotPointAttrs, PlotSeries, PlotSeriesKind};

pub fn series_supported_encodings() -> impl IntoIterator<Item = arrow::datatypes::DataType> {
    [
        arrow::datatypes::DataType::Float32,
        arrow::datatypes::DataType::Float64,
        arrow::datatypes::DataType::Int8,
        arrow::datatypes::DataType::Int16,
        arrow::datatypes::DataType::Int32,
        arrow::datatypes::DataType::Int64,
        arrow::datatypes::DataType::UInt8,
        arrow::datatypes::DataType::UInt16,
        arrow::datatypes::DataType::UInt32,
        arrow::datatypes::DataType::UInt64,
        arrow::datatypes::DataType::Boolean,
    ]
}

/// Cast rules that canonicalize each of `components` to `Float64`.
///
/// The series visualizers accept any of [`series_supported_encodings`] but read values as `f64`,
/// so every chunk must be cast, including chunks that reach the query without a remapping.
pub fn float64_cast_rules(
    components: impl IntoIterator<Item = ComponentIdentifier>,
) -> IntMap<ComponentIdentifier, ComponentCastRule> {
    let cast_to_float64 = ComponentCastRule::Fixed(&arrow::datatypes::DataType::Float64);
    components
        .into_iter()
        .map(|component| (component, cast_to_float64))
        .collect()
}

/// The overlap of an entity's query range with the range we have data on the entity for in the store.
pub fn data_result_time_range(
    ctx: &ViewerContext<'_>,
    data_result: &re_viewer_context::DataResult,
    timeline: re_log_types::TimelineName,
) -> AbsoluteTimeRange {
    let query_range = match data_result.query_range() {
        re_viewer_context::QueryRange::TimeRange(time_range) => {
            re_view::resolve_visible_time_range(ctx, time_range)
        }

        re_viewer_context::QueryRange::LatestAt => {
            // Latest-at doesn't make sense for time series and should also never happen.
            re_log::debug_warn_once!(
                "Unexpected LatestAt query for time series data result at path {:?}",
                data_result.entity_path
            );
            AbsoluteTimeRange::EVERYTHING
        }
    };

    let data_range = ctx
        .recording()
        .storage_engine()
        .store()
        .entity_time_range(&timeline, &data_result.entity_path);

    query_range
        .intersection(data_range.unwrap_or(AbsoluteTimeRange::EMPTY))
        .unwrap_or(AbsoluteTimeRange::EMPTY)
}

/// The range we should be using for queries in time series visualizers.
///
/// This cuts the configured time range with what the view is looking at right now.
pub fn determine_query_range(
    ctx: &ViewContext<'_>,
    configured_time_range: AbsoluteTimeRange,
) -> Result<AbsoluteTimeRange, ViewPropertyQueryError> {
    Ok(view_time_range(ctx)?
        .intersection(configured_time_range)
        .unwrap_or(AbsoluteTimeRange::EMPTY))
}

/// The time range the view is looking at right now.
pub fn view_time_range(ctx: &ViewContext<'_>) -> Result<AbsoluteTimeRange, ViewPropertyQueryError> {
    let current_time = ctx
        .viewer_ctx
        .time_ctrl
        .time_int()
        .unwrap_or(re_log_types::TimeInt::ZERO);

    let time_axis = ViewProperty::from_archetype::<TimeAxis>(ctx);

    let link_x_axis =
        time_axis.component_or_fallback::<LinkAxis>(ctx, TimeAxis::descriptor_link().component)?;

    let time_range_property = match link_x_axis {
        LinkAxis::Independent => &time_axis,
        LinkAxis::LinkToGlobal => &ViewProperty::from_archetype_for_view::<TimeAxis>(
            ctx.viewer_ctx,
            re_viewer_context::GLOBAL_VIEW_ID,
        ),
    };

    let view_time_range = time_range_property
        .component_or_fallback::<re_sdk_types::blueprint::components::TimeRange>(
            ctx,
            re_sdk_types::blueprint::archetypes::TimeAxis::descriptor_view_range().component,
        )?;

    Ok(AbsoluteTimeRange::from_relative_time_range(
        &view_time_range,
        current_time,
    ))
}

/// Everything about one series that a run of points inherits.
///
/// A series may be split into several [`PlotSeries`] runs, each of which is built from this.
pub struct SeriesProperties {
    pub instance_path: InstancePath,
    pub label: String,

    /// Unit of the values, e.g. `"Pa"`, shown in the legend and in tooltips.
    pub unit: Option<String>,

    pub visible: bool,

    /// Whether this series has any non-zero variance, and therefore an error band.
    ///
    /// Known from the variance column, so runs never have to look for it point by point.
    pub has_variances: bool,

    pub visualizer_instruction_id: VisualizerInstructionId,
}

// We have a bunch of raw points, and now we need to group them into individual series.
// A series is a continuous run of points with identical attributes: each time
// we notice a change in attributes, we need a new series.
//
// The value range of each series covers all `points`. Aggregated values never leave the range
// of the values they come from, so it covers the aggregated points too.
pub fn points_to_series(
    run: SeriesProperties,
    bucket_width: NonZeroU64,
    points: Vec<PlotPoint>,
    store: &re_chunk_store::ChunkStore,
    query: &ViewQuery<'_>,
    aggregator: AggregationPolicy,
    all_series: &mut Vec<PlotSeries>,
) {
    re_tracing::profile_function!(&run.instance_path.to_string());

    if points.is_empty() {
        // No values being present is not an error, maybe data comes in later!
        return;
    }

    let value_range = finite_value_range(&points);

    let (aggregation_factor, points) = apply_aggregation(aggregator, bucket_width, points, query);
    let min_time = store
        .entity_min_time(&query.timeline, &run.instance_path.entity_path)
        .map_or_else(
            || points.first().map_or(0, |p| p.time),
            |time| time.as_i64(),
        );

    add_series_runs(
        run,
        points,
        value_range,
        aggregator,
        aggregation_factor,
        min_time,
        all_series,
    );
}

/// Apply the given aggregation to the provided points.
///
/// `bucket_width`: the width of each timeline-anchored aggregation bucket, in time units.
pub fn apply_aggregation(
    aggregator: AggregationPolicy,
    bucket_width: NonZeroU64,
    points: Vec<PlotPoint>,
    query: &ViewQuery<'_>,
) -> (f64, Vec<PlotPoint>) {
    // So it can be displayed in the UI by the ViewClass.
    let num_points_before = points.len() as f64;

    // If the user logged multiples scalars per time stamp, we should aggregate them,
    // no matter what the aggregation duration (=zoom level) is.
    let multiple_values_per_time_stamp = || points.array_windows().any(|[a, b]| a.time == b.time);

    let should_aggregate = aggregator != AggregationPolicy::Off
        && (2 <= bucket_width.get() || multiple_values_per_time_stamp());

    let points = if should_aggregate {
        re_tracing::profile_scope!("aggregate", aggregator.to_string());

        match aggregator {
            AggregationPolicy::Off => points,
            AggregationPolicy::Average => AverageAggregator::aggregate(bucket_width, &points),
            AggregationPolicy::Min => MinMaxAggregator::Min.aggregate(bucket_width, &points),
            AggregationPolicy::Max => MinMaxAggregator::Max.aggregate(bucket_width, &points),
            AggregationPolicy::MinMax => MinMaxAggregator::MinMax.aggregate(bucket_width, &points),
            AggregationPolicy::MinMaxAverage => {
                MinMaxAggregator::MinMaxAverage.aggregate(bucket_width, &points)
            }
        }
    } else {
        points
    };

    let num_points_after = points.len() as f64;
    let actual_aggregation_factor = num_points_before / num_points_after;

    re_log::trace!(
        id = %query.view_id,
        ?aggregator,
        bucket_width,
        num_points_before,
        num_points_after,
        actual_aggregation_factor,
    );

    (actual_aggregation_factor, points)
}

/// The smallest width on the ladder 1, 2, 3, 4, 6, 8, 12, 16, 24, … that covers `aggregation_duration`.
///
/// The width is quantized so that it stays exactly constant while panning: `time_per_pixel` is
/// derived from the plot transform and jitters in its last bits from frame to frame, and far from
/// the timeline origin even a tiny change in width moves every bucket boundary.
///
/// Rounding up keeps each bucket at least one pixel wide, so `MinMax`-style aggregators don't
/// zig-zag within a pixel; the ladder keeps the coarsening below 1.5x.
pub fn aggregation_bucket_width(aggregation_duration: f64) -> NonZeroU64 {
    if aggregation_duration.is_nan() || aggregation_duration < 2.0 {
        return NonZeroU64::MIN;
    }
    let exponent = aggregation_duration.log2().ceil().min(61.0) as u32;
    let power_of_two = 1_u64 << exponent;
    let three_quarters = 3 * (power_of_two / 4);
    let bucket_width = if aggregation_duration <= three_quarters as f64 {
        three_quarters
    } else {
        power_of_two
    };
    NonZeroU64::new(bucket_width).unwrap_or(NonZeroU64::MIN)
}

/// Extends `range` to whole buckets of `bucket_width`, plus one more bucket on each side.
///
/// The buckets at the edges of the view are then complete, so their aggregated values don't
/// change as the view scrolls. The line that crosses a view edge ends at the bucket just outside
/// the view, which the extra bucket keeps complete as well.
///
/// Only extend the range of the view, before cutting it with a configured time range. The data
/// past the end of a configured time range must stay hidden.
pub fn extend_to_whole_buckets(
    range: AbsoluteTimeRange,
    bucket_width: NonZeroU64,
) -> AbsoluteTimeRange {
    if bucket_width == NonZeroU64::MIN {
        return range;
    }
    let width = i64::try_from(bucket_width.get()).unwrap_or(i64::MAX);
    let first_bucket = range.min().as_i64().div_euclid(width).saturating_sub(1);
    let last_bucket = range.max().as_i64().div_euclid(width).saturating_add(1);
    AbsoluteTimeRange::new(
        first_bucket.saturating_mul(width),
        last_bucket
            .saturating_add(1)
            .saturating_mul(width)
            .saturating_sub(1),
    )
}

/// The range of the finite values of the `points`.
fn finite_value_range(points: &[PlotPoint]) -> Option<Range1D> {
    let (min, max) = points
        .iter()
        .map(|p| p.value)
        .filter(|value| value.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), value| {
            (min.min(value), max.max(value))
        });
    (min <= max).then(|| Range1D::new(min, max))
}

#[inline(never)] // Better callstacks on crashes
fn add_series_runs(
    run: SeriesProperties,
    points: Vec<PlotPoint>,
    value_range: Option<Range1D>,
    aggregator: AggregationPolicy,
    aggregation_factor: f64,
    min_time: i64,
    all_series: &mut Vec<PlotSeries>,
) {
    re_tracing::profile_function!();

    let SeriesProperties {
        instance_path,
        label,
        unit,
        visible,
        has_variances,
        visualizer_instruction_id,
    } = run;

    let num_points = points.len();

    // Series without a band carry no variances at all.
    let push = |series: &mut PlotSeries, time: i64, value: f64, variance: f32| {
        series.points.push((time, value));
        if has_variances {
            series.variances.push(variance);
        }
    };

    let new_series = |attrs: &PlotPointAttrs, capacity: usize| PlotSeries {
        instance_path: instance_path.clone(),
        visible,
        label: label.clone(),
        color: attrs.color,
        radius_ui: attrs.radius_ui,
        kind: attrs.kind,
        points: Vec::with_capacity(capacity),
        value_range,
        aggregator,
        first_point_is_continuity_bridge: false,
        aggregation_factor,
        min_time,
        visualizer_instruction_id,
        variances: Vec::new(),
        unit: unit.clone(),
    };

    let mut attrs = points[0].attrs.clone();
    let mut series: PlotSeries = new_series(&attrs, num_points);

    for (i, p) in points.into_iter().enumerate() {
        if p.attrs == attrs {
            // Same attributes, just add to the current series.
            push(&mut series, p.time, p.value, p.variance);
        } else {
            // Attributes changed since last point, break up the current run into a
            // its own series, and start the next one.

            let variance = p.variance;
            attrs = p.attrs;
            let prev_series = std::mem::replace(&mut series, new_series(&attrs, num_points - i));

            let cur_continuous = matches!(
                attrs.kind,
                PlotSeriesKind::Continuous | PlotSeriesKind::Stepped(_)
            );
            let prev_continuous = matches!(
                prev_series.kind,
                PlotSeriesKind::Continuous | PlotSeriesKind::Stepped(_)
            );

            #[expect(clippy::unwrap_used)] // prev_series.points can't be empty here
            let prev_point = *prev_series.points.last().unwrap();
            let prev_variance = prev_series.variances.last().copied().unwrap_or(0.0);
            all_series.push(prev_series);

            // If the previous point was continuous and the current point is continuous
            // too, then we want the 2 segments to appear continuous even though they
            // are actually split from a data standpoint.
            if cur_continuous && prev_continuous {
                series.first_point_is_continuity_bridge = true;
                push(&mut series, prev_point.0, prev_point.1, prev_variance);
            }

            // Add the point that triggered the split to the new segment.
            push(&mut series, p.time, p.value, variance);
        }
    }

    if !series.points.is_empty() {
        all_series.push(series);
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use re_log_types::{AbsoluteTimeRange, TimeInt};

    use super::{aggregation_bucket_width, extend_to_whole_buckets, finite_value_range};
    use crate::aggregation::{AverageAggregator, MinMaxAggregator};
    use crate::{PlotPoint, PlotPointAttrs, PlotSeriesKind};

    /// One point at each time in `0..len`, with values that jump up and down.
    /// Neighboring buckets of any width get different values.
    fn noisy_points(len: i64) -> Vec<PlotPoint> {
        (0..len)
            .map(|time| PlotPoint {
                time,
                value: ((time * 7919) % 13) as f64,
                variance: 0.0,
                attrs: PlotPointAttrs {
                    color: egui::Color32::WHITE,
                    radius_ui: 1.0,
                    kind: PlotSeriesKind::Continuous,
                },
            })
            .collect()
    }

    /// Noisy data is aggregated with every aggregator.
    /// The value range of the logged points must cover the aggregated points.
    #[test]
    fn value_range_covers_aggregated_values() {
        let bucket_width = NonZeroU64::new(4).expect("non-zero");
        let raw = noisy_points(60);
        let value_range = finite_value_range(&raw).expect("finite values");

        for aggregated in [
            AverageAggregator::aggregate(bucket_width, &raw),
            MinMaxAggregator::Min.aggregate(bucket_width, &raw),
            MinMaxAggregator::Max.aggregate(bucket_width, &raw),
            MinMaxAggregator::MinMax.aggregate(bucket_width, &raw),
            MinMaxAggregator::MinMaxAverage.aggregate(bucket_width, &raw),
        ] {
            for p in aggregated {
                assert!(
                    value_range.start() <= p.value && p.value <= value_range.end(),
                    "{} at {} is outside {value_range:?}",
                    p.value,
                    p.time
                );
            }
        }
    }

    /// A view of fixed width scrolls over noisy data one time unit at a time.
    /// Each position queries the view extended to whole buckets, plus one point on each side.
    /// The aggregated points in the view, and the point just outside each edge, must not change.
    /// The query must stay within two buckets of the view.
    /// Querying only the view must change them for some positions.
    #[test]
    fn scrolling_keeps_edge_buckets_stable() {
        let bucket_width = NonZeroU64::new(8).expect("non-zero");
        let points = noisy_points(200);
        let all = AverageAggregator::aggregate(bucket_width, &points);
        let width = i64::try_from(bucket_width.get()).expect("small width");

        // The points in `view`, plus the nearest point on each side of it.
        let shown = |points: &[PlotPoint], view: AbsoluteTimeRange| -> Vec<(i64, f64)> {
            let (min, max) = (view.min().as_i64(), view.max().as_i64());
            let num_before = points.partition_point(|p| p.time < min);
            let num_until_max = points.partition_point(|p| p.time <= max);
            let start = num_before.checked_sub(1).map_or(min, |i| points[i].time);
            let end = points.get(num_until_max).map_or(max, |p| p.time);
            let shown_times = AbsoluteTimeRange::new(start, end);
            points
                .iter()
                .filter(|p| shown_times.contains(TimeInt::new_temporal(p.time)))
                .map(|p| (p.time, p.value))
                .collect()
        };
        let aggregate_query = |query: AbsoluteTimeRange| {
            let first = query.min().as_i64() as usize - 1;
            let last = query.max().as_i64() as usize + 1;
            AverageAggregator::aggregate(bucket_width, &points[first..=last])
        };

        let mut num_unstable_without_extension = 0;
        for view_start in 20..100 {
            let view = AbsoluteTimeRange::new(view_start, view_start + 39);
            let query = extend_to_whole_buckets(view, bucket_width);
            assert!(
                view.min().as_i64() - 2 * width < query.min().as_i64()
                    && query.max().as_i64() < view.max().as_i64() + 2 * width,
                "view starting at {view_start} queries {query:?}"
            );

            let result = aggregate_query(query);
            assert_eq!(
                shown(&result, view),
                shown(&all, view),
                "view starting at {view_start}"
            );

            if shown(&aggregate_query(view), view) != shown(&all, view) {
                num_unstable_without_extension += 1;
            }
        }
        assert!(num_unstable_without_extension > 0);
    }

    #[test]
    fn bucket_width_ladder() {
        let cases = [
            (f64::NAN, 1),
            (0.5, 1),
            (1.9, 1),
            (2.0, 2),
            (2.5, 3),
            (3.0, 3),
            (3.1, 4),
            (5.0, 6),
            (7.4, 8),
            (9.0, 12),
            (1e30, 1 << 61),
        ];
        for (duration, expected) in cases {
            assert_eq!(
                aggregation_bucket_width(duration).get(),
                expected,
                "{duration}"
            );
        }
    }
}
