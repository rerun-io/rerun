use std::num::NonZeroU64;

use ahash::HashMap;
use egui::{NumExt as _, Vec2, Vec2b, emath::fast_midpoint};
use egui_plot::{ItemId, Plot, PlotPoint};
use itertools::{Either, Itertools as _, chain};
use nohash_hasher::{IntMap, IntSet};
use re_chunk_store::TimeType;
use re_format::time::next_grid_tick_magnitude_nanos;
use re_log_types::external::arrow::datatypes::DataType;
use re_log_types::{AbsoluteTimeRange, EntityPath};
use re_sdk_types::archetypes::{Measurements, Scalars, SeriesLines, SeriesPoints};
use re_sdk_types::blueprint::archetypes::{
    PlotBackground, PlotInteraction, PlotLegend, ScalarAxis, TimeAxis,
};
use re_sdk_types::blueprint::components::{
    Corner2D, Enabled, LinkAxis, LockRangeDuringZoom, PointsDisplay, TooltipMode,
    VisualizerInstructionId,
};
use re_sdk_types::components::{Color, Range1D, Visible};
use re_sdk_types::encodings::TimeRange;
use re_sdk_types::{ComponentBatch as _, ComponentIdentifier, View as _, ViewClassIdentifier};
use re_ui::{Help, MouseButtonText, ShortcutText, UiExt as _, list_item};
use re_view::controls::{MOVE_TIME_CURSOR_BUTTON, SELECTION_RECT_ZOOM_BUTTON};
use re_view::view_property_ui;
use re_viewer_context::{
    BlueprintContext as _, ComponentMatch, DataResultInteractionAddress, DragAndDropFeedback,
    DragAndDropPayload, IdentifiedViewSystem as _, IndicatedEntities, PerVisualizerType,
    QueryRange, RecommendedMappings, RecommendedView, RecommendedVisualizers,
    SingleRequiredComponentMatch, SourceComponent, SystemExecutionOutput, ViewClass,
    ViewClassExt as _, ViewClassRegistryError, ViewContext, ViewQuery, ViewSpawnHeuristics,
    ViewState, ViewStateExt as _, ViewSystemExecutionError, ViewSystemIdentifier, ViewerContext,
    VisualizableReason, VisualizerComponentSource, default_view_entity_drop,
};
use re_viewport_blueprint::ViewProperty;
use smallvec::SmallVec;
use vec1::Vec1;

use crate::line_visualizer_system::{SeriesLinesOutput, SeriesLinesSystem};
use crate::measurements_visualizer_system::{MeasurementsSeriesOutput, MeasurementsSeriesSystem};
use crate::naming::{SeriesInfo, SeriesNamesContext};
use crate::point_visualizer_system::{SeriesPointsOutput, SeriesPointsSystem};
use crate::util::{aggregation_bucket_width, data_result_time_range};
use crate::{MAX_NUM_NON_INDICATED_RECOMMENDED_VISUALIZERS_PER_ENTITY, PlotSeriesKind};

// ---

#[derive(Clone, re_byte_size::SizeBytes)]
pub struct TimeSeriesViewState {
    /// The range of the scalar values currently on screen.
    ///
    /// None if no values are on screen right now.
    pub scalar_range: Option<Range1D>,

    /// The combined query range of all entities in this view.
    ///
    /// Only entities that are currently _visible_ are considered,
    /// but for these the entire data range in the store is calculated
    /// (not just what we're currently zoomed in on).
    pub full_data_time_range: AbsoluteTimeRange,

    /// We offset the time values of the plot so that unix timestamps don't run out of precision.
    ///
    /// Other parts of the system, such as query clamping, need to be aware of that offset in order
    /// to work properly.
    pub time_offset: i64,

    /// Cached disambiguated names for visualizers, used when no label is provided.
    pub default_series_name_formats: HashMap<VisualizerInstructionId, String>,

    /// The number of time series rendered by each visualizer instruction last frame.
    ///
    /// We track plot item ids here because the number of "series" passed to egui can actually be much higher
    /// since every color change, every discontinuity, etc. creates a new series, sharing the same item id.
    pub num_time_series_last_frame_per_instruction:
        HashMap<VisualizerInstructionId, IntSet<ItemId>>,

    /// The plot transform from the previous frame, used by visualizers to map
    /// data-space points to screen-space for `re_renderer` primitives.
    ///
    /// `None` on the first frame (before `plot.show()` has run).
    // `egui_plot::PlotTransform` doesn't impl `SizeBytes`; it's POD with no heap.
    #[size_bytes(ignore)]
    pub plot_transform: Option<egui_plot::PlotTransform>,

    /// The width of the aggregation buckets, in time units.
    ///
    /// Computed from the plot's transform after each frame and used by visualizers
    /// on the next frame to determine aggregation levels.
    /// This avoids relying on `egui_plot::PlotMemory` keyed by view id, which breaks
    /// when the same blueprint view is shown multiple times.
    pub aggregation_bucket_width: NonZeroU64,

    /// Whether line-series data point markers are always displayed.
    pub always_show_line_data_markers: bool,
}

impl Default for TimeSeriesViewState {
    fn default() -> Self {
        Self {
            scalar_range: None,
            full_data_time_range: AbsoluteTimeRange::EMPTY,
            time_offset: 0,
            default_series_name_formats: Default::default(),
            num_time_series_last_frame_per_instruction: Default::default(),
            plot_transform: None,
            aggregation_bucket_width: NonZeroU64::MIN,
            always_show_line_data_markers: false,
        }
    }
}

impl ViewState for TimeSeriesViewState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn heap_size_bytes(&self) -> u64 {
        re_byte_size::SizeBytes::heap_size_bytes(self)
    }
}

#[derive(Default)]
pub struct TimeSeriesView;

type ViewType = re_sdk_types::blueprint::views::TimeSeriesView;

impl ViewClass for TimeSeriesView {
    fn identifier() -> ViewClassIdentifier {
        ViewType::identifier()
    }

    fn display_name(&self) -> &'static str {
        "Time series"
    }

    fn icon(&self) -> &'static re_ui::Icon {
        &re_ui::icons::VIEW_TIMESERIES
    }

    fn help(&self, os: egui::os::OperatingSystem) -> Help {
        let egui::InputOptions {
            zoom_modifier,
            horizontal_scroll_modifier,
            vertical_scroll_modifier,
            ..
        } = egui::InputOptions::default(); // This is OK, since we don't allow the user to change these modifiers.

        Help::new("Time series view")
            .docs_link("https://rerun.com/docs/reference/types/views/time_series_view")
            .control("Pan", "drag")
            .control(
                "Horizontal pan",
                ShortcutText::modifiers_and(os, horizontal_scroll_modifier, "scroll"),
            )
            .control(
                "Zoom",
                ShortcutText::modifiers_and(os, zoom_modifier, "scroll"),
            )
            .control(
                "Zoom X-axis",
                ShortcutText::modifiers_and(
                    os,
                    zoom_modifier | horizontal_scroll_modifier,
                    "scroll",
                ),
            )
            .control(
                "Zoom Y-axis",
                ShortcutText::modifiers_and(os, zoom_modifier | vertical_scroll_modifier, "scroll"),
            )
            .control(
                "Zoom to selection",
                MouseButtonText::drag(SELECTION_RECT_ZOOM_BUTTON),
            )
            .control(
                "Move time cursor",
                MouseButtonText::click(MOVE_TIME_CURSOR_BUTTON),
            )
            .control("Reset view", "double-click")
            .control_separator()
            .control("Hide/show series", "click legend")
            .control(
                "Hide/show other series",
                ShortcutText::modifiers_and(os, egui::Modifiers::ALT, "click legend"),
            )
    }

    fn on_register(
        &self,
        system_registry: &mut re_viewer_context::ViewSystemRegistrator<'_>,
    ) -> Result<(), ViewClassRegistryError> {
        crate::fallbacks::register_fallbacks(system_registry);

        system_registry.register_visualizer::<SeriesLinesSystem>()?;
        system_registry.register_visualizer::<SeriesPointsSystem>()?;
        system_registry.register_visualizer::<MeasurementsSeriesSystem>()?;
        Ok(())
    }

    fn new_state(&self) -> Box<dyn ViewState> {
        Box::<TimeSeriesViewState>::default()
    }

    fn preferred_tile_aspect_ratio(&self, _state: &dyn ViewState) -> Option<f32> {
        None
    }

    fn layout_priority(&self) -> re_viewer_context::ViewClassLayoutPriority {
        re_viewer_context::ViewClassLayoutPriority::Low
    }

    fn supports_visible_time_range(&self) -> bool {
        true
    }

    fn default_query_range(&self, _view_state: &dyn ViewState) -> QueryRange {
        QueryRange::TimeRange(TimeRange::EVERYTHING)
    }

    fn selection_ui<'a>(
        &'a self,
        _view_ctx: &re_viewer_context::ViewContext<'_>,
    ) -> re_viewer_context::ViewSelectionUi<'a> {
        re_viewer_context::ViewSelectionUi {
            visualizers: Some(time_series_visualizers_section(_view_ctx)),
            blueprint_properties: Some(Box::new(move |ui, ctx| {
                list_item::list_item_scope(ui, "time_series_selection_ui", |ui| {
                    view_property_ui::<PlotBackground>(ctx, ui);
                    view_property_ui::<PlotLegend>(ctx, ui);
                    view_property_ui::<PlotInteraction>(ctx, ui);

                    let link_x_axis = ViewProperty::from_archetype::<TimeAxis>(ctx)
                        .component_or_fallback::<LinkAxis>(
                            ctx,
                            TimeAxis::descriptor_link().component,
                        )?;

                    match link_x_axis {
                        LinkAxis::Independent => {
                            view_property_ui::<TimeAxis>(ctx, ui);
                        }
                        LinkAxis::LinkToGlobal => {
                            re_view::view_property_ui_with_redirect::<TimeAxis>(
                                ctx,
                                ui,
                                TimeAxis::descriptor_view_range().component,
                                re_viewer_context::GLOBAL_VIEW_ID,
                            );
                        }
                    }

                    view_property_ui::<ScalarAxis>(ctx, ui);

                    Ok::<(), ViewSystemExecutionError>(())
                })
                .inner?;

                Ok(())
            })),
            ..Default::default()
        }
    }

    fn spawn_heuristics(
        &self,
        ctx: &ViewerContext<'_>,
        spawn_context: re_viewer_context::ViewSpawnContext,
    ) -> ViewSpawnHeuristics {
        re_tracing::profile_function!();

        let entities = ctx
            .iter_visualizable_entities_for_view_class(Self::identifier())
            .flat_map(|(_, visualizable)| {
                visualizable
                    .iter()
                    .filter(|(_, reason)| should_auto_spawn_time_series(reason))
                    .map(|(entity_path, _)| entity_path)
            });

        ViewSpawnHeuristics::new_with_order_preserved(
            entities
                .filter(|entity_path| {
                    spawn_context == re_viewer_context::ViewSpawnContext::Explicit
                        || !entity_path.is_property()
                })
                .unique()
                .map(|entity_path| RecommendedView::new_single_entity(entity_path.clone())),
        )
    }

    /// Auto picked visualizers for an entity if there was not explicit selection.
    fn recommended_visualizers_for_entity(
        &self,
        entity_path: &EntityPath,
        visualizers_with_reason: &[(ViewSystemIdentifier, &VisualizableReason)],
        indicated_entities_per_visualizer: &PerVisualizerType<&IndicatedEntities>,
    ) -> RecommendedVisualizers {
        let available_visualizers: HashMap<ViewSystemIdentifier, &VisualizableReason> =
            visualizers_with_reason
                .iter()
                .map(|(visualizer, reason)| (*visualizer, *reason))
                .collect();

        let mut recommended = RecommendedVisualizers::empty();
        for (visualizer, reason) in visualizers_with_reason {
            // Non-indicated entities fall back to line visualizers below.
            if indicated_entities_per_visualizer
                .get(visualizer)
                .is_some_and(|entities| entities.contains(entity_path))
            {
                let mappings = Vec1::try_from_vec(reason.heuristic_mappings().cloned().collect())
                    .or_else(|_| {
                        Vec1::try_from_vec(
                            all_scalar_mappings(reason)
                                .map(|(component, source)| {
                                    RecommendedMappings::new(component, source)
                                })
                                .collect(),
                        )
                    });
                if let Ok(mappings) = mappings {
                    recommended.insert(*visualizer, mappings, true);
                }
            }
        }

        // If there were no other visualizers, but the SeriesLineSystem is available, use it.
        if recommended.all_recommendations().is_empty()
            && let Some(series_line_visualizable_reason) =
                available_visualizers.get(&SeriesLinesSystem::identifier())
        {
            let mut mappings_with_auto_spawn: Vec<RecommendedMappings> =
                all_scalar_mappings(series_line_visualizable_reason)
                    .map(|(component, source)| RecommendedMappings::new(component, source))
                    .collect();

            // Not all automatic recommendations should be spawned by default, since that can lead to
            // a huge number of visualizers being spawned for a single entity.
            let recommendation_only = if mappings_with_auto_spawn.len()
                > MAX_NUM_NON_INDICATED_RECOMMENDED_VISUALIZERS_PER_ENTITY
            {
                mappings_with_auto_spawn
                    .split_off(MAX_NUM_NON_INDICATED_RECOMMENDED_VISUALIZERS_PER_ENTITY)
            } else {
                Vec::new()
            };

            // First add mappings with auto spawn since they should show up higher in the list.
            if let Ok(mappings) = Vec1::try_from_vec(mappings_with_auto_spawn) {
                recommended.insert(SeriesLinesSystem::identifier(), mappings, true);
            }
            if let Ok(mappings) = Vec1::try_from_vec(recommendation_only) {
                recommended.insert(SeriesLinesSystem::identifier(), mappings, false);
            }
        }

        recommended
    }

    /// Prefer semantic and heuristic mappings for dropped components, falling back to scalar lines.
    fn handle_drop(
        &self,
        ctx: &ViewContext<'_>,
        payload: &DragAndDropPayload,
        released: bool,
    ) -> DragAndDropFeedback {
        match payload {
            DragAndDropPayload::Entities { entities } => {
                default_view_entity_drop(ctx, entities, released, |_| None)
            }

            DragAndDropPayload::Components { component_paths } => {
                match re_view::handle_component_drop(
                    ctx.viewer_ctx,
                    ctx.view_id,
                    component_paths,
                    released,
                    &[
                        (
                            SeriesLinesSystem::identifier(),
                            Scalars::descriptor_scalars().component,
                        ),
                        (
                            MeasurementsSeriesSystem::identifier(),
                            Measurements::descriptor_values().component,
                        ),
                    ],
                ) {
                    re_view::ComponentDropResult::Accept => DragAndDropFeedback::Accept,
                    re_view::ComponentDropResult::CompatibleButAlreadyVisualized => {
                        DragAndDropFeedback::Reject(Some("Already visualized"))
                    }
                    re_view::ComponentDropResult::Incompatible => {
                        DragAndDropFeedback::Reject(Some("Not a scalar component"))
                    }
                }
            }

            DragAndDropPayload::Contents { .. } | DragAndDropPayload::Invalid => {
                DragAndDropFeedback::Ignore
            }
        }
    }

    fn ui(
        &self,
        ctx: &ViewerContext<'_>,
        _missing_chunk_reporter: &re_viewer_context::MissingChunkReporter,
        ui: &mut egui::Ui,
        state: &mut dyn ViewState,
        query: &ViewQuery<'_>,
        mut system_output: SystemExecutionOutput,
    ) -> Result<re_viewer_context::ViewClassUiOutput, ViewSystemExecutionError> {
        re_tracing::profile_function!();

        let state = state.downcast_mut::<TimeSeriesViewState>()?;

        // Drain draw data from visualizer outputs (accessing field directly to avoid
        // borrow conflict with view_systems which is borrowed via all_plot_series).
        let re_renderer_draw_data: Vec<_> = system_output.drain_draw_data().collect();

        let line_series = system_output
            .visualizer_data_or_default::<SeriesLinesOutput>(SeriesLinesSystem::identifier())?;
        let point_series = system_output
            .visualizer_data_or_default::<SeriesPointsOutput>(SeriesPointsSystem::identifier())?;
        let measurements_series = system_output
            .visualizer_data_or_default::<MeasurementsSeriesOutput>(
                MeasurementsSeriesSystem::identifier(),
            )?;

        let all_plot_series: Vec<_> = chain!(
            &line_series.all_series,
            &point_series.all_series,
            &measurements_series.all_series
        )
        .collect();

        state.num_time_series_last_frame_per_instruction.clear();

        let view_query_result = ctx.lookup_query_result(query.view_id);

        let mut series_names = SeriesNamesContext::default();

        {
            re_tracing::profile_scope!("iterate all_plot_series");

            for series in &all_plot_series {
                let instruction_id = series.visualizer_instruction_id;

                if let Some(data_result) = view_query_result
                    .tree
                    .lookup_result_by_visualizer_instruction(instruction_id)
                    && let Some(instruction) = data_result
                        .visualizer_instructions
                        .iter()
                        .find(|instr| instr.id == instruction_id)
                {
                    // Each visualizer maps into its own value component; look up the one this
                    // instruction actually keys its mapping on.
                    let value_component =
                        if instruction.visualizer_type == MeasurementsSeriesSystem::identifier() {
                            Measurements::descriptor_values().component
                        } else {
                            Scalars::descriptor_scalars().component
                        };

                    let entity_path = data_result.entity_path.clone();
                    let info = match instruction
                        .component_mappings
                        .get(&value_component)
                        .and_then(re_viewer_context::VisualizerComponentSource::single_source)
                    {
                        Some(re_viewer_context::MappingSource::Component(
                            re_viewer_context::SourceComponent {
                                component,
                                selector,
                            },
                        )) => SeriesInfo::new(entity_path, *component, selector, value_component),
                        Some(re_viewer_context::MappingSource::Column(
                            re_viewer_context::SourceColumn { column, selector },
                        )) => SeriesInfo::column(entity_path, column, selector),
                        None => SeriesInfo::new(entity_path, value_component, "", value_component),
                    };
                    series_names.insert(instruction_id, info);
                }

                state
                    .num_time_series_last_frame_per_instruction
                    .entry(instruction_id)
                    .or_default()
                    .insert(series.id());
            }
        }

        // Compute disambiguated names after all series are collected
        state.default_series_name_formats = series_names.dissambiguated_names();

        // Note that a several plot items can point to the same entity path and in some cases even to the same instance path!
        // (e.g. when plotting both lines & points with the same entity/instance path)
        let plot_item_id_to_data_result_address: HashMap<ItemId, DataResultInteractionAddress> =
            all_plot_series
                .iter()
                .map(|series| {
                    (
                        series.id(),
                        DataResultInteractionAddress {
                            view_id: query.view_id,
                            instance_path: series.instance_path.clone(),
                            visualizer: Some(series.visualizer_instruction_id),
                        },
                    )
                })
                .collect();

        let current_time = ctx.time_ctrl.time_i64();
        let Some(timeline) = ctx.time_ctrl.timeline() else {
            return Ok(Default::default());
        };
        let time_type = timeline.typ();

        let timeline_name = timeline.name().to_string();

        // Get the minimum time/X value for the entire plot…
        let min_time = all_plot_series
            .iter()
            .map(|line| line.min_time)
            .min()
            .unwrap_or(0);

        // …then use that as an offset to avoid nasty precision issues with
        // large times (nanos since epoch does not fit into a f64).
        let time_offset = match timeline.typ() {
            TimeType::Sequence => min_time,
            TimeType::TimestampNs | TimeType::DurationNs => {
                // In order to make the tick-marks on the time axis fall on whole days, hours, minutes etc,
                // we need to round to a whole day:
                round_nanos_to_start_of_day(min_time)
            }
        };
        state.time_offset = time_offset;

        let recording = ctx.recording();

        let timeline_range = recording
            .time_range_for(timeline.name())
            .unwrap_or(AbsoluteTimeRange::EVERYTHING);

        {
            // Get the full time range of data in the store for all visible entity paths.
            // This queries the store directly rather than looking at loaded data,
            // so it works even before any chunks are loaded.
            state.full_data_time_range = AbsoluteTimeRange::EMPTY;

            for data_result in view_query_result.tree.iter_data_results() {
                if data_result.tree_prefix_only || !data_result.is_visible() {
                    continue;
                }
                state.full_data_time_range = state
                    .full_data_time_range
                    .union(data_result_time_range(ctx, data_result, query.timeline));
            }
        }

        let view_id = query.view_id;

        let (always_show_line_data_markers, tooltip_mode) = {
            let view_ctx = self.view_context(ctx, view_id, state, query.space_origin);
            let plot_interaction = ViewProperty::from_archetype::<PlotInteraction>(&view_ctx);

            let always_show_line_data_markers =
                plot_interaction.component_or_fallback::<PointsDisplay>(
                    &view_ctx,
                    PlotInteraction::descriptor_points_display().component,
                )? == PointsDisplay::Always;

            let tooltip_mode = plot_interaction.component_or_fallback::<TooltipMode>(
                &view_ctx,
                PlotInteraction::descriptor_tooltip_mode().component,
            )?;

            (always_show_line_data_markers, tooltip_mode)
        };
        state.always_show_line_data_markers = always_show_line_data_markers;

        let view_ctx = self.view_context(ctx, view_id, state, query.space_origin);
        let background = ViewProperty::from_archetype::<PlotBackground>(&view_ctx);
        let background_color = background.component_or_fallback::<Color>(
            &view_ctx,
            PlotBackground::descriptor_color().component,
        )?;
        let show_grid = background.component_or_fallback::<Enabled>(
            &view_ctx,
            PlotBackground::descriptor_show_grid().component,
        )?;

        let plot_legend = ViewProperty::from_archetype::<PlotLegend>(&view_ctx);
        let legend_visible = plot_legend.component_or_fallback::<Visible>(
            &view_ctx,
            PlotLegend::descriptor_visible().component,
        )?;
        let legend_corner = plot_legend.component_or_fallback::<Corner2D>(
            &view_ctx,
            PlotLegend::descriptor_corner().component,
        )?;

        let time_axis = ViewProperty::from_archetype::<TimeAxis>(&view_ctx);

        let view_current_time = re_sdk_types::encodings::TimeInt(
            current_time
                .unwrap_or_default()
                .at_least(timeline_range.min.as_i64()),
        );

        let (time_range_property, view_time_range) = re_view::time_axis_view_range(&view_ctx)?;

        let resolve_time_range =
            |view_time_range: &re_sdk_types::blueprint::components::TimeRange| {
                let range = re_view::resolve_time_axis_range(
                    view_time_range,
                    timeline_range,
                    view_current_time,
                );

                // Into plot space, where `f64` coordinates still have enough precision.
                make_range_sane(Range1D::new(
                    range.min.as_i64().saturating_sub(time_offset) as f64,
                    range.max.as_i64().saturating_sub(time_offset) as f64,
                ))
            };

        let x_range = resolve_time_range(&view_time_range);

        let scalar_axis = ViewProperty::from_archetype::<ScalarAxis>(&view_ctx);
        let y_range = scalar_axis.component_or_fallback::<Range1D>(
            &view_ctx,
            ScalarAxis::descriptor_range().component,
        )?;
        let y_range = make_range_sane(y_range);

        let zoom_lock = Vec2b::new(
            **time_axis.component_or_fallback::<LockRangeDuringZoom>(
                &view_ctx,
                TimeAxis::descriptor_zoom_lock().component,
            )?,
            **scalar_axis.component_or_fallback::<LockRangeDuringZoom>(
                &view_ctx,
                ScalarAxis::descriptor_zoom_lock().component,
            )?,
        );

        // TODO(#5075): Boxed-zoom should be fixed to accommodate the locked range.
        let timestamp_format = ctx.app_options().timestamp_format;

        let min_axis_thickness = ui.tokens().small_icon_size.y;

        let legend_id = ui.make_persistent_id("plot_legend");
        let legend_hovered = ui
            .ctx()
            .read_response(re_plot::legend::legend_frame_id(legend_id))
            .is_some_and(|r| r.contains_pointer());

        ui.scope(|ui| {
            // Use timeline_name as part of id, so that egui stores different pan/zoom for different timelines.
            // Derived from `ui.scope_id()` so it's unique per UI location (i.e. works when the same view is shown multiple times).
            let plot_id_src = ("plot", &timeline_name);
            let plot_id = ui.make_persistent_id(plot_id_src);

            ui.style_mut().visuals.extreme_bg_color = background_color.into();
            let tokens = re_ui::design_tokens_of_visuals(ui.visuals());

            let mut plot = Plot::new(plot_id_src)
                .id(plot_id)
                .show_grid(**show_grid)
                .grid_color(tokens.plot_grid_color)
                .grid_fade(tokens.plot_grid_fade)
                .auto_bounds(false)
                .allow_zoom(!zoom_lock)
                .allow_scroll(!legend_hovered)
                .custom_x_axes(vec![
                    egui_plot::AxisHints::new_x()
                        .min_thickness(min_axis_thickness)
                        .formatter(move |time, _| {
                            re_log_types::TimeCell::new(
                                time_type,
                                (time.value as i64).saturating_add(time_offset),
                            )
                            .format_compact(timestamp_format)
                        }),
                ])
                .custom_y_axes(vec![
                    egui_plot::AxisHints::new_y()
                        .min_thickness(min_axis_thickness)
                        .formatter(|mark, _| re_plot::format_axis_tick(mark.value, mark.step_size)),
                ])
                // Suppress egui_plot's built-in tooltip so we can render our own.
                .show_x(false)
                .show_y(false);

            // Sharing the same cursor is always nice:
            plot = plot.link_cursor(egui::Id::unique(timeline.name()), [true; 2]);

            // Legend is rendered separately after plot.show() using our LegendWidget.

            match timeline.typ() {
                TimeType::Sequence => {}
                TimeType::DurationNs | TimeType::TimestampNs => {
                    let canvas_size = ui.available_size();
                    plot =
                        plot.x_grid_spacer(move |spacer| nanos_grid_spacer(canvas_size, &spacer));
                }
            }

            let mut plot_double_clicked = false;
            let mut new_view_time_range = None;
            let egui_plot::PlotResponse {
                inner: (),
                response,
                transform,
                hovered_plot_item: _,
            } = plot.show(ui, |plot_ui| {
                if plot_ui.response().secondary_clicked()
                    && let Some(pointer) = plot_ui.pointer_coordinate()
                {
                    let time = re_log_types::TimeReal::from(pointer.x as i64 + time_offset);

                    new_view_time_range =
                        re_view::set_time_cursor(ctx, current_time, Some(&view_time_range.0), time);
                }

                plot_double_clicked = plot_ui.response().double_clicked();

                // Let the user pick x and y ranges from the blueprint:
                plot_ui.set_plot_bounds_y(y_range);
                plot_ui.set_plot_bounds_x(x_range);
            });

            // Merge per-series finite ranges from visible series (used as the
            // fallback for `ScalarAxis::descriptor_range()`).
            state.scalar_range = None;
            for series in &all_plot_series {
                if !series.visible {
                    continue;
                }
                let Some(series_range) = series.value_range else {
                    continue;
                };
                if let Some(range) = state.scalar_range.as_mut() {
                    if series_range.start() < range.start() {
                        *range.start_mut() = series_range.start();
                    }
                    if series_range.end() > range.end() {
                        *range.end_mut() = series_range.end();
                    }
                } else {
                    state.scalar_range = Some(series_range);
                }
            }

            // Store the transform for next frame's visualizers to use.
            // They drew this frame with the old one, so if it changed we need another frame.
            let transform_changed = state.plot_transform.is_none_or(|prev| {
                prev.frame() != transform.frame() || prev.bounds() != transform.bounds()
            });
            if transform_changed {
                ui.request_repaint();
            }
            state.plot_transform = Some(transform);

            // Update the bucket width from the plot transform for use by visualizers next frame.
            {
                let points_per_time = transform.dpos_dvalue_x();
                let pixels_per_time = ui.ctx().pixels_per_point() as f64 * points_per_time;
                let time_per_pixel = 1.0 / pixels_per_time.max(f64::EPSILON);

                // MinMax does zig-zag between min and max, which causes a very jagged look.
                // It can be mitigated by lowering the aggregation duration, but that causes
                // a lot more work for the tessellator and renderer.
                let aggregation_duration = time_per_pixel; // aggregate all points covering one physical pixel

                state.aggregation_bucket_width = aggregation_bucket_width(aggregation_duration);
            }

            // Cross-view time-range highlight (e.g. hovered state phase). Only paint
            // StateTimeline-kind highlights on the current timeline that carry a color.
            if let Some(highlight) = ctx.time_ctrl.highlighted_range()
                && highlight.timeline == *timeline.name()
                && highlight.kind == re_viewer_context::TimeRangeHighlightKind::StateTimeline
                && let Some(color) = highlight.color
            {
                paint_time_range_highlight(
                    ui,
                    &response,
                    &transform,
                    time_offset,
                    highlight.range,
                    color,
                );
            }

            // Render re_renderer draw data (already in screen space) via ViewBuilder.
            render_re_renderer_draw_data(
                ctx,
                ui,
                &response,
                query.view_id.render_view_id(),
                re_renderer_draw_data,
            )?;

            // Render the configured tooltip and use its closest series for interaction.
            let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
            let hovered_data_result = (!legend_hovered)
                .then(|| {
                    show_time_series_tooltip(
                        &view_ctx,
                        ui,
                        &response,
                        &transform,
                        &all_plot_series,
                        time_offset,
                        time_type,
                        timestamp_format,
                        &plot_item_id_to_data_result_address,
                        tooltip_mode,
                    )
                })
                .flatten();

            if let Some(hovered) = hovered_data_result.clone().or_else(|| {
                if response.hovered() {
                    Some(re_viewer_context::Item::View(query.view_id))
                } else {
                    None
                }
            }) {
                ctx.handle_select_hover_drag_interactions(&response, hovered, false);
            }

            paint_time_cursor(
                ctx,
                ui,
                &response,
                &transform,
                time_offset,
                current_time,
                &view_time_range,
                &mut new_view_time_range,
            );

            // Can determine whether we're resetting only now since we need to know whether there's a plot item hovered.
            let is_resetting = plot_double_clicked && hovered_data_result.is_none();

            if is_resetting {
                reset_view(ctx, &time_range_property, &scalar_axis);

                ui.request_repaint(); // Make sure we get another frame with the view reset.
            } else {
                let unchanged_bounds = egui_plot::PlotBounds::from_min_max(
                    [x_range.start(), y_range.start()],
                    [x_range.end(), y_range.end()],
                );

                if unchanged_bounds != *transform.bounds() || new_view_time_range.is_some() {
                    if let Some(new_view_time_range) = new_view_time_range
                        .or_else(|| {
                            let new_x_range = transform_axis_range(transform, 0);

                            if new_x_range == x_range {
                                return None;
                            }

                            Some(re_view::recover_relative_boundaries_after_zoom_or_pan(
                                re_view::time_axis_time_from_plot(
                                    new_x_range.start().into(),
                                    time_offset,
                                ),
                                re_view::time_axis_time_from_plot(
                                    new_x_range.end().into(),
                                    time_offset,
                                ),
                                &view_time_range,
                                view_current_time,
                            ))
                        })
                        .map(re_sdk_types::blueprint::components::TimeRange)
                        && view_time_range != new_view_time_range
                    {
                        time_range_property.save_blueprint_component(
                            ctx,
                            &TimeAxis::descriptor_view_range(),
                            &new_view_time_range,
                        );
                        ui.request_repaint(); // Make sure we get another frame with this new range applied.
                    }

                    let new_y_range = transform_axis_range(transform, 1);

                    // Write new y_range if it has changed.
                    if new_y_range != y_range {
                        scalar_axis.save_blueprint_component(
                            ctx,
                            &ScalarAxis::descriptor_range(),
                            &new_y_range,
                        );
                        ui.request_repaint(); // Make sure we get another frame with this new range applied.
                    }
                }
            }

            // Render our legend overlay and sync visibility with blueprint.
            if *legend_visible.0 {
                // Build a map from label → whether any series with that label is globally hovered.
                // Multiple series can share a label (e.g. /spiral[0] and /spiral[1]), so we OR
                // across all of them.
                let prev_hovered_items = ctx.selection_state().hovered_items();
                let mut label_hovered: ahash::HashMap<&str, bool> = ahash::HashMap::default();
                for series in all_plot_series
                    .iter()
                    .filter(|s| !matches!(s.kind, PlotSeriesKind::Clear))
                {
                    let address = plot_item_id_to_data_result_address[&series.id()].clone();
                    let is_hovered = prev_hovered_items
                        .contains_item(&re_viewer_context::Item::DataResult(address.clone()))
                        || prev_hovered_items.contains_item(&re_viewer_context::Item::DataResult(
                            address.as_entity_all(),
                        ));
                    if is_hovered {
                        label_hovered.insert(series.label.as_str(), true);
                    } else {
                        label_hovered.entry(series.label.as_str()).or_insert(false);
                    }
                }

                let legend_widget =
                    re_plot::legend::LegendWidget::new(re_plot::legend::LegendConfig {
                        position: legend_corner.into(),
                        id: legend_id,
                    });

                // Render the legend overlaid on the plot rect.
                let plot_rect = response.rect;
                let mut legend_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(plot_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Min)),
                );

                let legend_output = legend_widget.show_entries(
                    &mut legend_ui,
                    all_plot_series
                        .iter()
                        .filter(|s| !matches!(s.kind, PlotSeriesKind::Clear))
                        .map(|s| re_plot::legend::LegendEntry {
                            id: s.id(),
                            label: match &s.unit {
                                Some(unit) if !s.label.is_empty() => {
                                    let label = &s.label;
                                    format!("{label} [{unit}]")
                                }
                                _ => s.label.clone(),
                            },
                            color: s.color,
                            visible: s.visible,
                            hovered: label_hovered
                                .get(s.label.as_str())
                                .copied()
                                .unwrap_or(false),
                        }),
                );

                // Legend hover → global item hover (only when no plot item is hovered).
                if hovered_data_result.is_none()
                    && let Some(hovered_id) = legend_output.hovered_id
                    && let Some(address) = plot_item_id_to_data_result_address.get(&hovered_id)
                {
                    ctx.selection_state()
                        .set_hovered(re_viewer_context::Item::DataResult(address.clone()));
                }

                let hidden_items = legend_output.hidden_ids;
                update_series_visibility_from_legend(ctx, query, &all_plot_series, &hidden_items);
            }

            Ok::<(), ViewSystemExecutionError>(())
        })
        .inner?;

        Ok(Default::default())
    }
}

fn all_scalar_mappings_for(
    matches: &IntMap<ComponentIdentifier, ComponentMatch>,
) -> Vec<RecommendedMappings> {
    let target = Scalars::descriptor_scalars().component;

    matches
        .iter()
        .sorted_by_key(|(k, _)| **k)
        .flat_map(|(source_component, match_info)| match match_info {
            ComponentMatch::HeuristicMapping { mappings, .. } => {
                Either::Left(std::iter::once(mappings.clone()))
            }
            ComponentMatch::NativeSemantics { .. } => {
                Either::Left(std::iter::once(RecommendedMappings::new(
                    target,
                    VisualizerComponentSource::simple_map(*source_component),
                )))
            }

            ComponentMatch::PhysicalDatatypeOnly {
                field_accessors, ..
            } => {
                if field_accessors.is_empty() {
                    Either::Left(std::iter::once(RecommendedMappings::new(
                        target,
                        VisualizerComponentSource::simple_map(*source_component),
                    )))
                } else {
                    Either::Right(field_accessors.iter().map(|(selector, _datatype)| {
                        RecommendedMappings::new(
                            target,
                            SourceComponent {
                                component: *source_component,
                                selector: selector.to_string(),
                            }
                            .into(),
                        )
                    }))
                }
            }
        })
        .collect()
}

/// Renders the active visualizer pills for the "Visualizers" section in the selection panel.
fn visualizers_section_ui(ui: &mut egui::Ui, ctx: &re_viewer_context::ViewContext<'_>) {
    list_item::list_item_scope(ui, "time_series_visualizers_ui", |ui| {
        re_tracing::profile_function!();
        let query_result = ctx.query_result;

        let handles = query_result.tree.data_results_by_path.values().sorted();
        for handle in handles {
            let Some(node) = query_result.tree.data_results.get(*handle) else {
                continue;
            };
            let pill_margin = egui::Margin::symmetric(8, 6);
            for instruction in &node.data_result.visualizer_instructions {
                if !node.data_result.visible {
                    continue;
                }

                ui.add_space(10.0);

                crate::visualizer_ui::visualizer_ui_element(
                    ui,
                    ctx,
                    node,
                    pill_margin,
                    instruction,
                );
            }
        }
    });
}

/// Returns a priority score for a given Arrow datatype.
/// Lower scores are preferred.
fn scalar_datatype_priority(datatype: &re_log_types::external::arrow::datatypes::DataType) -> u32 {
    match datatype {
        DataType::Float64 => 0,
        DataType::Float32 => 1,
        DataType::Float16 => 2,
        // Note: We can visualize the following datatype but don't recommend them.
        DataType::Int64 => 3,
        DataType::Int32 => 5,
        DataType::Int16 => 7,
        DataType::Int8 => 9,
        DataType::UInt64 => 4,
        DataType::UInt32 => 6,
        DataType::UInt16 => 8,
        DataType::UInt8 => 10,
        DataType::Boolean => 11,
        _ => 100, // Any other type gets lowest priority
    }
}

const RECOMMENDED_DATATYPES: &[DataType] =
    &[DataType::Float64, DataType::Float32, DataType::Float16];

fn should_auto_spawn_time_series(reason: &VisualizableReason) -> bool {
    (has_native_scalar_semantics(reason) && all_scalar_mappings(reason).next().is_some())
        || reason.heuristic_mappings().next().is_some()
}

fn has_native_scalar_semantics(reason: &VisualizableReason) -> bool {
    // This is always going to be `Some`, but nicer than writing `expect`.
    let Some(scalar_type) = Scalars::descriptor_scalars().component_type else {
        return false;
    };

    let VisualizableReason::SingleRequiredComponentMatch(m) = reason else {
        return reason.full_native_match(Scalars::descriptor_scalars().component);
    };

    m.matches.values().any(|match_info| {
        matches!(
            match_info,
            ComponentMatch::NativeSemantics { component_type, .. }
            | ComponentMatch::PhysicalDatatypeOnly { component_type, .. }
                if component_type.as_ref() == Some(&scalar_type)
        )
    })
}

fn all_scalar_mappings(
    reason: &VisualizableReason,
) -> impl Iterator<Item = (ComponentIdentifier, VisualizerComponentSource)> {
    let re_viewer_context::VisualizableReason::SingleRequiredComponentMatch(m) = reason else {
        return Either::Left(std::iter::empty());
    };
    let matches = &m.matches;

    // Every scalar-valued target shares the rerun-native `Scalar` semantic type, so the type check
    // below can use `Scalars.scalars` for any visualizer.
    let target_component = m.target_component;
    let target_component_type = Scalars::descriptor_scalars().component_type;

    // Flatten all (component, selector) pairs into a single comparable list
    // to find the globally best match across all components.
    let candidates = matches.iter().flat_map(|(source_component, match_info)| {
        let is_rerun_native_type = match_info.component_type() == target_component_type.as_ref();

        // If it's not the exact semantic type that we're looking for,
        // but it is a Rerun-builtin semantic type then we don't consider it at all.
        if !is_rerun_native_type
            && match_info
                .component_type()
                .is_some_and(|t| t.is_rerun_type())
        {
            return Either::Left(Either::Right(std::iter::empty()));
        }

        let primary_match_order = match match_info {
            ComponentMatch::HeuristicMapping { .. } => {
                return Either::Left(Either::Right(std::iter::empty()));
            }
            ComponentMatch::NativeSemantics { .. } => {
                i32::from(*source_component != target_component)
            }
            ComponentMatch::PhysicalDatatypeOnly { .. } => {
                if *source_component == target_component {
                    0
                } else {
                    2
                }
            }
        };

        match match_info {
            ComponentMatch::HeuristicMapping { .. } => {
                Either::Left(Either::Right(std::iter::empty()))
            }
            ComponentMatch::NativeSemantics {
                arrow_data_type, ..
            } => Either::Left(Either::Left(std::iter::once((
                primary_match_order,
                is_rerun_native_type,
                scalar_datatype_priority(arrow_data_type),
                *source_component,
                0usize,
                String::new(),
            )))),
            ComponentMatch::PhysicalDatatypeOnly {
                arrow_data_type,
                field_accessors,
                ..
            } => {
                if field_accessors.is_empty() {
                    if is_rerun_native_type || RECOMMENDED_DATATYPES.contains(arrow_data_type) {
                        Either::Left(Either::Left(std::iter::once((
                            primary_match_order,
                            is_rerun_native_type,
                            scalar_datatype_priority(arrow_data_type),
                            *source_component,
                            0usize,
                            String::new(),
                        ))))
                    } else {
                        Either::Left(Either::Right(std::iter::empty()))
                    }
                } else {
                    // Nested field access: selector_index preserves field definition order.
                    Either::Right(field_accessors.iter().enumerate().filter_map(
                        move |(selector_index, (selector, datatype))| {
                            (is_rerun_native_type || RECOMMENDED_DATATYPES.contains(datatype))
                                .then_some((
                                    primary_match_order,
                                    is_rerun_native_type,
                                    scalar_datatype_priority(datatype),
                                    *source_component,
                                    selector_index,
                                    selector.to_string(),
                                ))
                        },
                    ))
                }
            }
        }
    });

    // Priority key (lower = better):
    // 1. primary_match_order (0=exact match, 1=semantic match, 2=physical only)
    // 2. is_rerun_native_type (false < true, prefer custom types)
    // 3. scalar_datatype_priority (Float64=0, Float32=1, etc.)
    // 4. source_component (deterministic component selection)
    // 5. selector_index (field definition order within component)
    Either::Right(
        candidates
            .into_iter()
            .sorted_by_key(
                |(match_order, is_rerun, dt_priority, component, field_order, _)| {
                    (
                        *match_order,
                        *is_rerun,
                        *dt_priority,
                        *component,
                        *field_order,
                    )
                },
            )
            .map(move |(_, _, _, source_component, _, selector)| {
                (
                    target_component,
                    SourceComponent {
                        component: source_component,
                        selector,
                    }
                    .into(),
                )
            }),
    )
}

/// Shows the configured time-series tooltip and returns the closest data result for interaction.
///
/// Returns the hovered data result item for selection/highlighting, or `None` if
/// no data point is close enough.
#[expect(clippy::too_many_arguments)]
fn show_time_series_tooltip(
    ctx: &ViewContext<'_>,
    ui: &egui::Ui,
    response: &egui::Response,
    transform: &egui_plot::PlotTransform,
    all_plot_series: &[&crate::PlotSeries],
    time_offset: i64,
    time_type: TimeType,
    timestamp_format: re_log_types::TimestampFormat,
    plot_item_id_to_data_result_address: &ahash::HashMap<ItemId, DataResultInteractionAddress>,
    tooltip_mode: TooltipMode,
) -> Option<re_viewer_context::Item> {
    match tooltip_mode {
        TooltipMode::Nearest => nearest_data_point_tooltip(
            ctx,
            ui,
            response,
            transform,
            all_plot_series,
            time_offset,
            time_type,
            timestamp_format,
            plot_item_id_to_data_result_address,
        ),
        TooltipMode::All => all_series_tooltip(
            ctx,
            ui,
            response,
            transform,
            all_plot_series,
            time_offset,
            time_type,
            timestamp_format,
            plot_item_id_to_data_result_address,
        ),
    }
}

#[expect(clippy::too_many_arguments)]
fn nearest_data_point_tooltip(
    ctx: &ViewContext<'_>,
    ui: &egui::Ui,
    response: &egui::Response,
    transform: &egui_plot::PlotTransform,
    all_plot_series: &[&crate::PlotSeries],
    time_offset: i64,
    time_type: TimeType,
    timestamp_format: re_log_types::TimestampFormat,
    plot_item_id_to_data_result_address: &ahash::HashMap<ItemId, DataResultInteractionAddress>,
) -> Option<re_viewer_context::Item> {
    let hover_pos = match response.hover_pos() {
        Some(pos) if response.rect.contains(pos) => pos,
        _ => return None,
    };

    // Use a larger radius than the default egui interact_radius (5px) for better UX.
    // This makes it easier to hover data points without needing pixel-perfect precision.
    const TOOLTIP_INTERACT_RADIUS: f32 = 16.0;
    let interact_radius_sq = TOOLTIP_INTERACT_RADIUS.powi(2);

    // Find the closest actual data point across all visible series.
    let hover_value = transform.value_from_position(hover_pos);
    let hover_time = (hover_value.x as i64).saturating_add(time_offset);

    let mut closest: Option<(f32, usize)> = None; // (dist_sq, series_index)
    let mut closest_time: i64 = 0;
    let mut closest_value: f64 = 0.0;

    for (series_idx, series) in all_plot_series.iter().enumerate() {
        if !series.visible
            || series.points.is_empty()
            || matches!(series.kind, PlotSeriesKind::Clear)
        {
            continue;
        }

        let idx = series.points.partition_point(|&(t, _)| t < hover_time);

        // Check the point at `idx` and the one before it (the two nearest candidates).
        let candidates = [idx.saturating_sub(1), idx.min(series.points.len() - 1)];
        for &candidate_idx in &candidates {
            if candidate_idx >= series.points.len()
                || (candidate_idx == 0 && series.first_point_is_continuity_bridge)
            {
                continue;
            }
            let (t, v) = series.points[candidate_idx];
            let plot_x = (t.saturating_sub(time_offset)) as f64;
            let screen_pos = transform.position_from_point(&PlotPoint::new(plot_x, v));
            let dist_sq = hover_pos.distance_sq(screen_pos);

            if dist_sq <= interact_radius_sq && closest.is_none_or(|(best, _)| dist_sq < best) {
                closest = Some((dist_sq, series_idx));
                closest_time = t;
                closest_value = v;
            }
        }
    }

    let (_, series_idx) = closest?;
    let series = all_plot_series[series_idx];

    // Draw a small dot at the hovered data point (always shown, no delay).
    let plot_x = (closest_time.saturating_sub(time_offset)) as f64;
    let point_screen_pos = transform.position_from_point(&PlotPoint::new(plot_x, closest_value));
    let painter = ui.painter();
    let series_color = series.color;
    painter.circle_filled(point_screen_pos, 3.0, series_color);

    ctx.show_view_tooltip(|| {
        // Strip the date to keep the tooltip compact, since most recordings don't span midnight.
        // Formatting still auto-trims trailing zeros (ms → 3 digits, µs → 6, etc.).
        let time_label = {
            let tooltip_format = if time_type == TimeType::TimestampNs {
                timestamp_format.with_date_visibility(re_log_types::DateVisibility::HideDate)
            } else {
                timestamp_format
            };
            time_type.format(
                re_log_types::TimeInt::new_temporal(closest_time),
                tooltip_format,
            )
        };
        let y_value_text = tooltip_series_value(series, closest_value);
        let display_label = tooltip_series_label(series);

        re_plot::tooltip::show_plot_tooltip(
            ui,
            response,
            series.id(),
            &time_label,
            &display_label,
            &y_value_text,
            series_color,
        );
    });

    // Map the hovered series to a data result for selection/highlighting.
    plot_item_id_to_data_result_address
        .get(&series.id())
        .map(|address| re_viewer_context::Item::DataResult(address.clone()))
}

/// Interpolates a series value at `time` using the rendered line semantics.
fn interpolated_series_value(
    kind: PlotSeriesKind,
    time: i64,
    time0: i64,
    value0: f64,
    time1: i64,
    value1: f64,
) -> f64 {
    match kind {
        PlotSeriesKind::Continuous => {
            if time1 == time0 {
                value0
            } else {
                let elapsed = (time as i128 - time0 as i128) as f64;
                let duration = (time1 as i128 - time0 as i128) as f64;
                egui::lerp(value0..=value1, elapsed / duration)
            }
        }
        PlotSeriesKind::Stepped(crate::StepMode::After) => value0,
        PlotSeriesKind::Stepped(crate::StepMode::Before) => value1,
        PlotSeriesKind::Stepped(crate::StepMode::Mid) => {
            if 2 * (time as i128) < time0 as i128 + time1 as i128 {
                value0
            } else {
                value1
            }
        }
        PlotSeriesKind::Scatter(_) | PlotSeriesKind::Clear => {
            if time.abs_diff(time0) <= time.abs_diff(time1) {
                value0
            } else {
                value1
            }
        }
    }
}

struct TooltipSample {
    marker_point: egui::Pos2,
    value: f64,
    distance_sq: f32,
}

fn tooltip_value_at_hover(
    points: &[(i64, f64)],
    kind: PlotSeriesKind,
    hover_time: i64,
) -> Option<f64> {
    let index = match points.binary_search_by_key(&hover_time, |&(time, _)| time) {
        Ok(index) => return Some(points[index].1),
        Err(index) => index,
    };

    match kind {
        PlotSeriesKind::Continuous | PlotSeriesKind::Stepped(_) => {
            if index == 0 {
                points.first().map(|(_, value)| *value)
            } else if index == points.len() {
                points.last().map(|(_, value)| *value)
            } else {
                let (time0, value0) = points[index - 1];
                let (time1, value1) = points[index];
                Some(interpolated_series_value(
                    kind, hover_time, time0, value0, time1, value1,
                ))
            }
        }
        PlotSeriesKind::Scatter(_) | PlotSeriesKind::Clear => None,
    }
}

fn tooltip_sample_at_hover(
    series: &crate::PlotSeries,
    hover_time: i64,
    hover_pos: egui::Pos2,
    transform: &egui_plot::PlotTransform,
    time_offset: i64,
) -> Option<TooltipSample> {
    let index = series
        .points
        .partition_point(|&(time, _)| time < hover_time);

    let sample = match series.kind {
        PlotSeriesKind::Continuous | PlotSeriesKind::Stepped(_) => {
            let value = tooltip_value_at_hover(&series.points, series.kind, hover_time)?;
            let marker_point = transform.position_from_point(&PlotPoint::new(
                (hover_time.saturating_sub(time_offset)) as f64,
                value,
            ));
            TooltipSample {
                marker_point,
                value,
                distance_sq: (hover_pos.y - marker_point.y).powi(2),
            }
        }

        PlotSeriesKind::Scatter(_) => {
            struct ScatterCandidate {
                horizontal_distance: f32,
                sample: TooltipSample,
            }

            const SAMPLE_PROXIMITY: f32 = 16.0;

            let candidate_indices = [index.saturating_sub(1), index.min(series.points.len() - 1)];
            let mut closest_sample = None;
            for candidate_index in candidate_indices {
                if candidate_index == 0 && series.first_point_is_continuity_bridge {
                    continue;
                }
                let (time, value) = series.points[candidate_index];
                if !value.is_finite() {
                    continue;
                }
                let marker_point = transform.position_from_point(&PlotPoint::new(
                    (time.saturating_sub(time_offset)) as f64,
                    value,
                ));
                let horizontal_distance = (hover_pos.x - marker_point.x).abs();
                if closest_sample
                    .as_ref()
                    .is_none_or(|best: &ScatterCandidate| {
                        horizontal_distance < best.horizontal_distance
                    })
                {
                    closest_sample = Some(ScatterCandidate {
                        horizontal_distance,
                        sample: TooltipSample {
                            marker_point,
                            value,
                            distance_sq: hover_pos.distance_sq(marker_point),
                        },
                    });
                }
            }
            let closest_sample = closest_sample?;
            if closest_sample.horizontal_distance > SAMPLE_PROXIMITY {
                return None;
            }
            closest_sample.sample
        }
        PlotSeriesKind::Clear => return None,
    };

    sample.value.is_finite().then_some(sample)
}

fn tooltip_series_label(series: &crate::PlotSeries) -> String {
    let label = if series.label.is_empty() {
        "y".to_owned()
    } else {
        series.label.clone()
    };
    if series.is_aggregated() {
        format!("{label}, {}", series.aggregator)
    } else {
        label
    }
}

fn tooltip_series_value(series: &crate::PlotSeries, value: f64) -> String {
    let value = re_format::format_f64(value);
    series
        .unit
        .as_ref()
        .map_or_else(|| value.clone(), |unit| format!("{value} {unit}"))
}

#[expect(clippy::too_many_arguments)]
fn all_series_tooltip(
    ctx: &ViewContext<'_>,
    ui: &egui::Ui,
    response: &egui::Response,
    transform: &egui_plot::PlotTransform,
    all_plot_series: &[&crate::PlotSeries],
    time_offset: i64,
    time_type: TimeType,
    timestamp_format: re_log_types::TimestampFormat,
    plot_item_id_to_data_result_address: &ahash::HashMap<ItemId, DataResultInteractionAddress>,
) -> Option<re_viewer_context::Item> {
    re_tracing::profile_function!();

    let hover_pos = response
        .hover_pos()
        .filter(|position| response.rect.contains(*position))?;
    let hover_time =
        (transform.value_from_position(hover_pos).x as i64).saturating_add(time_offset);

    const MAX_TOOLTIP_ROWS: usize = 10;

    let mut rows = Vec::new();
    let mut num_displayed_series = 0_usize;
    let mut closest_series = None;
    let mut displayed_series = ahash::HashSet::default();
    for (series_idx, series) in all_plot_series.iter().enumerate() {
        let Some(&(first_time, _)) = series.points.first() else {
            continue;
        };
        let Some(&(last_time, _)) = series.points.last() else {
            continue;
        };
        if !series.visible || hover_time < first_time || hover_time > last_time {
            continue;
        }

        let Some(sample) =
            tooltip_sample_at_hover(series, hover_time, hover_pos, transform, time_offset)
        else {
            continue;
        };
        if !displayed_series.insert(series.id()) {
            continue;
        }

        ui.painter()
            .circle_filled(sample.marker_point, 3.0, series.color);

        if closest_series.is_none_or(|(closest, _)| sample.distance_sq < closest) {
            closest_series = Some((sample.distance_sq, series_idx));
        }

        num_displayed_series += 1;
        if rows.len() < MAX_TOOLTIP_ROWS {
            rows.push((
                tooltip_series_label(series),
                tooltip_series_value(series, sample.value),
                series.color,
            ));
        }
    }

    if rows.is_empty() {
        return None;
    }

    ctx.show_view_tooltip(|| {
        let time_label = format_time_for_tooltip(hover_time, time_type, timestamp_format);
        let num_omitted_rows = num_displayed_series.saturating_sub(rows.len());
        re_plot::tooltip::show_plot_tooltip_rows(
            ui,
            response,
            response.id.with("all_series"),
            &time_label,
            rows.iter()
                .map(|(label, value, color)| (label.as_str(), value.as_str(), *color)),
            num_omitted_rows,
        );
    });

    const LINE_PROXIMITY_RADIUS_SQ: f32 = 48.0 * 48.0;
    let (_, series_idx) =
        closest_series.filter(|(distance_sq, _)| *distance_sq <= LINE_PROXIMITY_RADIUS_SQ)?;
    plot_item_id_to_data_result_address
        .get(&all_plot_series[series_idx].id())
        .map(|address| re_viewer_context::Item::DataResult(address.clone()))
}

fn format_time_for_tooltip(
    time: i64,
    time_type: TimeType,
    timestamp_format: re_log_types::TimestampFormat,
) -> String {
    let tooltip_format = if time_type == TimeType::TimestampNs {
        timestamp_format.with_date_visibility(re_log_types::DateVisibility::HideDate)
    } else {
        timestamp_format
    };
    time_type.format(re_log_types::TimeInt::new_temporal(time), tooltip_format)
}

fn paint_time_range_highlight(
    ui: &egui::Ui,
    response: &egui::Response,
    transform: &egui_plot::PlotTransform,
    time_offset: i64,
    range: re_log_types::AbsoluteTimeRange,
    color: egui::Color32,
) {
    let plot_rect = response.rect;
    let bounds = transform.bounds();
    let start_plot_x = (range.min.as_i64().saturating_sub(time_offset)) as f64;
    let end_plot_x = (range.max.as_i64().saturating_sub(time_offset)) as f64;

    // Clip to the visible plot bounds before converting to screen.
    let start_plot_x = start_plot_x.max(bounds.min()[0]);
    let end_plot_x = end_plot_x.min(bounds.max()[0]);
    if end_plot_x <= start_plot_x {
        return;
    }

    let x_start = transform
        .position_from_point(&PlotPoint::new(start_plot_x, 0.0))
        .x;
    let x_end = transform
        .position_from_point(&PlotPoint::new(end_plot_x, 0.0))
        .x;

    ui.painter().with_clip_rect(plot_rect).rect_filled(
        egui::Rect::from_x_y_ranges(x_start..=x_end, plot_rect.y_range()),
        0.0,
        color,
    );
}

fn paint_time_cursor(
    ctx: &ViewerContext<'_>,
    ui: &egui::Ui,
    response: &egui::Response,
    transform: &egui_plot::PlotTransform,
    time_offset: i64,
    current_time: Option<i64>,
    view_time_range: &re_sdk_types::blueprint::components::TimeRange,
    new_view_time_range: &mut Option<TimeRange>,
) {
    // Decide if the time cursor should be displayed, and if so where:
    let time_x = current_time
        .map(|current_time| (current_time.saturating_sub(time_offset)) as f64)
        .filter(|&x| {
            // only display the time cursor when it's actually above the plot area
            transform.bounds().min()[0] <= x && x <= transform.bounds().max()[0]
        })
        .map(|x| transform.position_from_point(&PlotPoint::new(x, 0.0)).x);

    let Some(mut time_x) = time_x else {
        return;
    };

    let interact_radius = ui.style().interaction.resize_grab_radius_side;
    let line_rect = egui::Rect::from_x_y_ranges(time_x..=time_x, response.rect.y_range())
        .expand(interact_radius);

    let time_drag_id = ui.make_persistent_id("time_drag");
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let is_near = ui.rect_contains_pointer(line_rect);
    let is_being_dragged = ui.is_being_dragged(time_drag_id);

    if is_near || is_being_dragged {
        ui.ctx()
            .set_cursor_icon(re_viewer_context::MOVE_TIME_CURSOR_ICON);
    }

    if is_near
        && !is_being_dragged
        && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary))
    {
        ui.set_dragged_id(time_drag_id);
    }

    if is_being_dragged && let Some(pointer_pos) = pointer_pos {
        let aim_radius = ui.input(|i| i.aim_radius());

        let new_offset_time = egui::emath::smart_aim::best_in_range_f64(
            transform
                .value_from_position(pointer_pos - aim_radius * Vec2::X)
                .x,
            transform
                .value_from_position(pointer_pos + aim_radius * Vec2::X)
                .x,
        );
        let new_time = time_offset + new_offset_time.round() as i64;

        // Avoid frame-delay:
        time_x = pointer_pos.x;

        *new_view_time_range =
            re_view::set_time_cursor(ctx, current_time, Some(&view_time_range.0), new_time.into());
    }

    let highlighted = is_near || is_being_dragged;
    let style = if is_being_dragged {
        &ui.visuals().widgets.active
    } else if highlighted {
        &ui.visuals().widgets.hovered
    } else {
        &ui.visuals().widgets.inactive
    };

    ui.paint_time_cursor_with_style(ui.painter(), style, time_x, response.rect.y_range());
}

fn reset_view(ctx: &ViewerContext<'_>, time_axis: &ViewProperty, scalar_axis: &ViewProperty) {
    scalar_axis.reset_blueprint_component(ctx, ScalarAxis::descriptor_range());
    time_axis.reset_blueprint_component(ctx, TimeAxis::descriptor_view_range());
}

/// axis = 0 is the x axis
///
/// axis = 1 is the y axis
fn transform_axis_range(transform: egui_plot::PlotTransform, axis: usize) -> Range1D {
    Range1D::new(
        transform.bounds().min()[axis],
        transform.bounds().max()[axis],
    )
}

fn update_series_visibility_from_legend(
    ctx: &ViewerContext<'_>,
    query: &ViewQuery<'_>,
    all_plot_series: &[&crate::PlotSeries],
    hidden_items: &egui_plot::ItemIdSet,
) {
    let Some(query_results) = ctx.query_results.get(&query.view_id) else {
        return;
    };

    // Determine which series have changed visibility state.
    let mut per_visualizer_inst_id_series_new_visibility_state: HashMap<
        VisualizerInstructionId,
        SmallVec<[bool; 1]>,
    > = HashMap::default();
    let mut series_to_update = Vec::new();
    for series in all_plot_series {
        let entity_visibility_flags = per_visualizer_inst_id_series_new_visibility_state
            .entry(series.visualizer_instruction_id)
            .or_default();

        let visible_new = !hidden_items.contains(&series.id());

        let instance = series.instance_path.instance;
        let index = instance.specific_index().map_or(0, |i| i.get() as usize);
        if entity_visibility_flags.len() <= index {
            entity_visibility_flags.resize(index + 1, false);
        }
        entity_visibility_flags[index] = visible_new;

        if series.visible != visible_new {
            series_to_update.push(series);
        }
    }

    for series in series_to_update {
        let Some(visibility_state) = per_visualizer_inst_id_series_new_visibility_state
            .remove(&series.visualizer_instruction_id)
        else {
            continue;
        };
        let Some(result) = query_results.result_for_entity(&series.instance_path.entity_path)
        else {
            continue;
        };

        if let Some(visualizer_instruction) = result
            .visualizer_instructions
            .iter()
            .find(|instr| instr.id == series.visualizer_instruction_id)
        {
            let visualizer = visualizer_instruction.visualizer_type;
            let descriptor = if visualizer == SeriesLinesSystem::identifier() {
                Some(SeriesLines::descriptor_visible_series())
            } else if visualizer == SeriesPointsSystem::identifier() {
                Some(SeriesPoints::descriptor_visible_series())
            } else if visualizer == MeasurementsSeriesSystem::identifier() {
                Some(Measurements::descriptor_visible_series())
            } else {
                re_log::debug_panic!("Unexpected time series visualizer `{visualizer}`");
                None
            };

            let override_path = &visualizer_instruction.override_path;

            let component_array = visibility_state
                .into_iter()
                .map(Visible::from)
                .collect::<Vec<_>>();

            if let Some(serialized_component_batch) =
                descriptor.and_then(|descriptor| component_array.serialized(descriptor))
            {
                ctx.save_serialized_blueprint_component(
                    override_path.clone(),
                    serialized_component_batch,
                );
            }
        } else {
            re_log::warn_once!(
                "Could not find visualizer instruction for series at instance path `{}`",
                series.instance_path
            );
        }
    }
}

pub(crate) fn to_stepped_points(points: &[[f64; 2]], mode: crate::StepMode) -> Vec<[f64; 2]> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let capacity = match mode {
        crate::StepMode::After | crate::StepMode::Before => points.len() * 2 - 1,
        crate::StepMode::Mid => points.len() * 3 - 2,
    };
    let mut stepped = Vec::with_capacity(capacity);
    match mode {
        crate::StepMode::After => {
            for [a, b] in points.array_windows() {
                stepped.push(*a);
                stepped.push([b[0], a[1]]);
            }
        }
        crate::StepMode::Before => {
            for [a, b] in points.array_windows() {
                stepped.push(*a);
                stepped.push([a[0], b[1]]);
            }
        }
        crate::StepMode::Mid => {
            for [a, b] in points.array_windows() {
                let mid_t = fast_midpoint(a[0], b[0]);
                stepped.push(*a);
                stepped.push([mid_t, a[1]]);
                stepped.push([mid_t, b[1]]);
            }
        }
    }
    if let Some(last) = points.last() {
        stepped.push(*last);
    }
    stepped
}

fn nanos_grid_spacer(
    canvas_size: egui::Vec2,
    input: &egui_plot::GridInput,
) -> Vec<egui_plot::GridMark> {
    let minimum_medium_line_spacing = 150.0; // ≈min size of a label
    let max_medium_lines = canvas_size.x as f64 / minimum_medium_line_spacing;

    let (min_nanos, max_nanos) = input.bounds;
    let width_nanos = max_nanos - min_nanos;

    let mut small_spacing_nanos = 1;
    while width_nanos / (next_grid_tick_magnitude_nanos(small_spacing_nanos) as f64)
        > max_medium_lines
    {
        let next_nanos = next_grid_tick_magnitude_nanos(small_spacing_nanos);
        if small_spacing_nanos < next_nanos {
            small_spacing_nanos = next_nanos;
        } else {
            break; // we've reached the max
        }
    }
    let medium_spacing_nanos = next_grid_tick_magnitude_nanos(small_spacing_nanos);
    let big_spacing_nanos = next_grid_tick_magnitude_nanos(medium_spacing_nanos);

    let mut current_nanos = (min_nanos.floor() as i64) / small_spacing_nanos * small_spacing_nanos;
    let mut marks = vec![];

    while current_nanos <= max_nanos.ceil() as i64 {
        let is_big_line = current_nanos % big_spacing_nanos == 0;
        let is_medium_line = current_nanos % medium_spacing_nanos == 0;

        let step_size = if is_big_line {
            big_spacing_nanos
        } else if is_medium_line {
            medium_spacing_nanos
        } else {
            small_spacing_nanos
        };

        marks.push(egui_plot::GridMark {
            value: current_nanos as f64,
            step_size: step_size as f64,
        });

        if let Some(new_nanos) = current_nanos.checked_add(small_spacing_nanos) {
            current_nanos = new_nanos;
        } else {
            break;
        }
    }

    marks
}

fn round_nanos_to_start_of_day(ns: i64) -> i64 {
    let nanos_per_day = 24 * 60 * 60 * 1_000_000_000;
    (ns.saturating_add(nanos_per_day / 2)) / nanos_per_day * nanos_per_day
}

/// Add a relative margin to a range so the data doesn't touch the plot edges.
///
/// `fraction` is the fraction of the range to add on each side (e.g. 0.05 = 5%).
pub fn add_margin_to_range(range: Range1D, fraction: f64) -> Range1D {
    let span = range.end() - range.start();
    let margin = span * fraction;
    Range1D::new(range.start() - margin, range.end() + margin)
}

/// Make sure the range is finite and positive, or `egui_plot` might be buggy.
pub fn make_range_sane(y_range: Range1D) -> Range1D {
    let (mut start, mut end) = (y_range.start(), y_range.end());

    if !start.is_finite() {
        start = -1.0;
    }
    if !end.is_finite() {
        end = 1.0;
    }

    if end < start {
        (start, end) = (end, start);
    }

    if end <= start {
        let center = fast_midpoint(start, end);
        let margin = f64::max(1.0, center.abs() * 0.01);
        Range1D::new(center - margin, center + margin)
    } else {
        Range1D::new(start, end)
    }
}

/// Render `re_renderer` draw data (lines, points) produced by visualizers in screen space.
///
/// The visualizers have already transformed points to screen coordinates using `PlotTransform`,
/// so we use a simple identity orthographic projection matching the screen rect.
fn render_re_renderer_draw_data(
    ctx: &ViewerContext<'_>,
    ui: &egui::Ui,
    response: &egui::Response,
    view_id: re_renderer::ViewBuilderId,
    draw_data: Vec<re_renderer::QueueableDrawData>,
) -> Result<(), re_renderer::view_builder::ViewBuilderError> {
    if draw_data.is_empty() {
        return Ok(());
    }

    let render_ctx = ctx.render_ctx();
    let pixels_per_point = ui.ctx().pixels_per_point();

    // The plot area in screen coordinates.
    let plot_rect = response.rect;

    // Resolution in physical pixels for the render target.
    let resolution_in_pixel =
        re_viewer_context::gpu_bridge::viewport_resolution_in_pixels(plot_rect, pixels_per_point);

    if resolution_in_pixel[0] == 0 || resolution_in_pixel[1] == 0 {
        return Ok(());
    }

    let height = plot_rect.height();

    // Points are already in screen (UI) coordinates from PlotTransform.
    // Translate so that the plot rect's top-left maps to the origin.
    let view_from_world = re_math::IsoTransform::from_rotation_translation(
        glam::Quat::IDENTITY,
        glam::vec3(-plot_rect.left(), -plot_rect.top(), 0.0),
    );

    let target_config = re_renderer::view_builder::TargetConfiguration {
        name: "time_series_plot".into(),
        resolution_in_pixel,
        view_from_world,
        projection_from_view: re_renderer::view_builder::Projection::Orthographic {
            camera_mode: re_renderer::view_builder::OrthographicCameraMode::TopLeftCornerAndExtendZ,
            vertical_world_size: height,
            far_plane_distance: 1000.0,
        },
        viewport_transformation: re_renderer::RectTransform::IDENTITY,
        pixels_per_point,
        blend_with_background: re_renderer::BlendWithBackground::Premultiplied,
        ..Default::default()
    };

    let mut view_builder = re_renderer::ViewBuilder::new(render_ctx, target_config, view_id)?;

    for dd in draw_data {
        view_builder.queue_draw(render_ctx, dd)?;
    }

    let painter = ui.painter_at(plot_rect);
    painter.add(re_viewer_context::gpu_bridge::new_renderer_callback(
        view_builder,
        plot_rect,
        re_renderer::Rgba::TRANSPARENT,
    ));

    Ok(())
}

fn time_series_visualizers_section(
    ctx: &re_viewer_context::ViewContext<'_>,
) -> re_viewer_context::VisualizersSectionOutput<'static> {
    let series_line_id = SeriesLinesSystem::identifier();
    let visualizable_entities = ctx
        .viewer_ctx
        .iter_visualizable_entities_for_view_class(TimeSeriesView::identifier())
        .find(|(viz, _)| *viz == series_line_id)
        .map(|(_, ents)| ents);

    let data_results = ctx.query_result.tree.iter_data_results();
    let add_options = data_results
        .filter_map(|data_result| {
            if data_result.tree_prefix_only {
                return None;
            }

            // For the "add visualizer" menu, offer a SeriesLine for every possible scalar mapping.
            // Unlike `recommended_visualizers_for_entity` / `all_scalar_mappings`, we don't filter
            // by indication or recommended datatypes — we show everything that could be visualized.
            let VisualizableReason::SingleRequiredComponentMatch(SingleRequiredComponentMatch {
                target_component: _,
                matches,
            }) = visualizable_entities?.get(&data_result.entity_path)?
            else {
                return None;
            };

            let recommended = if let Ok(mappings) =
                vec1::Vec1::try_from_vec(all_scalar_mappings_for(matches))
            {
                RecommendedVisualizers::new(std::iter::once((series_line_id, mappings)).collect())
            } else {
                return None;
            };

            Some((data_result.entity_path.clone(), recommended))
        })
        .collect();

    re_viewer_context::VisualizersSectionOutput {
        ui: Box::new(move |ui, ctx| {
            visualizers_section_ui(ui, ctx);
        }),
        add_options,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StepMode;

    #[test]
    fn test_interpolated_series_value_respects_line_modes() {
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Continuous, 5, 0, 0.0, 10, 10.0),
            5.0
        );
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Continuous, 5, 5, 1.0, 5, 2.0),
            1.0
        );
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Stepped(StepMode::After), 5, 0, 1.0, 10, 2.0),
            1.0
        );
        assert_eq!(
            interpolated_series_value(
                PlotSeriesKind::Stepped(StepMode::Before),
                5,
                0,
                1.0,
                10,
                2.0
            ),
            2.0
        );
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Stepped(StepMode::Mid), 4, 0, 1.0, 10, 2.0),
            1.0
        );
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Stepped(StepMode::Mid), 5, 0, 1.0, 10, 2.0),
            2.0
        );
        assert_eq!(
            interpolated_series_value(
                PlotSeriesKind::Scatter(Default::default()),
                8,
                0,
                1.0,
                10,
                2.0
            ),
            2.0
        );

        let timestamp = 1_700_000_000_000_000_000;
        assert_eq!(
            interpolated_series_value(
                PlotSeriesKind::Continuous,
                timestamp + 50,
                timestamp,
                0.0,
                timestamp + 100,
                10.0,
            ),
            5.0
        );
        assert_eq!(
            interpolated_series_value(
                PlotSeriesKind::Scatter(Default::default()),
                i64::MAX,
                i64::MIN,
                1.0,
                i64::MAX - 1,
                2.0,
            ),
            2.0
        );
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Continuous, 0, i64::MIN, 0.0, i64::MAX, 10.0,),
            5.0
        );
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Stepped(StepMode::Mid), 1, 0, 1.0, 3, 2.0),
            1.0
        );
        assert_eq!(
            interpolated_series_value(PlotSeriesKind::Stepped(StepMode::Mid), 2, 0, 1.0, 3, 2.0),
            2.0
        );
        assert_eq!(
            interpolated_series_value(
                PlotSeriesKind::Stepped(StepMode::Mid),
                -1,
                i64::MIN,
                1.0,
                i64::MAX,
                2.0,
            ),
            1.0
        );
        assert_eq!(
            interpolated_series_value(
                PlotSeriesKind::Stepped(StepMode::Mid),
                0,
                i64::MIN,
                1.0,
                i64::MAX,
                2.0,
            ),
            2.0
        );
    }

    #[test]
    fn test_tooltip_value_at_hover_uses_exact_finite_sample() {
        let points = [(0, f64::NAN), (1, 5.0), (2, f64::NAN)];

        for kind in [
            PlotSeriesKind::Continuous,
            PlotSeriesKind::Stepped(StepMode::After),
            PlotSeriesKind::Stepped(StepMode::Before),
            PlotSeriesKind::Stepped(StepMode::Mid),
        ] {
            assert_eq!(tooltip_value_at_hover(&points, kind, 1), Some(5.0));
        }
    }

    #[test]
    fn test_help_view() {
        re_test_context::TestContext::test_help_view(|ctx| TimeSeriesView.help(ctx));
    }

    #[test]
    fn test_scalar_recommendations_prefer_native_then_heuristic_matches() {
        let entity = EntityPath::from("sensor");
        let target = Scalars::descriptor_scalars().component;
        let heuristic = RecommendedMappings::new(
            target,
            SourceComponent {
                component: "message".into(),
                selector: ".data".into(),
            }
            .into(),
        );
        let direct = RecommendedMappings::new(
            target,
            VisualizerComponentSource::simple_map("other".into()),
        );
        let visualizer = SeriesLinesSystem::identifier();
        let indicated_entities = IndicatedEntities(std::iter::once(entity.clone()).collect());
        let indicated =
            PerVisualizerType(std::iter::once((visualizer, &indicated_entities)).collect());

        // Keep the heuristic fixed while its competitor changes from a physical-only Float64
        // match to a native scalar match: native semantics > heuristic > physical datatype.
        for native in [false, true] {
            let direct_match = if native {
                ComponentMatch::NativeSemantics {
                    arrow_data_type: DataType::Float64,
                    component_type: Scalars::descriptor_scalars().component_type,
                }
            } else {
                ComponentMatch::PhysicalDatatypeOnly {
                    arrow_data_type: DataType::Float64,
                    component_type: None,
                    field_accessors: vec![],
                }
            };
            let reason =
                VisualizableReason::SingleRequiredComponentMatch(SingleRequiredComponentMatch {
                    target_component: target,
                    matches: [
                        (
                            "message".into(),
                            ComponentMatch::HeuristicMapping {
                                component_type: None,
                                mappings: heuristic.clone(),
                            },
                        ),
                        ("other".into(), direct_match),
                    ]
                    .into_iter()
                    .collect(),
                });
            let result = TimeSeriesView.recommended_visualizers_for_entity(
                &entity,
                &[(visualizer, &reason)],
                &indicated,
            );
            // The time-series override must select the same winner for recommendations and auto-spawning.
            assert!(should_auto_spawn_time_series(&reason));
            let expected = if native {
                vec![direct.clone()]
            } else {
                vec![heuristic.clone()]
            };
            assert_eq!(
                result.all_recommendations()[&visualizer].as_slice(),
                expected
            );
            assert_eq!(result.into_auto_spawned()[&visualizer].as_slice(), expected);
        }
    }

    #[test]
    fn test_indicated_custom_scalar_recommendations() {
        let entity = EntityPath::from("sensor");

        // Styling metadata can indicate a visualizer while custom scalar data only matches physically;
        // indication does not imply a native semantic match for the required input!
        let indicated_entities = IndicatedEntities(std::iter::once(entity.clone()).collect());

        // Explicit indication must support all three visualizers with their respective targets,
        // not just the line-only fallback.
        for (visualizer, target) in [
            (
                SeriesLinesSystem::identifier(),
                Scalars::descriptor_scalars().component,
            ),
            (
                SeriesPointsSystem::identifier(),
                Scalars::descriptor_scalars().component,
            ),
            (
                MeasurementsSeriesSystem::identifier(),
                Measurements::descriptor_values().component,
            ),
        ] {
            // With no native or heuristic matches, fall back to every physical scalar match.
            // Nested field access is already resolved here; this tests recommendations, not schema matching.
            let reason =
                VisualizableReason::SingleRequiredComponentMatch(SingleRequiredComponentMatch {
                    target_component: target,
                    matches: [
                        (
                            "temperature".into(),
                            ComponentMatch::PhysicalDatatypeOnly {
                                arrow_data_type: DataType::Float64,
                                component_type: None,
                                field_accessors: vec![],
                            },
                        ),
                        (
                            "pressure".into(),
                            ComponentMatch::PhysicalDatatypeOnly {
                                arrow_data_type: DataType::Float64,
                                component_type: None,
                                field_accessors: vec![],
                            },
                        ),
                        (
                            "nested".into(),
                            ComponentMatch::PhysicalDatatypeOnly {
                                arrow_data_type: DataType::Struct(Default::default()),
                                component_type: None,
                                field_accessors: vec![(
                                    ".value".parse().unwrap(),
                                    DataType::Float64,
                                )],
                            },
                        ),
                    ]
                    .into_iter()
                    .collect(),
                });
            let indicated =
                PerVisualizerType(std::iter::once((visualizer, &indicated_entities)).collect());
            let result = TimeSeriesView.recommended_visualizers_for_entity(
                &entity,
                &[(visualizer, &reason)],
                &indicated,
            );
            // Return one mapping per source in identifier order, retaining nested selectors.
            let expected = [("nested", ".value"), ("pressure", ""), ("temperature", "")].map(
                |(source, selector)| {
                    RecommendedMappings::new(
                        target,
                        SourceComponent {
                            component: source.into(),
                            selector: selector.into(),
                        }
                        .into(),
                    )
                },
            );
            assert_eq!(
                result.all_recommendations()[&visualizer].as_slice(),
                expected
            );
            assert_eq!(result.into_auto_spawned()[&visualizer].as_slice(), expected);
        }
    }

    /// Regression: non-recommended physical datatype (`Int32`) must not cause
    /// `SeriesLinesSystem` to be recommended with an empty mapping.
    #[test]
    fn test_no_recommendation_for_non_recommended_datatype() {
        let entity_path = EntityPath::from("sensor/data");
        let reason =
            VisualizableReason::SingleRequiredComponentMatch(SingleRequiredComponentMatch {
                target_component: Scalars::descriptor_scalars().component,
                matches: std::iter::once((
                    Scalars::descriptor_scalars().component,
                    ComponentMatch::PhysicalDatatypeOnly {
                        arrow_data_type: DataType::Int32,
                        component_type: None,
                        field_accessors: vec![],
                    },
                ))
                .collect(),
            });
        let visualizers = [(SeriesLinesSystem::identifier(), &reason)];
        let indicated = PerVisualizerType::default();
        let result = TimeSeriesView.recommended_visualizers_for_entity(
            &entity_path,
            &visualizers,
            &indicated,
        );

        assert!(result.all_recommendations().is_empty());
    }

    /// `SeriesLinesSystem` should be recommended when the datatype is a recommended one, even if not indicated.
    #[test]
    fn test_recommendation_for_recommended_datatype() {
        let entity_path = EntityPath::from("sensor/data");
        let reason =
            VisualizableReason::SingleRequiredComponentMatch(SingleRequiredComponentMatch {
                target_component: Scalars::descriptor_scalars().component,
                matches: std::iter::once((
                    Scalars::descriptor_scalars().component,
                    ComponentMatch::NativeSemantics {
                        arrow_data_type: DataType::Float64,
                        component_type: None,
                    },
                ))
                .collect(),
            });
        let visualizers = [(SeriesLinesSystem::identifier(), &reason)];
        let indicated = PerVisualizerType::default();
        let result = TimeSeriesView.recommended_visualizers_for_entity(
            &entity_path,
            &visualizers,
            &indicated,
        );

        assert!(
            result
                .all_recommendations()
                .contains_key(&SeriesLinesSystem::identifier())
        );
        let mappings = &result.all_recommendations()[&SeriesLinesSystem::identifier()];
        assert_eq!(mappings.len(), 1);
        assert!(
            mappings[0].contains_mapping_for_component(&Scalars::descriptor_scalars().component)
        );
    }
}
