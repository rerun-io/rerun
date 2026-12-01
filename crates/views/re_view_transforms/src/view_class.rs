use re_chunk_store::LatestAtQuery;
use re_sdk_types::blueprint::archetypes::TransformGraphOptions;
use re_sdk_types::blueprint::components::{
    GraphLayoutDirection, TransformEdgeFilter, TransformFrameFilter,
};
use re_sdk_types::{View as _, ViewClassIdentifier};
use re_ui::{Help, IconText, MouseButtonText, UiExt as _, icons};
use re_view::controls::DRAG_PAN2D_BUTTON;
use re_viewer_context::external::re_tf::transform_cache_snapshot;
use re_viewer_context::{
    Item, SystemCommand, SystemCommandSender as _, TransformDatabaseStoreCache, ViewClass,
    ViewClassExt as _, ViewClassRegistryError, ViewQuery, ViewSpawnHeuristics, ViewState,
    ViewStateExt as _, ViewSystemExecutionError, ViewerContext, ViewerDiagnostic,
    ViewerReportSeverity,
};
use re_viewport_blueprint::ViewProperty;

use crate::layout::Layout;
use crate::model::{Model, ModelFilter, build_transform_cache_model};
use crate::paint::{draw_transform_cache_contents, scene_legend_ui};

/// Fits two lines of label text.
const NODE_SIZE: egui::Vec2 = egui::Vec2 { x: 180.0, y: 40.0 };

// Zooming in too far can cause blurred text, see: https://github.com/emilk/egui/issues/5691
const SCENE_MAX_ZOOM: f32 = 1.0;
const SCENE_MIN_ZOOM: f32 = 0.05;

/// Until the user pans or zooms, the graph is fitted into the view, but zoomed out no further
/// than this, so that large graphs aren't shown too small.
const DEFAULT_MIN_ZOOM: f32 = 2.0 * SCENE_MIN_ZOOM;

#[derive(Default)]
pub struct TransformsViewState {
    scene_rect: Option<egui::Rect>,
    user_interacted: bool,

    /// Settings of the previous frame, to re-fit the scene whenever they change.
    previous_settings: Option<(ModelFilter, GraphLayoutDirection)>,
}

impl ViewState for TransformsViewState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn heap_size_bytes(&self) -> u64 {
        0
    }
}

#[derive(Default)]
pub struct TransformsView;

type ViewType = re_sdk_types::blueprint::views::TransformsView;

impl ViewClass for TransformsView {
    fn identifier() -> ViewClassIdentifier {
        ViewType::identifier()
    }

    fn display_name(&self) -> &'static str {
        "Transforms"
    }

    fn icon(&self) -> &'static re_ui::Icon {
        &re_ui::icons::VIEW_GRAPH
    }

    fn help(&self, os: egui::os::OperatingSystem) -> Help {
        let egui::InputOptions { zoom_modifier, .. } = egui::InputOptions::default(); // This is OK, since we don't allow the user to change this modifier.

        Help::new("Transforms view")
            .docs_link("https://rerun.io/docs/reference/types/views/transforms_view")
            .control("Pan", (MouseButtonText(DRAG_PAN2D_BUTTON), "+", "drag"))
            .control(
                "Zoom",
                IconText::from_modifiers_and(os, zoom_modifier, icons::SCROLL),
            )
            .control("Reset view", ("double", icons::LEFT_MOUSE_CLICK))
    }

    fn on_register(
        &self,
        system_registry: &mut re_viewer_context::ViewSystemRegistrator<'_>,
    ) -> Result<(), ViewClassRegistryError> {
        system_registry.register_visualizer::<re_viewer_context::NoopVisualizer>()
    }

    fn new_state(&self) -> Box<dyn ViewState> {
        Box::<TransformsViewState>::default()
    }

    fn preferred_tile_aspect_ratio(&self, _state: &dyn ViewState) -> Option<f32> {
        None
    }

    fn layout_priority(&self) -> re_viewer_context::ViewClassLayoutPriority {
        re_viewer_context::ViewClassLayoutPriority::Low
    }

    fn spawn_heuristics(
        &self,
        _ctx: &ViewerContext<'_>,
        _spawn_context: re_viewer_context::ViewSpawnContext,
    ) -> ViewSpawnHeuristics {
        ViewSpawnHeuristics::empty()
    }

    fn selection_ui<'a>(
        &'a self,
        _view_ctx: &re_viewer_context::ViewContext<'_>,
    ) -> re_viewer_context::ViewSelectionUi<'a> {
        // The graph always covers the whole recording, so the view's contents have no effect.
        re_viewer_context::ViewSelectionUi {
            show_entity_filter: false,
            ..Default::default()
        }
    }

    fn ui(
        &self,
        ctx: &ViewerContext<'_>,
        missing_chunk_reporter: &re_viewer_context::MissingChunkReporter,
        ui: &mut egui::Ui,
        state: &mut dyn ViewState,
        query: &ViewQuery<'_>,
        _system_output: re_viewer_context::SystemExecutionOutput,
    ) -> Result<re_viewer_context::ViewClassUiOutput, ViewSystemExecutionError> {
        re_tracing::profile_function!();

        let state = state.downcast_mut::<TransformsViewState>()?;

        let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
        let options = ViewProperty::from_archetype::<TransformGraphOptions>(&view_ctx);
        let frame_filter = options.component_or_fallback::<TransformFrameFilter>(
            &view_ctx,
            TransformGraphOptions::descriptor_frame_filter().component,
        )?;
        let edge_filter = options.component_or_fallback::<TransformEdgeFilter>(
            &view_ctx,
            TransformGraphOptions::descriptor_edge_filter().component,
        )?;
        let layout_direction = options.component_or_fallback::<GraphLayoutDirection>(
            &view_ctx,
            TransformGraphOptions::descriptor_layout_direction().component,
        )?;

        let filter = ModelFilter {
            frame_filter,
            edge_filter: match edge_filter {
                TransformEdgeFilter::All => transform_cache_snapshot::EdgeFilter::All,
                TransformEdgeFilter::Static => transform_cache_snapshot::EdgeFilter::Static,
                TransformEdgeFilter::Temporal => transform_cache_snapshot::EdgeFilter::Temporal,
            },
        };

        let settings = (filter, layout_direction);
        let settings_changed = state.previous_settings != Some(settings);
        state.previous_settings = Some(settings);

        let recording = ctx.recording();
        let latest_at = LatestAtQuery::new(query.timeline, query.latest_at);
        let model = ctx
            .store_context
            .memoizer(|cache: &mut TransformDatabaseStoreCache| {
                build_transform_cache_model(recording, cache, &latest_at, filter)
            });

        if model.any_missing_chunks {
            missing_chunk_reporter.report_missing_chunk();
        }

        let mut output = re_viewer_context::ViewClassUiOutput::default();
        if model.snapshot.frames.is_empty() {
            output = output.with_report(ViewerDiagnostic {
                severity: ViewerReportSeverity::Warning,
                summary: "No transform frames match the current filter".to_owned(),
                details: Some(
                    "Change the frame filter or edge filter in the view's properties.".to_owned(),
                ),
            });
        }

        let response = draw_transform_cache(ui, &model, layout_direction, state, settings_changed);

        if response.hovered() {
            ctx.selection_state().set_hovered(Item::View(query.view_id));
        }
        if response.clicked() {
            ctx.command_sender()
                .send_system(SystemCommand::set_selection(Item::View(query.view_id)));
        }

        Ok(output)
    }
}

/// Draws the zoomable transform-cache scene and its fixed overlay legend.
fn draw_transform_cache(
    ui: &mut egui::Ui,
    model: &Model,
    layout_direction: GraphLayoutDirection,
    state: &mut TransformsViewState,
    settings_changed: bool,
) -> egui::Response {
    let node_size = NODE_SIZE;
    let layout = (!model.snapshot.frames.is_empty())
        .then(|| Layout::compute(model, layout_direction, node_size));
    let content_rect = if let Some(layout) = &layout {
        layout.content_rect(node_size)
    } else {
        // Empty models still need scene bounds; use whatever space the panel currently has.
        ui.available_rect_before_wrap()
    };

    // The frame has no margin, so the scene gets all of the remaining space.
    let default_rect = default_scene_rect(content_rect, ui.available_rect_before_wrap().size());

    // Auto-adapt the rect to the content, unless the user has panned/zoomed.
    // Always redraw if the settings changed.
    if state.scene_rect.is_none() || settings_changed || !state.user_interacted {
        state.scene_rect = Some(default_rect);
    }
    let scene_rect = state.scene_rect.get_or_insert(default_rect);
    let frame_output = egui::Frame::new()
        .fill(ui.tokens().viewport_background)
        .show(ui, |ui| {
            egui::Scene::new()
                .zoom_range(SCENE_MIN_ZOOM..=SCENE_MAX_ZOOM)
                .show(ui, scene_rect, |ui| {
                    if let Some(layout) = &layout {
                        draw_transform_cache_contents(ui, model, layout, node_size, content_rect);
                    }
                })
                .response
        });
    let response = frame_output.inner;
    scene_legend_ui(ui, frame_output.response.rect);

    if response.changed() {
        state.user_interacted = true;
    }

    // Reset scene rect on double-click.
    if response.double_clicked() {
        state.scene_rect = Some(default_rect);
        state.user_interacted = false;
    }

    response
}

/// Centers the content in a view of `view_size`, zoomed to fit within
/// [`DEFAULT_MIN_ZOOM`]`..=`[`SCENE_MAX_ZOOM`].
fn default_scene_rect(content_rect: egui::Rect, view_size: egui::Vec2) -> egui::Rect {
    if view_size.min_elem() <= 0.0 || !content_rect.is_positive() {
        return content_rect;
    }
    let zoom = (view_size / content_rect.size())
        .min_elem()
        .clamp(DEFAULT_MIN_ZOOM, SCENE_MAX_ZOOM);
    egui::Rect::from_center_size(content_rect.center(), view_size / zoom)
}

#[test]
fn test_help_view() {
    re_test_context::TestContext::test_help_view(|ctx| TransformsView.help(ctx));
}
