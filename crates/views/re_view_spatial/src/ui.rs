use egui::text::TextWrapping;
use egui::{NumExt as _, WidgetText};
use egui::{emath::OrderedFloat, epaint::text::ByteRangeExt as _, text::ByteRange};
use re_format::format_f32;
use re_math::BoundingBox;
use re_sdk_types::blueprint::archetypes::SpatialInformation;
use re_sdk_types::blueprint::components::{BoundsFit, VisualBounds2D};
use re_sdk_types::components::{Radius, ViewCoordinates};
use re_sdk_types::image::ImageKind;
use re_ui::UiExt as _;
use re_viewer_context::{HoverHighlight, ImageInfo, SelectionHighlight, ViewHighlights, ViewState};

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;

use super::eye::Eye;
use super::ui_3d::View3DState;
use crate::Pinhole;
use crate::SpaceKind;
use crate::default_bounds_2d::{FitItem, ZERO_SIZE_SPAN, fit_into_viewport};
use crate::pickable_textured_rect::PickableRectSourceData;
use crate::picking::{PickableUiRect, PickingResult};
use crate::scene_bounding_boxes::SceneBoundingBoxes;
use crate::visualizers::{Axes, UiLabel, UiLabelStyle, UiLabelTarget, iter_spatial_data};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AutoSizeUnit {
    Auto,
    UiPoints,
    World,
}

impl From<AutoSizeUnit> for WidgetText {
    fn from(val: AutoSizeUnit) -> Self {
        match val {
            AutoSizeUnit::Auto => "Auto".into(),
            AutoSizeUnit::UiPoints => "UI points".into(),
            AutoSizeUnit::World => "Scene units".into(),
        }
    }
}

/// Number of images per image kind.
#[derive(Clone, Copy, Default, re_byte_size::SizeBytes)]
pub struct ImageCounts {
    pub segmentation: usize,
    pub color: usize,
    pub depth: usize,
}

/// TODO(andreas): Should turn this "inside out" - [`SpatialViewState`] should be used by `View3DState`, not the other way round.
#[derive(Default, re_byte_size::SizeBytes)]
pub struct SpatialViewState {
    pub bounding_boxes: SceneBoundingBoxes,
    pub show_bounding_box: bool,

    /// Debug only, set from selection panel (where we have read-only access on the state).
    pub show_smoothed_bbox: AtomicBool,

    /// Debug only, set from selection panel (where we have read-only access on the state).
    pub show_per_entity_bbox: AtomicBool,

    /// Number of images per image kind processed last frame.
    pub image_counts_last_frame: ImageCounts,

    /// Last frame's picking result.
    pub previous_picking_result: Option<PickingResult>,

    pub state_3d: View3DState,

    /// Pinhole component logged at the origin if any.
    pub pinhole_at_origin: Option<Pinhole>,

    /// Last frame's visual bounds of the 2D view, after pan and zoom.
    ///
    /// [`re_viewer_context::ViewClass::preferred_tile_aspect_ratio`] only gets the view state,
    /// with no access to the blueprint.
    pub visual_bounds_2d: Option<VisualBounds2D>,

    /// How the 2D view maps its visual bounds onto the view.
    ///
    /// Kept for [`re_viewer_context::ViewClass::preferred_tile_aspect_ratio`],
    /// like `visual_bounds_2d`.
    pub fit_2d: BoundsFit,

    /// What last frame's 2D view showed. `None` for 3D views.
    pub screen_space_2d: Option<ScreenSpace2D>,

    /// 2D label extents from the previous frame. Empty for 3D views.
    pub label_extents_2d: Vec<LabelExtent2D>,
}

/// A 2D label's area in scene and UI coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, re_byte_size::SizeBytes)]
pub struct LabelExtent2D {
    /// Label anchor in scene coordinates.
    pub anchor: egui::Pos2,

    /// Label area relative to `anchor`, in UI points.
    ///
    /// The axes follow the scene axes.
    pub offset: egui::Rect,
}

/// Label position in UI coordinates.
pub struct LabelPlacement {
    /// Label anchor.
    pub anchor: egui::Pos2,

    /// Label background area.
    pub rect: egui::Rect,
}

/// Scale and visible area of last frame's 2D view.
#[derive(Clone, Copy, Debug, PartialEq, re_byte_size::SizeBytes)]
pub struct ScreenSpace2D {
    /// Physical pixels per scene unit, along the axis with the larger scale.
    pub pixels_per_scene_unit: f32,

    /// Size of the view in ui points.
    pub viewport_size: egui::Vec2,

    /// The part of the scene that was visible.
    pub visible_scene_rect: egui::Rect,
}

impl Clone for SpatialViewState {
    fn clone(&self) -> Self {
        Self {
            bounding_boxes: self.bounding_boxes.clone(),
            show_bounding_box: self.show_bounding_box,
            show_smoothed_bbox: AtomicBool::new(self.show_smoothed_bbox.load(Relaxed)),
            show_per_entity_bbox: AtomicBool::new(self.show_per_entity_bbox.load(Relaxed)),
            image_counts_last_frame: self.image_counts_last_frame,
            previous_picking_result: self.previous_picking_result.clone(),
            state_3d: self.state_3d.clone(),
            pinhole_at_origin: self.pinhole_at_origin,
            visual_bounds_2d: self.visual_bounds_2d,
            fit_2d: self.fit_2d,
            screen_space_2d: self.screen_space_2d,
            label_extents_2d: self.label_extents_2d.clone(),
        }
    }
}

impl ViewState for SpatialViewState {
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

/// The x and y extent of a bounding box.
fn rect_2d(bbox: re_math::BoundingBox) -> egui::Rect {
    egui::Rect::from_min_max(
        bbox.min.truncate().to_array().into(),
        bbox.max.truncate().to_array().into(),
    )
}

impl SpatialViewState {
    /// The part of the scene that the 2D view's content covers.
    ///
    /// That is the resolution of the pinhole at the origin, or else the largest image,
    /// or else the bounding box of the scene fitted with its labels into the view.
    pub fn content_bounds_2d(&self) -> egui::Rect {
        // TODO(andreas): It makes sense that we query the bounding box from the view_state,
        // but the pinhole should be an ad-hoc query instead.
        // For this we need a little bit more state information on the QueryContext.
        let default_scene_rect = self
            .pinhole_at_origin
            .as_ref()
            .map(|pinhole| pinhole.resolution_rect())
            .or_else(|| self.bounding_boxes.largest_image.map(rect_2d))
            .unwrap_or_else(|| {
                let max_radii = self.bounding_boxes.max_point_radii;
                let scene_radius = max_radii.scene_units().unwrap_or_default();
                let ui_radius = max_radii.ui_points().unwrap_or_default();

                let scene_rect = rect_2d(self.bounding_boxes.smoothed);

                let content = scene_rect.expand(scene_radius);
                self.screen_space_2d
                    .and_then(|screen_space| {
                        // Expand content without size to the default `VisualBounds2D`
                        // dimensions.
                        let sized_content = if content.size() == egui::Vec2::ZERO {
                            content.expand(0.5 * ZERO_SIZE_SPAN)
                        } else {
                            content
                        };
                        let items = std::iter::chain(
                            [
                                FitItem::scene(sized_content),
                                FitItem::scene(scene_rect)
                                    .with_ui_margin(egui::Rect::ZERO.expand(ui_radius)),
                            ],
                            self.label_extents_2d.iter().map(|label| {
                                FitItem::scene(egui::Rect::from_min_max(label.anchor, label.anchor))
                                    .with_ui_margin(label.offset)
                            }),
                        );
                        fit_into_viewport(items, screen_space.viewport_size, self.fit_2d)
                    })
                    .unwrap_or(content)
            });

        if default_scene_rect.is_finite() && default_scene_rect.is_positive() {
            default_scene_rect
        } else {
            // Nothing in scene, probably.
            VisualBounds2D::default().into()
        }
    }

    /// Updates the state with statistics from the latest system outputs.
    pub fn update_frame_statistics(
        &mut self,
        ui: &egui::Ui,
        system_output: &re_viewer_context::SystemExecutionOutput,
        space_kind: SpaceKind,
    ) {
        re_tracing::profile_function!();

        self.bounding_boxes.update(ui, system_output, space_kind);

        // Reset the counts and start over.
        self.image_counts_last_frame = Default::default();

        for data in iter_spatial_data(system_output) {
            for pickable_rect in &data.pickable_rects {
                match &pickable_rect.source_data {
                    PickableRectSourceData::Image {
                        image: ImageInfo { kind, .. },
                        ..
                    } => match kind {
                        ImageKind::Segmentation => self.image_counts_last_frame.segmentation += 1,
                        ImageKind::Color => self.image_counts_last_frame.color += 1,
                        ImageKind::Depth => self.image_counts_last_frame.depth += 1,
                    },
                    PickableRectSourceData::Video { .. } => {
                        self.image_counts_last_frame.color += 1;
                    }
                    PickableRectSourceData::Placeholder => {}
                }
            }
        }
    }

    pub fn bounding_box_ui(&self, ui: &mut egui::Ui, spatial_kind: SpaceKind) {
        ui.grid_left_hand_label("Bounding box")
            .on_hover_text("The bounding box encompassing all Entities in the view right now");
        ui.vertical(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let BoundingBox { min, max } = self.bounding_boxes.current;

            if self.bounding_boxes.current.is_nothing() {
                ui.label("empty");
            } else {
                ui.label(format!("x [{} - {}]", format_f32(min.x), format_f32(max.x)));
                ui.label(format!("y [{} - {}]", format_f32(min.y), format_f32(max.y)));
                if spatial_kind == SpaceKind::ThreeD {
                    ui.label(format!("z [{} - {}]", format_f32(min.z), format_f32(max.z)));
                }
            }
        });
        ui.end_row();
    }

    pub fn fallback_opacity_for_image_kind(&self, kind: ImageKind) -> f32 {
        // If we have multiple images in the same view, they should not be fully opaque
        // if there is at least one image of the same kind with equal or lower draw order.
        //
        // Here we also assume that if the opacity is unchanged, neither is the draw order.
        //
        // By default, the draw order is (front to back):
        // * segmentation image
        // * color image
        // * depth image
        let counts = self.image_counts_last_frame;
        match kind {
            ImageKind::Segmentation => {
                if counts.color + counts.depth > 0 {
                    // Segmentation images should always be transparent if there was more than one image in the view,
                    // excluding other segmentation images.
                    0.5
                } else {
                    1.0
                }
            }
            ImageKind::Color => {
                if counts.depth > 0 {
                    0.5
                } else {
                    1.0
                }
            }
            // NOTE: Depth images do not support opacity
            ImageKind::Depth => 1.0,
        }
    }

    /// Accesser method for getting the entity, if any, that was tracked last time
    /// the eye was updated.
    pub fn last_tracked_entity(&self) -> Option<&re_log_types::EntityPath> {
        self.state_3d.eye_state.last_tracked_entity.as_ref()
    }
}

pub fn create_labels(
    labels: &[UiLabel],
    ui_from_scene: egui::emath::RectTransform,
    ui_from_world_3d: glam::Mat4,
    view_from_world_3d: re_math::IsoTransform,
    parent_ui: &egui::Ui,
    highlights: &ViewHighlights,
    spatial_kind: SpaceKind,
) -> (Vec<egui::Shape>, Vec<PickableUiRect>, Vec<LabelPlacement>) {
    re_tracing::profile_function!();

    let resolved_labels = resolve_label_positions(
        labels,
        &ui_from_scene,
        &ui_from_world_3d,
        view_from_world_3d,
        spatial_kind,
    );

    // When there are many visible multi-line labels, collapse them to their
    // first line to reduce visual clutter.
    let num_multiline_labels = resolved_labels
        .iter()
        .filter(|(label, _, _)| label.text.contains('\n'))
        .count();
    let show_full_labels = num_multiline_labels <= 5; // TODO(emilk): very simplistic heuristic
    // 0=only show first line, 1=show all lines.
    let label_expansion = parent_ui.animate_bool_with_time(
        parent_ui.make_persistent_id("label-animation"),
        show_full_labels,
        parent_ui.tokens().slow_animation_duration_sec,
    );

    let mut label_shapes = Vec::with_capacity(resolved_labels.len() * 2);
    let mut ui_rects = Vec::with_capacity(resolved_labels.len());
    let mut placements = Vec::with_capacity(resolved_labels.len());

    for (label, wrap_width, text_anchor_pos) in &resolved_labels {
        let text_color = match label.style {
            UiLabelStyle::Default => parent_ui.visuals().strong_text_color(),
            UiLabelStyle::Color(color) => color,
            UiLabelStyle::Error => parent_ui.style().visuals.strong_text_color(),
        };

        let layout_text = |text: &str| -> std::sync::Arc<egui::Galley> {
            let font_id = egui::TextStyle::Body.resolve(parent_ui.style());
            let format = egui::TextFormat::simple(font_id, text_color);
            parent_ui.fonts_mut(|fonts| {
                fonts.layout_job(egui::text::LayoutJob {
                    sections: vec![egui::text::LayoutSection::new(
                        ByteRange::full(text),
                        format.clone(),
                    )],
                    text: text.to_owned(),
                    wrap: TextWrapping {
                        max_width: *wrap_width,
                        ..Default::default()
                    },
                    break_on_newline: true,
                    halign: egui::Align::Center,
                    ..Default::default()
                })
            })
        };

        // The compact galley is always just the first line.
        // The full galley is only needed when the text has newlines.
        let (compact_galley, full_galley) =
            if let Some((first_line, _)) = label.text.split_once('\n') {
                (
                    layout_text(&format!("{first_line}…")),
                    Some(layout_text(&label.text)),
                )
            } else {
                (layout_text(&label.text), None)
            };

        let label_expansion = if full_galley.is_some() {
            label_expansion
        } else {
            0.0 // No need to animate if there is only one line.
        };

        let text_offset = egui::vec2(0.0, 5.0);

        let compact_text_rect = egui::Align2::CENTER_TOP
            .anchor_size(*text_anchor_pos + text_offset, compact_galley.size());

        let full_text_rect = full_galley.as_ref().map(|fg| {
            egui::Align2::CENTER_TOP.anchor_size(*text_anchor_pos + text_offset, fg.size())
        });

        let bg_rect = if let Some(full_text_rect) = full_text_rect {
            compact_text_rect.lerp_towards(&full_text_rect, label_expansion)
        } else {
            compact_text_rect
        }
        .expand2(egui::vec2(6.0, 4.0));

        // Background
        let is_error = label.style == UiLabelStyle::Error;
        let background_color = label_background_color(parent_ui, highlights, label, is_error);
        let rect_stroke = if is_error {
            egui::Stroke::new(1.0, parent_ui.style().visuals.error_fg_color)
        } else {
            egui::Stroke::NONE
        };
        label_shapes.push(
            egui::epaint::RectShape::new(
                bg_rect,
                4.0,
                background_color,
                rect_stroke,
                egui::StrokeKind::Outside,
            )
            .into(),
        );

        // Compact (single-line) text: fade out as full text fades in.
        label_shapes.push(
            egui::epaint::TextShape::new(
                compact_text_rect.center_top(),
                compact_galley,
                text_color,
            )
            .with_opacity_factor(1.0 - label_expansion)
            .into(),
        );

        // Full (multi-line) text: fade in and scale up during expansion.
        if let (Some(full_galley), Some(full_text_rect)) = (full_galley, full_text_rect)
            && 0.0 < label_expansion
        {
            let mut text_shape =
                egui::epaint::TextShape::new(full_text_rect.center_top(), full_galley, text_color)
                    .with_opacity_factor(label_expansion);

            // Scale from compact size to full size, pivoting at the top-center.
            let full_height = full_text_rect.height();
            if 0.0 < full_height {
                let scale = egui::emath::lerp(
                    compact_text_rect.height() / full_height..=1.0,
                    label_expansion,
                );
                let pivot = full_text_rect.center_top().to_vec2();
                text_shape.transform(egui::emath::TSTransform {
                    scaling: scale,
                    translation: pivot * (1.0 - scale),
                });
            }

            label_shapes.push(text_shape.into());
        }

        ui_rects.push(PickableUiRect {
            rect: transform_rect_unmirrored(&ui_from_scene.inverse(), bg_rect),
            instance_hash: label.labeled_instance,
        });
        placements.push(LabelPlacement {
            anchor: *text_anchor_pos,
            rect: bg_rect,
        });
    }

    (label_shapes, ui_rects, placements)
}

/// Resolve screen positions for labels, culling those outside the viewport
/// or incompatible with the current view kind. Sorted by depth (closest last).
fn resolve_label_positions(
    labels: &[UiLabel],
    ui_from_scene: &egui::emath::RectTransform,
    ui_from_world_3d: &glam::Mat4,
    view_from_world_3d: re_math::IsoTransform,
    spatial_kind: SpaceKind,
) -> Vec<(UiLabel, f32, egui::Pos2)> {
    let viewport = ui_from_scene.to().expand(100.0);

    let mut resolved = Vec::with_capacity(labels.len());
    for label in labels {
        // Geometry labels in 3D must supply world-space Position3D anchors.
        let (wrap_width, text_anchor_pos) = match label.target {
            UiLabelTarget::Rect(rect) => {
                if spatial_kind == SpaceKind::ThreeD {
                    continue;
                }
                let rect_in_ui = transform_rect_unmirrored(ui_from_scene, rect);
                (
                    (rect_in_ui.width() - 4.0).at_least(60.0),
                    rect_in_ui.center_bottom(),
                )
            }
            UiLabelTarget::Point2D(pos) => {
                if spatial_kind == SpaceKind::ThreeD {
                    continue;
                }
                let pos_in_ui = ui_from_scene.transform_pos(pos);
                (f32::INFINITY, pos_in_ui)
            }
            UiLabelTarget::Position3D(pos) => {
                let pos_in_ui = *ui_from_world_3d * pos.extend(1.0);
                if pos_in_ui.w <= 0.0 {
                    continue; // behind camera
                }
                let pos_in_ui = pos_in_ui / pos_in_ui.w;
                (f32::INFINITY, egui::pos2(pos_in_ui.x, pos_in_ui.y))
            }
        };

        if !viewport.contains(text_anchor_pos) {
            continue;
        }

        resolved.push((label.clone(), wrap_width, text_anchor_pos));
    }

    // Closest last (painters algorithm)
    resolved.sort_by_key(|(label, _, _)| {
        if let UiLabelTarget::Position3D(pos) = label.target {
            OrderedFloat::from(view_from_world_3d.transform_point3(pos).z)
        } else {
            OrderedFloat::from(0.0)
        }
    });

    resolved
}

/// Compute the background color for a label based on highlights.
fn label_background_color(
    ui: &egui::Ui,
    highlights: &ViewHighlights,
    label: &UiLabel,
    is_error: bool,
) -> egui::Color32 {
    let highlight = highlights
        .entity_highlight(label.labeled_instance.entity_path_hash)
        .index_highlight(
            label.labeled_instance.instance,
            label.visualizer_instruction,
        );
    let color = match highlight.hover {
        HoverHighlight::None => match highlight.selection {
            SelectionHighlight::None => {
                if is_error {
                    ui.error_label_background_color()
                } else {
                    ui.style().visuals.widgets.inactive.bg_fill
                }
            }
            SelectionHighlight::SiblingSelection | SelectionHighlight::Selection => {
                ui.style().visuals.widgets.active.bg_fill
            }
        },
        HoverHighlight::Hovered => ui.style().visuals.widgets.hovered.bg_fill,
    };
    color.gamma_multiply(ui.tokens().spatial_label_bg_opacity)
}

pub fn paint_loading_indicators(
    ui: &mut egui::Ui,
    ui_from_scene: egui::emath::RectTransform,
    eye3d: &Eye,
    system_output: &re_viewer_context::SystemExecutionOutput,
) {
    use glam::{Vec3Swizzles as _, Vec4Swizzles as _};

    let ui_from_world_3d = eye3d.ui_from_world(*ui_from_scene.to());

    for data in iter_spatial_data(system_output) {
        for crate::visualizers::LoadingIndicator {
            center,
            half_extent_u,
            half_extent_v,
            reason,
        } in &data.loading_indicators
        {
            // Transform to ui coordinates:
            let center_unprojected = ui_from_world_3d * center.extend(1.0);
            if center_unprojected.w < 0.0 {
                continue; // behind camera eye
            }
            let center_in_scene: glam::Vec2 = center_unprojected.xy() / center_unprojected.w;
            let ui_from_scene_pos =
                |pos: glam::Vec2| ui_from_scene.transform_pos(egui::pos2(pos.x, pos.y));
            let center_in_ui = ui_from_scene_pos(center_in_scene);

            // The radius and its cap are measured in ui points,
            // because `ui_from_scene` may scale x and y differently.
            let mut radius_in_ui = f32::INFINITY;

            // Estimate the radius so we are unlikely to exceed the projected box:
            for radius_vec in [
                *half_extent_u,
                -*half_extent_u,
                *half_extent_v,
                -*half_extent_v,
            ] {
                let axis_end_in_scene = ui_from_world_3d.project_point3(*center + radius_vec).xy();
                let axis_radius = center_in_ui.distance(ui_from_scene_pos(axis_end_in_scene));
                radius_in_ui = radius_in_ui.min(axis_radius);
            }

            radius_in_ui *= 0.75; // Shrink a bit

            let max_radius = 0.5 * ui_from_scene.to().size().min_elem();
            radius_in_ui = radius_in_ui.min(max_radius);

            let rect =
                egui::Rect::from_center_size(center_in_ui, egui::Vec2::splat(2.0 * radius_in_ui));

            re_ui::loading_indicator::paint_loading_indicator_inside(
                ui,
                egui::Align2::CENTER_CENTER,
                rect,
                1.0,
                None,
                reason,
            );
        }
    }
}

/// UI for the debug-build-only bounding box controls.
#[cfg(debug_assertions)]
pub fn bbox_debug_ui(ui: &mut egui::Ui, state: &SpatialViewState) {
    let mut show_smoothed_bbox = state.show_smoothed_bbox.load(Relaxed);
    if ui
        .checkbox(&mut show_smoothed_bbox, "Smoothed bbox")
        .changed()
    {
        state.show_smoothed_bbox.store(show_smoothed_bbox, Relaxed);
        // The view may have rendered already; schedule another frame to consume the action in its `ui`.
        ui.ctx().request_repaint();
    }

    let mut show_per_entity_bbox = state.show_per_entity_bbox.load(Relaxed);
    if ui
        .checkbox(&mut show_per_entity_bbox, "Per-entity bboxes")
        .changed()
    {
        state
            .show_per_entity_bbox
            .store(show_per_entity_bbox, Relaxed);
        // The view may have rendered already; schedule another frame to consume the action in its `ui`.
        ui.ctx().request_repaint();
    }

    ui.debug_only_badge();
}

/// Checks the view coordinates of a view and replaces them with a default if they are not valid.
type ViewCoordinatesValidator =
    fn(&mut ViewCoordinates) -> Option<re_viewer_context::ViewerDiagnostic>;

/// Returns the `axes` of the view's [`SpatialInformation`] after `validator`, together with the
/// report of `validator` if there is one.
pub fn validate_view_coordinates(
    ctx: &re_viewer_context::ViewContext<'_>,
    validator: ViewCoordinatesValidator,
) -> Result<
    (ViewCoordinates, Option<re_viewer_context::ViewerDiagnostic>),
    re_viewport_blueprint::ViewPropertyQueryError,
> {
    let property = re_viewport_blueprint::ViewProperty::from_archetype::<SpatialInformation>(ctx);
    let mut coordinates = property.component_or_fallback::<ViewCoordinates>(
        ctx,
        SpatialInformation::descriptor_axes().component,
    )?;
    let report = validator(&mut coordinates);
    Ok((coordinates, report))
}

/// Shows the report of `validator` for the view coordinates of the view as an inline label, if
/// there is one. The view's warning and error button shows the same report.
pub fn view_coordinates_ui(
    ctx: &re_viewer_context::ViewContext<'_>,
    ui: &mut egui::Ui,
    validator: ViewCoordinatesValidator,
) {
    if let Ok((_, Some(report))) = validate_view_coordinates(ctx, validator) {
        let text = match &report.details {
            Some(details) => re_error::format_with_details(report.summary.clone(), details.clone()),
            None => report.summary.clone(),
        };
        // Wrap in a list item so the label aligns with the property rows above instead of
        // being drawn at the very left edge of the list item scope.
        ui.list_item().interactive(false).show_flat(
            ui,
            re_ui::list_item::CustomContent::new(|ui, _| match report.severity {
                re_viewer_context::ViewerReportSeverity::Warning => {
                    ui.warning_label(text);
                }
                _ => {
                    ui.error_label(text);
                }
            }),
        );
    }
}

/// Transforms `rect` and returns it with a positive size, also when `transform` mirrors an axis.
pub fn transform_rect_unmirrored(
    transform: &egui::emath::RectTransform,
    rect: egui::Rect,
) -> egui::Rect {
    let rect = transform.transform_rect(rect);
    egui::Rect::from_two_pos(rect.min, rect.max)
}

/// Draws the origin axes gizmo of a spatial view.
pub fn draw_origin_axes(
    tokens: &re_ui::DesignTokens,
    line_builder: &mut re_renderer::LineDrawableBuilder<'_>,
    state: &mut SpatialViewState,
    axes: Axes,
) {
    let axis_length = 1.0; // The axes are also a measuring stick
    crate::visualizers::add_axis_arrows(
        tokens,
        line_builder,
        glam::Affine3A::IDENTITY,
        None,
        axis_length,
        axes,
        re_renderer::OutlineMaskPreference::NONE,
        re_log_types::Instance::ALL.get(),
    );

    // If we are showing the axes for the space, then add the space origin to the region of interest, but not the scene bounding box.
    state
        .bounding_boxes
        .region_of_interest_current
        .extend(glam::Vec3::ZERO);
}

/// Draws the enabled bounding boxes for a spatial view.
pub fn draw_bounding_boxes(
    tokens: &re_ui::DesignTokens,
    line_builder: &mut re_renderer::LineDrawableBuilder<'_>,
    state: &SpatialViewState,
) {
    // TODO(andreas): Make configurable. Could pick up default radius for this view?
    let box_line_radius = re_renderer::Size(*Radius::default().0);

    // TODO(andreas): Make this an enum so the user can choose between showing
    // the bounding box (all entities), the region of interest, or per-entity bounding boxes.
    if state.show_bounding_box {
        line_builder
            .batch("scene_bbox_current")
            .add_box_outline(&state.bounding_boxes.current)
            .map(|lines| lines.radius(box_line_radius).color(tokens.frustum_color));
    }

    if state.show_smoothed_bbox.load(Relaxed) {
        line_builder
            .batch("scene_region_of_interest_smoothed")
            .add_box_outline(&state.bounding_boxes.region_of_interest_smoothed)
            .map(|lines| lines.radius(box_line_radius).color(tokens.frustum_color));
    }

    if state.show_per_entity_bbox.load(Relaxed) {
        let mut batch = line_builder.batch("per_entity_regions_of_interest");
        #[expect(clippy::iter_over_hash_type)] // Draw order of lines isn't important.
        for region_of_interest in state.bounding_boxes.region_of_interest_per_entity.values() {
            batch
                .add_box_outline(region_of_interest)
                .map(|lines| lines.radius(box_line_radius).color(egui::Color32::YELLOW));
        }
    }
}
