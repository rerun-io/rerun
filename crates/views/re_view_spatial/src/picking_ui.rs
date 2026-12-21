use egui::NumExt as _;
use re_chunk_store::MissingChunkReporter;
use re_data_ui::{DataUi as _, item_ui};
use re_log_types::Instance;
use re_renderer::ViewPickingConfiguration;
use re_ui::list_item::{PropertyContent, list_item_scope};
use re_ui::{ContextExt as _, SHOW_EXTRAS_MODIFIER, UiExt as _};
use re_view::TextureInteractionId;
use re_viewer_context::{
    DataResultInteractionAddress, IdentifiedViewSystem as _, Item, ItemCollection, ItemContext,
    UiLayout, ViewContext, ViewQuery, ViewSystemExecutionError, ViewerContext,
};

use crate::TransformTreeContext;
use crate::visualizers::DepthImageProcessResult;
use crate::{
    PickableRectSourceData, PickableTexturedRect, SpaceKind,
    picking::{PickableUiRect, PickingContext, PickingHitType},
    picking_ui_pixel::{PickedPixelInfo, depth_value_from_gpu_texture, textured_rect_hover_ui},
    ui::SpatialViewState,
    visualizers::{
        CamerasVisualizer, CamerasVisualizerOutput, DepthImageVisualizer,
        DepthImageVisualizerOutput, EncodedDepthImageVisualizer, EncodedDepthImageVisualizerOutput,
        iter_spatial_data,
    },
};

/// Image tooltips beyond this many are left out, unless [`SHOW_EXTRAS_MODIFIER`] is held.
///
/// Enough to compare a few stacked layers, e.g. an image with its depth and segmentation images,
/// while still leaving most of the view visible.
///
/// Images covered by an opaque image are left out too, and don't count towards this.
const MAX_IMAGE_TOOLTIPS: usize = 4;

/// The gap [`egui::Response::on_hover_ui_at_pointer`] uses, so that all tooltips are spaced alike.
const TOOLTIP_GAP: f32 = 12.0;

pub fn picking(
    ctx: &ViewerContext<'_>,
    missing_chunk_reporter: &MissingChunkReporter,
    picking_context: &PickingContext,
    ui: &egui::Ui,
    mut response: egui::Response,
    state: &mut SpatialViewState,
    system_output: &re_viewer_context::SystemExecutionOutput,
    ui_rects: &[PickableUiRect],
    query: &ViewQuery<'_>,
    spatial_kind: SpaceKind,
) -> Result<(egui::Response, Option<ViewPickingConfiguration>), ViewSystemExecutionError> {
    re_tracing::profile_function!();

    if ui.dragged_id().is_some() {
        state.previous_picking_result = None;
        return Ok((response, None));
    }

    let picking_rect_size = PickingContext::UI_INTERACTION_RADIUS * ui.pixels_per_point();
    // Make the picking rect bigger than necessary so we can use it to counter-act delays.
    // (by the time the picking rectangle is read back, the cursor may have moved on).
    let picking_rect_size = (picking_rect_size * 2.0)
        .ceil()
        .at_least(8.0)
        .at_most(128.0) as u32;

    let picking_config = ViewPickingConfiguration {
        picking_rect: re_renderer::RectInt::from_middle_and_extent(
            picking_context.pointer_in_pixel.as_ivec2(),
            glam::uvec2(picking_rect_size, picking_rect_size),
        ),
        readback_identifier: query.view_id.gpu_readback_id(),
        show_debug_view: ctx.app_options().show_picking_debug_overlay,
    };

    let picking_result = picking_context.pick(
        ctx.render_ctx(),
        query.view_id.gpu_readback_id(),
        state.previous_picking_result.as_ref(),
        iter_pickable_rects(system_output),
        ui_rects,
    );
    state.previous_picking_result = Some(picking_result.clone());

    let view_ctx = ViewContext {
        viewer_ctx: ctx,
        view_id: query.view_id,
        view_class_identifier: spatial_kind.view_class_identifier(),
        space_origin: query.space_origin,
        view_state: &*state,
        query_result: ctx.lookup_query_result(query.view_id),
    };

    let mut hovered_image_items = Vec::new();
    let mut hovered_non_image_items = Vec::new();

    let show_all_image_tooltips = ui.ctx().show_extras();
    let mut num_image_tooltips = 0_usize;
    let mut num_hidden_image_tooltips = 0_usize;

    // Depth at pointer used for projecting rays from a hovered 2D view to corresponding 3D view(s).
    // TODO(#1818): Depth at pointer only works for depth images so far.
    let mut depth_at_pointer = None;

    // We iterate front-to-back, putting foreground hits on top, like layers in Photoshop:
    for (hit_idx, hit) in picking_result.hits.iter().enumerate() {
        let Some(mut instance_path) = hit.instance_path_hash.resolve(ctx.recording()) else {
            // Entity no longer exists in db.
            continue;
        };

        let Some(data_result) = view_ctx
            .query_result
            .tree
            .lookup_result_by_path(instance_path.entity_path.hash())
        else {
            // No data result for this entity means it's no longer on screen.
            continue;
        };

        if !data_result.is_interactive() {
            continue;
        }

        if hit.hit_type == PickingHitType::TexturedRect {
            // We don't support selecting pixels yet.
            instance_path.instance = Instance::ALL;
        }

        if let Some(picked_pixel) = get_pixel_picking_info(system_output, hit) {
            match &picked_pixel.source_data {
                PickableRectSourceData::Image {
                    depth_meter: Some(meter),
                    image,
                } => {
                    let [x, y] = picked_pixel.pixel_coordinates;
                    if let Some(raw_value) = image.get_xyc(x, y, 0) {
                        let raw_value = raw_value.as_f64();
                        let depth_in_meters = raw_value / *meter.0 as f64;
                        depth_at_pointer = Some(depth_in_meters as f32);
                    }
                }
                PickableRectSourceData::Video {
                    depth_meter: Some(meter),
                } => {
                    // For video-decoded depth images, read the depth value back from the GPU.
                    let interaction_id = TextureInteractionId {
                        entity_path: &instance_path.entity_path,
                        interaction_idx: hit_idx as u32,
                    };
                    let [x, y] = picked_pixel.pixel_coordinates;
                    if let Some(raw_value) = depth_value_from_gpu_texture(
                        ctx.egui_ctx(),
                        ctx.render_ctx(),
                        &picked_pixel.texture.texture,
                        &interaction_id,
                        [x, y],
                    ) {
                        let depth_in_meters = raw_value / *meter.0 as f64;
                        depth_at_pointer = Some(depth_in_meters as f32);
                    }
                }
                _ => {}
            }

            response = response.on_hover_cursor(egui::CursorIcon::Crosshair);
            view_ctx.show_view_tooltip(|| {
                if !show_all_image_tooltips
                    && (hit.is_covered || num_image_tooltips >= MAX_IMAGE_TOOLTIPS)
                {
                    num_hidden_image_tooltips += 1;
                    return;
                }
                num_image_tooltips += 1;
                response.clone().on_hover_ui_at_pointer(|ui| {
                    ui.set_max_width(320.0);
                    ui.vertical(|ui| {
                        textured_rect_hover_ui(
                            &ctx.active_recording_store_view_context(),
                            ui,
                            &instance_path,
                            query,
                            spatial_kind,
                            picking_context.camera_plane_from_ui,
                            picked_pixel,
                            hit_idx as _,
                        );
                    });
                });
            });
        } else {
            // Hover ui for everything else
            view_ctx.show_view_tooltip(|| {
                response.clone().on_hover_ui_at_pointer(|ui| {
                    list_item_scope(ui, "spatial_hover", |ui| {
                        hit_ui(ui, hit);
                        item_ui::instance_path_button(
                            &ctx.active_recording_store_view_context(),
                            ui,
                            Some(query.view_id),
                            &instance_path,
                        );
                        instance_path.data_ui(
                            &ctx.active_recording_store_view_context(),
                            ui,
                            UiLayout::Tooltip,
                        );
                    });
                });
            });
        }

        // TODO(andreas): GPU picking doesn't tell us which visualizer produced the result.
        // We need to add the ability to look up the visualizer id when using GPU-based picking.
        let item = Item::DataResult(DataResultInteractionAddress {
            view_id: query.view_id,
            instance_path: instance_path.clone(),
            visualizer: None,
        });

        if hit.hit_type == PickingHitType::TexturedRect {
            hovered_image_items.push(item);
        } else {
            hovered_non_image_items.push(item);
        }
    }

    if num_hidden_image_tooltips > 0 {
        // Show the "more tooltips" popup above the other tooltips, which egui anchors it to.
        let mut tooltip = egui::Tooltip::for_enabled(&response)
            .at_pointer()
            .gap(TOOLTIP_GAP);
        tooltip.popup = tooltip
            .popup
            .align(egui::RectAlign::TOP_START)
            .align_alternatives(&[
                egui::RectAlign::TOP_END,
                egui::RectAlign::BOTTOM_START,
                egui::RectAlign::BOTTOM_END,
            ]);
        tooltip.show(|ui| {
            ui.label(re_format::format_plural_s(
                num_hidden_image_tooltips,
                "more tooltip",
            ));
            let modifier = re_ui::ShortcutText::modifiers(ui.ctx().os(), SHOW_EXTRAS_MODIFIER);
            ui.weak(format!("Hold {modifier} to show all"));
        });
    }

    let hovered_items: Vec<Item> = {
        // Due to how our picking works, if we are hovering a point on top of an RGB and segmentation image,
        // we are actually hovering all three things (RGB, segmentation, point).
        // For the hovering preview (handled above) this is desierable: we want to zoom in on the
        // underlying image(s), even if the mouse slips over a point or some other geometric primitive.
        // However, when clicking we assume the users wants to only select the top-most thing.
        //
        // So we apply the following logic: if the hovered items are a mix of images and non-images,
        // then we only select the non-images on click.

        if !hovered_non_image_items.is_empty() {
            hovered_non_image_items
        } else if !hovered_image_items.is_empty() {
            hovered_image_items
        } else {
            // If we aren't hovering anything, we are hovering the view itself.
            vec![Item::View(query.view_id)]
        }
    };

    // Associate the hovered space with the first item in the hovered item list.
    // If we were to add several, views might render unnecessary additional hints.
    // TODO(andreas): Should there be context if no item is hovered at all? There's no usecase for that today it seems.
    let mut hovered_items =
        ItemCollection::from_items_and_context(hovered_items.into_iter().map(|item| (item, None)));

    if let Some((_, context)) = hovered_items.iter_mut().next() {
        let transforms = system_output
            .context_systems
            .get_and_report_missing::<TransformTreeContext>(missing_chunk_reporter)?;
        *context = Some(match spatial_kind {
            SpaceKind::TwoD => ItemContext::TwoD {
                space_2d_target_frame: transforms.target_frame(),
                pos: picking_context
                    .pointer_in_camera_plane
                    .extend(depth_at_pointer.unwrap_or(f32::INFINITY)),
            },
            SpaceKind::ThreeD => {
                let hovered_point = picking_result.space_position();
                let cameras = system_output.visualizer_data_or_default::<CamerasVisualizerOutput>(
                    CamerasVisualizer::identifier(),
                )?;

                let pinhole_cameras = &cameras.pinhole_cameras;

                ItemContext::ThreeD {
                    space_3d_target_frame: transforms.target_frame(),
                    pos: hovered_point,
                    tracked_entity: state.last_tracked_entity().cloned(),
                    point_in_2d_spaces: pinhole_cameras
                        .iter()
                        .map(|cam| {
                            (
                                cam.pinhole_child_frame_id,
                                hovered_point.map(|pos| cam.project_onto_2d(pos)),
                            )
                        })
                        .collect(),
                }
            }
        });
    }

    ctx.handle_select_hover_drag_interactions(&response, hovered_items, false);

    Ok((response, Some(picking_config)))
}

fn iter_pickable_rects(
    system_output: &re_viewer_context::SystemExecutionOutput,
) -> impl Iterator<Item = &PickableTexturedRect> {
    iter_spatial_data(system_output).flat_map(|data| data.pickable_rects.iter())
}

/// If available, finds pixel info for a picking hit.
///
/// Returns `None` for error placeholder since we generally don't want to zoom into those.
fn get_pixel_picking_info(
    system_output: &re_viewer_context::SystemExecutionOutput,
    hit: &crate::picking::PickingRayHit,
) -> Option<PickedPixelInfo> {
    let depth_visualizer_output = system_output
        .visualizer_data::<DepthImageVisualizerOutput>(DepthImageVisualizer::identifier())
        .ok()?;
    let encoded_depth_visualizer_output = system_output
        .visualizer_data::<EncodedDepthImageVisualizerOutput>(
            EncodedDepthImageVisualizer::identifier(),
        )
        .ok()?;

    if hit.hit_type == PickingHitType::TexturedRect {
        iter_pickable_rects(system_output)
            .find(|i| i.ent_path.hash() == hit.instance_path_hash.entity_path_hash)
            .and_then(|picked_rect| {
                if matches!(picked_rect.source_data, PickableRectSourceData::Placeholder) {
                    return None;
                }

                let pixel_coordinates = hit
                    .instance_path_hash
                    .instance
                    .to_2d_image_coordinate(picked_rect.resolution()[0]);

                Some(PickedPixelInfo {
                    source_data: picked_rect.source_data.clone(),
                    texture: picked_rect.textured_rect.colormapped_texture.clone(),
                    pixel_coordinates,
                })
            })
    } else if let Some(DepthImageProcessResult {
        image_info,
        depth_meter,
        colormap,
    }) = depth_visualizer_output
        .and_then(|depth_images| {
            depth_images
                .depth_cloud_entities
                .get(&hit.instance_path_hash.entity_path_hash)
        })
        .or_else(|| {
            let depth_images = encoded_depth_visualizer_output?;
            depth_images
                .depth_cloud_entities
                .get(&hit.instance_path_hash.entity_path_hash)
        })
    {
        let width = image_info
            .as_ref()
            .map(|i| i.width())
            .unwrap_or_else(|| colormap.width_height()[0]);
        let pixel_coordinates = hit
            .instance_path_hash
            .instance
            .to_2d_image_coordinate(width);
        let source_data = if let Some(image) = image_info {
            PickableRectSourceData::Image {
                image: image.clone(),
                depth_meter: Some(*depth_meter),
            }
        } else {
            PickableRectSourceData::Video {
                depth_meter: Some(*depth_meter),
            }
        };
        Some(PickedPixelInfo {
            source_data,
            texture: colormap.clone(),
            pixel_coordinates,
        })
    } else {
        None
    }
}

fn hit_ui(ui: &mut egui::Ui, hit: &crate::picking::PickingRayHit) {
    if hit.hit_type == PickingHitType::GpuPickingResult {
        let glam::Vec3 { x, y, z } = hit.space_position;
        ui.list_item_flat_noninteractive(PropertyContent::new("Hover position").value_fn(
            |ui, _| {
                ui.add(egui::Label::new(format!("[{x:.5}, {y:.5}, {z:.5}]")).extend());
            },
        ));
    }
}
