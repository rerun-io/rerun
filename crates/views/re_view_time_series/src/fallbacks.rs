use re_sdk_types::archetypes::{Measurements, Scalars};
use re_sdk_types::blueprint::archetypes::{PlotLegend, ScalarAxis, TimeAxis};
use re_sdk_types::encodings::TimeRange;
use re_sdk_types::{
    archetypes::{SeriesLines, SeriesPoints},
    encodings::TimeRangeBoundary,
};
use re_viewer_context::{MappingSource, ViewStateExt as _};

use crate::view_class::{TimeSeriesViewState, add_margin_to_range, make_range_sane};

/// Register fallback providers for TimeSeriesView-related components and view properties.
pub fn register_fallbacks(system_registry: &mut re_viewer_context::ViewSystemRegistrator<'_>) {
    for component in [
        SeriesLines::descriptor_names().component,
        SeriesPoints::descriptor_names().component,
        Measurements::descriptor_names().component,
    ] {
        system_registry.register_array_fallback_provider::<re_sdk_types::components::Name, _>(
            component,
            |ctx| {
                // If no instruction_id, fall back to entity name (e.g., for UI queries)
                let (Ok(state), Some(instruction_id)) = (
                    ctx.view_state().downcast_ref::<TimeSeriesViewState>(),
                    ctx.instruction_id,
                ) else {
                    return vec![
                        ctx.target_entity_path
                            .last()
                            .map(|part| part.ui_string().into())
                            .unwrap_or_default(),
                    ];
                };

                let Some(fallback_name) = state.default_series_name_formats.get(&instruction_id)
                else {
                    return vec![
                        ctx.target_entity_path
                            .last()
                            .map(|part| part.ui_string().into())
                            .unwrap_or_default(),
                    ];
                };

                let num_series = ctx
                    .instruction_id
                    .and_then(|id| state.num_time_series_last_frame_per_instruction.get(&id))
                    .map_or(1, |set| set.len());

                let mut series_names = Vec::new();

                if num_series == 1 {
                    series_names.push(fallback_name.clone().into());
                } else {
                    // Repeating a name never makes sense, so we fill up the remaining names with made up ones instead.
                    // Selectors that return a `ListArray` end with `[]`. In those cases we inject the series number.
                    let fallback_name = fallback_name.strip_suffix("[]").unwrap_or(fallback_name);

                    series_names.extend(
                        (series_names.len()..num_series)
                            .map(|i| format!("{fallback_name}[{i}]").into()),
                    );
                }

                series_names
            },
        );
    }

    // Each color column is paired with the value column of the visualizer that reads it,
    // so that two visualizers on the same entity get different auto-colors.
    for (color_component, value_component) in [
        (
            SeriesLines::descriptor_colors().component,
            Scalars::descriptor_scalars().component,
        ),
        (
            SeriesPoints::descriptor_colors().component,
            Scalars::descriptor_scalars().component,
        ),
        (
            Measurements::descriptor_colors().component,
            Measurements::descriptor_values().component,
        ),
    ] {
        system_registry.register_array_fallback_provider::<re_sdk_types::components::Color, _>(
            color_component,
            move |ctx| {
                let state = ctx.view_state().downcast_ref::<TimeSeriesViewState>();
                let Ok(state) = state else {
                    return vec![re_viewer_context::auto_color_for_entity_path(
                        ctx.target_entity_path,
                    )];
                };

                let num_series = ctx
                    .instruction_id
                    .and_then(|id| state.num_time_series_last_frame_per_instruction.get(&id))
                    .map_or(1, |set| set.len());

                // There can be several visualizer instructions on the same entity
                // and for the same component so we additionally look at the
                // `(source_component, selector)` or `(column, selector)` pair.
                let source = ctx.instruction_id.and_then(|id| {
                    let data_result = ctx
                        .view_ctx
                        .query_result
                        .tree
                        .lookup_result_by_visualizer_instruction(id)?;
                    let instruction = data_result
                        .visualizer_instructions
                        .iter()
                        .find(|instr| instr.id == id)?;
                    instruction
                        .component_mappings
                        .get(&value_component)?
                        .single_source()
                });
                let source_selector = source
                    .and_then(MappingSource::as_component)
                    .map(|source| (source.component, source.selector.as_str()));
                let column_selector = source
                    .and_then(MappingSource::as_column)
                    .map(|source| (source.column.as_str(), source.selector.as_str()));

                (0..num_series)
                    .map(|i| {
                        let hash = if let Some(column_selector) = column_selector {
                            re_log_types::hash::Hash64::hash((
                                ctx.target_entity_path,
                                "column",
                                column_selector,
                                i,
                            ))
                        } else {
                            re_log_types::hash::Hash64::hash((
                                ctx.target_entity_path,
                                source_selector,
                                i,
                            ))
                        }
                        .hash64();
                        re_sdk_types::components::Color::auto_from_hash(hash)
                    })
                    .collect()
            },
        );
    }

    system_registry.register_fallback_provider(ScalarAxis::descriptor_range().component, |ctx| {
        ctx.view_state()
            .as_any()
            .downcast_ref::<TimeSeriesViewState>()
            .map(|s| {
                let range = make_range_sane(
                    s.scalar_range
                        .unwrap_or(re_sdk_types::components::Range1D::EMPTY),
                );
                add_margin_to_range(range, 0.05)
            })
            .unwrap_or_default()
    });

    system_registry.register_fallback_provider::<re_sdk_types::components::Visible>(
        PlotLegend::descriptor_visible().component,
        |_ctx| true.into(),
    );

    system_registry.register_fallback_provider(
        TimeAxis::descriptor_view_range().component,
        |ctx| -> re_sdk_types::blueprint::components::TimeRange {
            let timeline = ctx.viewer_ctx().time_ctrl.timeline();

            let recording_range = timeline
                .and_then(|timeline| ctx.viewer_ctx().recording().time_range_for(timeline.name()));

            let data_range = ctx
                .view_state()
                .as_any()
                .downcast_ref::<TimeSeriesViewState>()
                .map(|s| s.full_data_time_range)
                .filter(|range| !range.is_empty());

            // It is worth noting that the range of just the plot data (`data_range`)
            // may be smaller full range of ALL recording data (`recording_range`).

            if let Some(timeline) = timeline
                && let Some(data_range) = data_range
                && let Some(range) =
                    re_view::cursor_centered_default_range(timeline.typ(), data_range.abs_length())
            {
                return range.into();
            }

            // View the entire data_range:

            if let Some(data_range) = data_range
                && let Some(recording_range) = recording_range
            {
                TimeRange {
                    start: if data_range.min == recording_range.min {
                        TimeRangeBoundary::Infinite
                    } else {
                        TimeRangeBoundary::Absolute(data_range.min.into())
                    },

                    end: if data_range.max == recording_range.max {
                        TimeRangeBoundary::Infinite
                    } else {
                        TimeRangeBoundary::Absolute(data_range.max.into())
                    },
                }
            } else {
                TimeRange::EVERYTHING
            }
            .into()
        },
    );
}
