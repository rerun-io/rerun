use egui::emath::RectTransform;
use egui::{Align2, Pos2, Rect, Shape, pos2, vec2};
use re_chunk_store::MissingChunkReporter;
use re_log::ResultExt as _;
use re_math::IsoTransform;
use re_mirror::Mirror;
use re_plot::RulersLayout;
use re_renderer::LineDrawableBuilder;
use re_renderer::view_builder::{TargetConfiguration, ViewBuilder};
use re_sdk_types::blueprint::archetypes::{
    Background, NearClipPlane, Rulers, SpatialInformation, VisualBounds2D,
};
use re_sdk_types::blueprint::components::{self as blueprint_components, BoundsFit, Enabled};
use re_sdk_types::components::{Name, ViewCoordinates, Visible};
use re_sdk_types::encodings::ViewDir;
use re_sdk_types::{Archetype as _, archetypes};
use re_tf::{TransformFrameIdHash, image_view_coordinates};
use re_ui::{ContextExt as _, Help, MouseButtonText, UiExt as _};
use re_view::controls::DRAG_PAN2D_BUTTON;
use re_viewer_context::{
    ItemContext, QueryContext, ViewClassExt as _, ViewContext, ViewQuery, ViewSystemExecutionError,
    ViewerContext, ViewerDiagnostic, ViewerReportSeverity, gpu_bridge, typed_fallback_for,
};
use re_viewport_blueprint::ViewProperty;

use super::eye::Eye;
use super::ui::{create_labels, draw_bounding_boxes, draw_origin_axes};
use crate::SpaceKind;
use crate::contexts::TransformTreeContext;
use crate::ui::{
    LabelExtent2D, LabelPlacement, ScreenSpace2D, SpatialViewState, transform_rect_unmirrored,
    validate_view_coordinates,
};
use crate::visualizers::{Axes, collect_ui_labels};
use crate::{Pinhole, SpatialView2D};
// ---

/// Stores what the view shows for next frame's visualizers. Returns whether it changed.
fn store_screen_space_2d(state: &mut SpatialViewState, screen_space: ScreenSpace2D) -> bool {
    let ScreenSpace2D {
        pixels_per_scene_unit,
        viewport_size: view_size_in_points,
        visible_scene_rect,
    } = screen_space;
    // Degenerate visual bounds give NaN, which never equals itself and would repaint forever.
    let screen_space = (pixels_per_scene_unit.is_finite()
        && view_size_in_points.is_finite()
        && visible_scene_rect.is_finite())
    .then_some(screen_space);
    if state.screen_space_2d == screen_space {
        return false;
    }
    state.screen_space_2d = screen_space;
    true
}

/// Returns painted label anchors in scene coordinates and areas in UI points.
///
/// Leaves out labels with non-finite values.
fn label_extents_2d(
    placements: &[LabelPlacement],
    ui_from_scene: &RectTransform,
) -> Vec<LabelExtent2D> {
    let scene_from_ui = ui_from_scene.inverse();
    // Match UI offset axes to scene axes.
    let axis_signs = vec2(
        ui_from_scene.scale().x.signum(),
        ui_from_scene.scale().y.signum(),
    );

    placements
        .iter()
        .map(|placement| LabelExtent2D {
            anchor: scene_from_ui.transform_pos(placement.anchor),
            offset: Rect::from_two_pos(
                ((placement.rect.min - placement.anchor) * axis_signs).to_pos2(),
                ((placement.rect.max - placement.anchor) * axis_signs).to_pos2(),
            ),
        })
        .filter(|extent| extent.anchor.is_finite() && extent.offset.is_finite())
        .collect()
}

/// Returns whether two label extent lists differ by more than half a UI point.
fn label_extents_differ(
    a: &[LabelExtent2D],
    b: &[LabelExtent2D],
    ui_from_scene: &RectTransform,
) -> bool {
    const TOLERANCE_POINTS: f32 = 0.5;
    let points_per_scene_unit = ui_from_scene.scale().abs();

    a.len() != b.len()
        || std::iter::zip(a, b).any(|(a, b)| {
            let anchor_points = (a.anchor - b.anchor) * points_per_scene_unit;
            let min_points = a.offset.min - b.offset.min;
            let max_points = a.offset.max - b.offset.max;
            [anchor_points, min_points, max_points]
                .iter()
                .any(|delta| TOLERANCE_POINTS < delta.abs().max_elem())
        })
}

/// Pan and zoom, and return the current transform and the bounds of the scene content.
fn ui_from_scene(
    ctx: &ViewContext<'_>,
    response: &egui::Response,
    view_state: &mut SpatialViewState,
    bounds_property: &ViewProperty,
    mirror: Mirror,
) -> (RectTransform, Rect) {
    view_state.fit_2d = bounds_property
        .component_or_fallback::<BoundsFit>(ctx, VisualBounds2D::descriptor_fit().component)
        .ok_or_log_error_once()
        .unwrap_or_default();

    let content_bounds = view_state.content_bounds_2d();

    let scene_bbox = &view_state.bounding_boxes.current;
    let content_size = (scene_bbox.is_finite() && !scene_bbox.is_nothing()).then(|| {
        let size = scene_bbox.size();
        vec2(size.x, size.y)
    });

    let (bounds, ui_from_scene) = re_view::pan_zoom_visual_bounds_2d(
        ctx,
        response,
        bounds_property,
        content_bounds,
        content_size,
        mirror,
    );

    // The view state keeps the bounds for `preferred_tile_aspect_ratio`.
    view_state.visual_bounds_2d = Some(bounds);

    (ui_from_scene, content_bounds)
}

/// Validates the view coordinates of a 2D view, and overwrites them with image coordinates if
/// X does not point left or right, or Y does not point up or down.
pub fn view_coordinates_validator_2d(
    coordinates: &mut ViewCoordinates,
) -> Option<ViewerDiagnostic> {
    if is_valid_view_coordinates_2d(*coordinates) {
        return None;
    }

    let invalid = *coordinates;
    *coordinates = image_view_coordinates();
    Some(ViewerDiagnostic {
        severity: ViewerReportSeverity::Error,
        summary: "Invalid view coordinates for a 2D view".to_owned(),
        details: Some(format!(
            "In a 2D view, X points left or right and Y points up or down (found {}).\n\
                Falling back to the default ({}).",
            invalid.describe(),
            coordinates.describe()
        )),
    })
}

/// Returns whether X points left or right and Y points up or down.
pub fn is_valid_view_coordinates_2d(coordinates: ViewCoordinates) -> bool {
    let [x, y, _] = *coordinates.0;
    matches!(x, ViewDir::Left | ViewDir::Right) && matches!(y, ViewDir::Up | ViewDir::Down)
}

/// Returns which axes a 2D view with these view coordinates mirrors, compared to image
/// coordinates where X points right and Y points down.
fn mirrored_axes(coordinates: ViewCoordinates) -> Mirror {
    let [x, y, _] = *coordinates.0;
    Mirror::new(egui::Vec2b::new(x == ViewDir::Left, y == ViewDir::Up))
}

/// The view coordinates a 2D view offers in its selection panel, each with the kind of data
/// that commonly uses it.
///
/// Z is chosen so that each system is right-handed. A 2D view ignores Z.
const VIEW_COORDINATES_2D: [(ViewCoordinates, Option<&str>); 4] = {
    use ViewDir::{Back, Down, Forward, Left, Right, Up};
    [
        (ViewCoordinates::new(Right, Down, Forward), Some("Images")),
        (ViewCoordinates::new(Right, Up, Back), Some("Plots")),
        (ViewCoordinates::new(Left, Down, Back), None),
        (ViewCoordinates::new(Left, Up, Forward), None),
    ]
};

/// Describes the X and Y directions of `coordinates`, e.g. "X right, Y down".
fn describe_view_coordinates_2d(coordinates: ViewCoordinates) -> String {
    let [x, y, _] = *coordinates.0;
    format!(
        "X {}, Y {}",
        x.long().to_lowercase(),
        y.long().to_lowercase()
    )
}

/// Drop-down over the four valid 2D view coordinates, for the `axes` of [`SpatialInformation`].
fn view_coordinates_2d_ui(ctx: &ViewContext<'_>, ui: &mut egui::Ui, property: &ViewProperty) {
    let Ok(current) = property.component_or_fallback::<ViewCoordinates>(
        ctx,
        SpatialInformation::descriptor_axes().component,
    ) else {
        ui.error_label("Failed to query axes component");
        return;
    };

    let [current_x, current_y, _] = *current.0;
    let is_current = |option: ViewCoordinates| {
        let [x, y, _] = *option.0;
        x == current_x && y == current_y
    };
    let selected_text = if VIEW_COORDINATES_2D.iter().any(|(c, _)| is_current(*c)) {
        describe_view_coordinates_2d(current)
    } else {
        "Invalid".to_owned()
    };

    let mut selected = None;
    egui::ComboBox::from_id_salt(("viewcoordinates_2d", ctx.view_id))
        .selected_text(selected_text)
        .show_ui(ui, |ui| {
            for (option, used_by) in VIEW_COORDINATES_2D {
                let mut item = re_ui::ComboItem::new(describe_view_coordinates_2d(option))
                    .selected(is_current(option));
                if let Some(used_by) = used_by {
                    item = item.value(egui::RichText::new(used_by).color(ui.tokens().text_subdued));
                }
                if ui.add(item).clicked() {
                    selected = Some(option);
                }
            }
        });

    if let Some(selected) = selected
        && !is_current(selected)
    {
        property.save_blueprint_component(
            ctx.viewer_ctx,
            &SpatialInformation::descriptor_axes(),
            &selected,
        );
    }
}

/// Shows the [`SpatialInformation`] view property of a 2D view, with an `axes` editor that only
/// offers directions a 2D view supports.
pub fn spatial_information_ui_2d(ctx: &ViewContext<'_>, ui: &mut egui::Ui) {
    let property = ViewProperty::from_archetype::<SpatialInformation>(ctx);
    re_view::view_property_ui_with_custom_editors::<SpatialInformation>(
        ctx,
        ui,
        &[re_view::CustomComponentEditor {
            component: SpatialInformation::descriptor_axes().component,
            editor: &|ui| view_coordinates_2d_ui(ctx, ui, &property),
        }],
    );
}

pub fn help(os: egui::os::OperatingSystem) -> Help {
    let egui::InputOptions { zoom_modifier, .. } = egui::InputOptions::default(); // This is OK, since we don't allow the user to change this modifier.

    Help::new("2D view")
        .docs_link("https://rerun.com/docs/reference/types/views/spatial2d_view")
        .control("Pan", MouseButtonText::drag(DRAG_PAN2D_BUTTON))
        .control(
            "Zoom",
            re_ui::ShortcutText::modifiers_and(os, zoom_modifier, "scroll"),
        )
        .control("Reset view", "double-click")
}

/// Create the outer 2D view, which consists of a scrollable region
impl SpatialView2D {
    pub fn view_2d(
        &self,
        ctx: &ViewerContext<'_>,
        missing_chunk_reporter: &MissingChunkReporter,
        ui: &mut egui::Ui,
        state: &mut SpatialViewState,
        query: &ViewQuery<'_>,
        mut system_output: re_viewer_context::SystemExecutionOutput,
    ) -> Result<re_viewer_context::ViewClassUiOutput, ViewSystemExecutionError> {
        re_tracing::profile_function!();

        if ui.available_size().min_elem() <= 0.0 {
            return Ok(Default::default());
        }

        // TODO(emilk): some way to visualize the resolution rectangle of the pinhole camera (in case there is no image logged).
        let transforms = system_output
            .context_systems
            .get_and_report_missing::<TransformTreeContext>(missing_chunk_reporter)?;
        let view_target_frame = transforms.target_frame();
        state.pinhole_at_origin =
            transforms
                .pinhole_tree_root_info(view_target_frame)
                .map(|pinhole_at_root| {
                    let pinhole = &pinhole_at_root.pinhole_projection;

                    let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
                    let query_ctx = QueryContext {
                        view_ctx: &view_ctx,
                        target_entity_path: query.space_origin,
                        instruction_id: None,
                        archetype_name: Some(archetypes::Pinhole::name()),
                        query: query.latest_at_query(),
                        annotation_context: None,
                    };
                    Pinhole {
                        image_from_camera: pinhole.image_from_camera.0.into(),
                        resolution: pinhole
                            .resolution
                            .unwrap_or_else(|| {
                                typed_fallback_for(
                                    &query_ctx,
                                    archetypes::Pinhole::descriptor_resolution().component,
                                )
                            })
                            .into(),
                    }
                });

        let mut view_ui_output = re_viewer_context::ViewClassUiOutput::default();

        let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);

        let (view_coordinates, report) =
            validate_view_coordinates(&view_ctx, view_coordinates_validator_2d)?;
        if let Some(report) = report {
            view_ui_output = view_ui_output.with_report(report);
        }
        let mirror = mirrored_axes(view_coordinates);

        let rulers = {
            let property = ViewProperty::from_archetype::<Rulers>(&view_ctx);
            let visible = **property.component_or_fallback::<Visible>(
                &view_ctx,
                Rulers::descriptor_visible().component,
            )?;
            if visible {
                let name_x = property.component_or_fallback::<Name>(
                    &view_ctx,
                    Rulers::descriptor_name_x().component,
                )?;
                let name_y = property.component_or_fallback::<Name>(
                    &view_ctx,
                    Rulers::descriptor_name_y().component,
                )?;
                Some(re_plot::Rulers::new(
                    ui.make_persistent_id(("rulers", query.view_id)),
                    name_x.as_str(),
                    name_y.as_str(),
                    mirror,
                ))
            } else {
                None
            }
        };

        let full_rect = ui.available_rect_before_wrap();
        let rulers_layout = rulers.and_then(|rulers| rulers.layout(ui, full_rect));
        let content_rect = rulers_layout
            .as_ref()
            .map_or(full_rect, RulersLayout::content_rect);
        let response = ui.allocate_rect(content_rect, egui::Sense::click_and_drag());
        let painter = ui.painter_at(response.rect);
        let ui_rect = response.rect;

        let bounds_property = ViewProperty::from_archetype::<VisualBounds2D>(&view_ctx);
        let clip_property = ViewProperty::from_archetype::<NearClipPlane>(&view_ctx);

        // Convert ui coordinates to/from scene coordinates.
        let (ui_from_scene, content_bounds) = {
            let mut new_state = state.clone();
            let result = ui_from_scene(
                &view_ctx,
                &response,
                &mut new_state,
                &bounds_property,
                mirror,
            );

            *state = new_state;

            result
        };
        let scene_from_ui = ui_from_scene.inverse();

        // Visualizers already ran this frame, so a change needs another frame.
        let screen_space = ScreenSpace2D {
            pixels_per_scene_unit: ui.ctx().pixels_per_point()
                * ui_from_scene.scale().abs().max_elem(),
            viewport_size: response.rect.size(),
            visible_scene_rect: transform_rect_unmirrored(&scene_from_ui, response.rect),
        };
        if store_screen_space_2d(state, screen_space) {
            ui.request_repaint();
        }

        let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
        let near_clip_plane: blueprint_components::NearClipPlane = clip_property
            .component_or_fallback(
                &view_ctx,
                NearClipPlane::descriptor_near_clip_plane().component,
            )
            .ok_or_log_error()
            .unwrap_or_default();

        // TODO(andreas): Use the same eye & transformations as in `setup_target_config`.
        let eye = Eye {
            world_from_rub_view: IsoTransform::IDENTITY,
            fov_y: None,
        };

        // Don't let clipping plane become zero
        let near_clip_plane = f32::max(f32::MIN_POSITIVE, *near_clip_plane.0);

        let Ok(mut target_config) = setup_target_config(
            ctx.render_mode(),
            &painter,
            ui_rect,
            &scene_from_ui,
            content_bounds,
            near_clip_plane,
            &query.space_origin.to_string(),
            query.highlights.any_outlines(),
            state.pinhole_at_origin.as_ref(),
        ) else {
            return Ok(view_ui_output);
        };

        // Create labels now since their shapes participate are added to scene.ui for picking.
        let (label_shapes, label_ui_rects, label_placements) = create_labels(
            &collect_ui_labels(&system_output),
            ui_from_scene,
            ui2d_from_world(&target_config, ui_rect),
            target_config.view_from_world,
            ui,
            &query.highlights,
            SpaceKind::TwoD,
        );
        if response.double_clicked() {
            // Clear label extents from the previous framing when resetting bounds.
            state.label_extents_2d.clear();
        } else {
            let label_extents = label_extents_2d(&label_placements, &ui_from_scene);
            if label_extents_differ(&state.label_extents_2d, &label_extents, &ui_from_scene) {
                state.label_extents_2d = label_extents;
                ui.request_repaint();
            }
        }

        let picking_config = if let Some(pointer_pos_ui) = response.hover_pos() {
            let picking_context = crate::picking::PickingContext::new(
                pointer_pos_ui,
                scene_from_ui,
                ui.pixels_per_point(),
                &eye,
            );
            let (_response, picking_config) = crate::picking_ui::picking(
                ctx,
                missing_chunk_reporter,
                &picking_context,
                ui,
                response,
                state,
                &system_output,
                &label_ui_rects,
                query,
                SpaceKind::TwoD,
            )?;
            picking_config
        } else {
            state.previous_picking_result = None;
            None
        };
        target_config.picking_config = picking_config;

        let mut view_builder = ViewBuilder::new(
            ctx.render_ctx(),
            target_config,
            query.view_id.render_view_id(),
        )?;

        let (show_axes, show_bounding_box) = {
            let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
            let information_property =
                ViewProperty::from_archetype::<SpatialInformation>(&view_ctx);
            let show_axes = **information_property.component_or_fallback::<Enabled>(
                &view_ctx,
                SpatialInformation::descriptor_show_axes().component,
            )?;
            let show_bounding_box = **information_property.component_or_fallback::<Enabled>(
                &view_ctx,
                SpatialInformation::descriptor_show_bounding_box().component,
            )?;
            (show_axes, show_bounding_box)
        };
        state.show_bounding_box = show_bounding_box;

        let mut line_builder = LineDrawableBuilder::new(ctx.render_ctx());

        if show_axes {
            draw_origin_axes(ctx.tokens(), &mut line_builder, state, Axes::Xy);
        }
        draw_bounding_boxes(ctx.tokens(), &mut line_builder, state);

        for draw_data in system_output.drain_draw_data() {
            view_builder.queue_draw(ctx.render_ctx(), draw_data)?;
        }
        view_builder.queue_draw(ctx.render_ctx(), line_builder.into_draw_data()?)?;

        let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
        let background = ViewProperty::from_archetype::<Background>(&view_ctx);
        let (background_drawable, clear_color) =
            crate::configure_background(&view_ctx, &background)?;
        if let Some(background_drawable) = background_drawable {
            view_builder.queue_draw(ctx.render_ctx(), background_drawable)?;
        }

        // ------------------------------------------------------------------------

        // Draw a re_renderer driven view.
        // Camera & projection are configured to ingest space coordinates directly.
        painter.add(gpu_bridge::new_renderer_callback(
            view_builder,
            ui_rect,
            clear_color,
        ));

        if state.bounding_boxes.current.is_nothing() && !system_output.any_missing_chunks() {
            // At this point, all visualizers ran and should've updated bounding boxes.
            // Show an overlay if nothing was visualized.
            ui.scope_builder(egui::UiBuilder::new().max_rect(ui_rect), |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label("No data available.");
                });
            });
        }

        // Make sure to _first_ draw the selected, and *then* the hovered context on top!
        for selected_context in ctx.selection_state().selection_item_contexts() {
            painter.extend(show_projections_from_3d_space(
                ui,
                view_target_frame,
                &ui_from_scene,
                selected_context,
                ui.selection_stroke().color,
            ));
        }
        if let Some(hovered_context) = ctx.selection_state().hovered_item_context() {
            painter.extend(show_projections_from_3d_space(
                ui,
                view_target_frame,
                &ui_from_scene,
                hovered_context,
                ui.hover_stroke().color,
            ));
        }

        // Add egui-rendered loading indicators on top of re_renderer content:
        crate::ui::paint_loading_indicators(ui, ui_from_scene, &eye, &system_output);

        // Add egui-rendered labels on top of everything else:
        painter.extend(label_shapes);

        if let Some(rulers_layout) = rulers_layout {
            rulers_layout.paint(ui, &ui_from_scene);
        }

        Ok(view_ui_output)
    }
}

fn setup_target_config(
    render_mode: re_renderer::RenderMode,
    egui_painter: &egui::Painter,
    ui_rect: Rect,
    scene_from_ui: &RectTransform,
    content_bounds: Rect,
    near_clip_plane: f32,
    space_name: &str,
    any_outlines: bool,
    scene_pinhole: Option<&Pinhole>,
) -> anyhow::Result<TargetConfiguration> {
    // ⚠️ When changing this code, make sure to run `tests/rust/test_pinhole_projection`.

    let mirror = Mirror::from_transform(scene_from_ui);
    let scene_bounds = mirror.flip_rect(*scene_from_ui.to());

    // TODO(#1025):
    // The camera setup is done in a way that works well with the way we inverse pinhole camera transformations right now.
    // This has a lot of issues though, mainly because we pretend that the 2D plane has a defined depth.
    // * very bad depth precision as we limit the depth range from 0 to focal_length_in_pixels
    // * depth values in depth buffer are almost non-sensical and can't be used easily for picking
    // * 2D rendering can use depth buffer for layering only in a very limited way
    //
    // Instead we should treat 2D objects as pre-projected with their depth information already lost.
    //
    // We would define two cameras then:
    // * an orthographic camera for handling 2D rendering
    // * a perspective camera *at the origin* for 3D rendering
    // Both share the same view-builder and the same viewport transformation but are independent otherwise.

    let pinhole = if let Some(scene_pinhole) = scene_pinhole {
        // The user has a pinhole, and we may want to project 3D stuff into this 2D space,
        // and we want to use that pinhole projection to do so.
        *scene_pinhole
    } else {
        // The user didn't pick a pinhole, but we still set up a 3D projection.
        // So we just pick _any_ pinhole camera, but we pick a "plausible" one so that
        // it is similar to real-life pinhole cameras, so that we get similar scales and precision.
        let focal_length = 1000.0; // Whatever, but small values can cause precision issues, noticeable on rectangle corners.
        let principal_point = placeholder_principal_point(content_bounds);
        let resolution = glam::Vec2::splat(1000.0); // Whatever
        Pinhole {
            image_from_camera: glam::Mat3::from_cols(
                glam::vec3(focal_length, 0.0, 0.0),
                glam::vec3(0.0, focal_length, 0.0),
                principal_point.extend(1.0),
            ),
            resolution,
        }
    };
    let pinhole_rect = Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(pinhole.resolution.x, pinhole.resolution.y),
    );

    let focal_length = pinhole.focal_length_in_pixels();

    // The image-plane transform in `re_tf` uses the harmonic mean of the inverse focal lengths
    // for depth scaling. The virtual camera must use its reciprocal to cancel that scale.
    //
    // TODO(andreas): `re_tf` represents crossing a pinhole as an affine image-plane transform,
    // conflating projecting 3D into 2D with embedding 2D on a display plane in 3D.
    // We should preserve these distinct semantics in `re_tf` instead.
    let focal_length = f32::midpoint(focal_length.x, focal_length.y);
    let vertical_fov = 2.0 * (0.5 * pinhole.resolution.y / focal_length).atan();

    let projection_from_view = re_renderer::view_builder::Projection::Perspective {
        vertical_fov,
        near_plane_distance: near_clip_plane * focal_length / 500.0, // TODO(#8373): The need to scale this by 500 is quite hacky.
        aspect_ratio: pinhole.aspect_ratio(),
    };

    // Position the camera looking straight at the principal point:
    let view_from_world = re_math::IsoTransform::look_at_rh(
        pinhole.principal_point().extend(-focal_length),
        pinhole.principal_point().extend(0.0),
        -glam::Vec3::Y,
    )
    .ok_or_else(|| anyhow::format_err!("Failed to compute camera transform for 2D view."))?;

    // "pan-and-scan" to look at a particular part (scene_bounds) of the scene (pinhole_rect).
    let mut viewport_transformation = re_renderer::RectTransform {
        region: re_render_rect_from_egui_rect(pinhole_rect),
        region_of_interest: re_render_rect_from_egui_rect(scene_bounds),
    };

    // We want to look at the center of the scene bounds,
    // but we set up the camera to look at the principal point,
    // so we need to translate the view camera to compensate for that.
    // Keeping both rectangles in scene coordinates preserves `f32` precision for tiny scene bounds.
    let image_center = 0.5 * pinhole.resolution;
    viewport_transformation.region.min += pinhole.principal_point() - image_center;

    // ----------------------

    let pixels_per_point = egui_painter.ctx().pixels_per_point();
    let resolution_in_pixel = gpu_bridge::viewport_resolution_in_pixels(ui_rect, pixels_per_point);
    anyhow::ensure!(0 < resolution_in_pixel[0] && 0 < resolution_in_pixel[1]);

    Ok({
        let name = space_name.into();
        TargetConfiguration {
            name,
            render_mode,
            resolution_in_pixel,
            view_from_world,
            projection_from_view,
            viewport_transformation,
            mirror,
            pixels_per_point,
            outline_config: any_outlines.then(|| re_view::outline_config(egui_painter.ctx())),
            blend_with_background: re_renderer::BlendWithBackground::No,
            picking_config: None,
        }
    })
}

/// Returns the principal point for the placeholder camera in a 2D view without a pinhole.
///
/// On each axis, content at least `DEFAULT / STEP_PER_SIZE` wide uses `DEFAULT`.
/// Smaller content uses the grid point closest to the content center.
/// The grid starts at zero and its step is `STEP_PER_SIZE` times the content size,
/// rounded up to a power of two.
/// This keeps camera-relative positions small enough for useful `f32` precision
/// while limiting how often the camera moves as the content changes.
/// A non-finite content size or grid point uses `DEFAULT`.
fn placeholder_principal_point(content_bounds: Rect) -> glam::Vec2 {
    // The center of the placeholder camera's 1000-unit resolution.
    // The exact value is a chosen default.
    const DEFAULT: f32 = 500.0;

    // This ratio trades precision within small content against how often the camera moves.
    // The exact value is a chosen tradeoff.
    const STEP_PER_SIZE: f32 = 1024.0;

    let anchor_axis = |center: f32, size: f32| {
        if !size.is_finite() || DEFAULT / STEP_PER_SIZE <= size {
            return DEFAULT;
        }
        let step = (STEP_PER_SIZE * size).log2().ceil().exp2();
        let anchor = (center / step).round() * step;
        if anchor.is_finite() { anchor } else { DEFAULT }
    };

    let center = content_bounds.center();
    let size = content_bounds.size();
    glam::vec2(anchor_axis(center.x, size.x), anchor_axis(center.y, size.y))
}

fn ui2d_from_world(config: &TargetConfiguration, ui_rect: Rect) -> glam::Mat4 {
    let projection_from_view = config
        .projection_from_view
        .projection_from_view(config.resolution_in_pixel);
    let ndc_scale_and_translation = config
        .viewport_transformation
        .to_ndc_scale_and_translation();
    let projection_from_view = ndc_scale_and_translation * projection_from_view;

    // Map NDC to ui coordinates (y axis points down in ui space).
    // The compositor flips the image along the mirrored axes.
    let mirror_sign = config.mirror.sign();
    let ndc_to_ui_scale = glam::vec3(
        mirror_sign.x * ui_rect.width(),
        -mirror_sign.y * ui_rect.height(),
        1.0,
    );
    glam::Mat4::from_translation(glam::vec3(ui_rect.center().x, ui_rect.center().y, 0.0))
        * glam::Mat4::from_scale(0.5 * ndc_to_ui_scale)
        * projection_from_view
        * config.view_from_world.to_mat4()
}

fn re_render_rect_from_egui_rect(rect: egui::Rect) -> re_renderer::RectF32 {
    re_renderer::RectF32 {
        min: glam::vec2(rect.left(), rect.top()),
        extent: glam::vec2(rect.width(), rect.height()),
    }
}

// ------------------------------------------------------------------------

fn show_projections_from_3d_space(
    ui: &egui::Ui,
    target_frame: TransformFrameIdHash,
    ui_from_scene: &RectTransform,
    item_context: &ItemContext,
    circle_fill_color: egui::Color32,
) -> Vec<Shape> {
    let mut shapes = Vec::new();
    if let ItemContext::ThreeD {
        point_in_2d_spaces, ..
    } = item_context
    {
        for (space_2d_root, pos_2d) in point_in_2d_spaces {
            if *space_2d_root == target_frame
                && let Some(pos_2d) = pos_2d
            {
                // User is hovering a 2D point inside a 3D view.
                let pos_in_ui = ui_from_scene.transform_pos(pos2(pos_2d.x, pos_2d.y));
                let radius = 4.0;
                shapes.push(Shape::circle_filled(
                    pos_in_ui,
                    radius + 2.0,
                    ui.visuals().extreme_bg_color,
                ));
                shapes.push(Shape::circle_filled(pos_in_ui, radius, circle_fill_color));

                let text_color = ui.visuals().strong_text_color();
                let text = format!("Depth: {}", re_format::format_f32(pos_2d.z));
                let font_id = egui::TextStyle::Body.resolve(ui.style());
                let galley = ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font_id, text_color));
                let rect = Align2::CENTER_TOP.anchor_rect(Rect::from_min_size(
                    pos_in_ui + vec2(0.0, 5.0),
                    galley.size(),
                ));
                shapes.push(Shape::rect_filled(
                    rect,
                    2.0,
                    ui.visuals().extreme_bg_color.gamma_multiply_u8(196),
                ));
                shapes.push(Shape::galley(rect.min, galley, text_color));
            }
        }
    }
    shapes
}

#[test]
fn test_help_view() {
    re_test_context::TestContext::test_help_view(help);
}
