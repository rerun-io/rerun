//! This crate implements various component editors.
//!
//! The only entry point is [`create_component_ui_registry`], which registers all editors in the component UI registry.
//! This should be called by `re_viewer` on startup.

mod color;
pub mod color_swatch;
mod encoding_uis;
mod entity_path;
mod geo_line_string;
mod image_format;
mod lat_lon;
mod line_strip;
mod map_provider;
mod marker_shape;
mod pinhole;
mod plane3d;
mod radius;
mod resolution;
mod response_utils;
mod table_cells;
mod text_log_columns;
mod time_range;
mod timeline_columns;
mod transform_frame_id;
mod transforms;
mod video_timestamp;
mod view_coordinates;
mod visible_dnd;
mod visual_bounds2d;
mod zoom_level;

use encoding_uis::{
    edit_bool, edit_f32_min_to_max_float, edit_f32_zero_to_max, edit_f32_zero_to_one,
    edit_f64_min_to_max_float, edit_f64_zero_to_max, edit_multiline_string, edit_or_view_vec2d,
    edit_or_view_vec3d, edit_or_view_vec3d_positive, edit_singleline_string,
    edit_singleline_string_on_commit, edit_u32_range, edit_u64_range, edit_ui_points,
    edit_view_enum, edit_view_enum_with_variant_available, edit_view_range1d, view_timestamp,
    view_uuid, view_view_id,
};
use re_sdk_types::ColormapSelection;
use re_sdk_types::blueprint::components::{
    AngularSpeed, BackgroundKind, BoundsFit, Corner2D, Enabled, Eye3DKind, ForceDistance,
    ForceIterations, ForceStrength, GraphLayoutDirection, GridSpacing, LinkAxis,
    LockRangeDuringZoom, MapProvider, NearClipPlane, PointsDisplay, RootContainer, TextLogLayout,
    TooltipMode, TransformEdgeFilter, TransformFrameFilter, ViewDensity, ViewMaximized, Volume,
};
use re_sdk_types::components::{
    AggregationPolicy, AlbedoFactor, AxisLength, Bool, CellSize, Color, DepthMeter, DrawOrder,
    EntryKind, FillMode, FillRatio, Flag, GammaCorrection, GraphType, HalfSize3D,
    ImagePlaneDistance, InterpolationMode, IsKeyframe, LayerName, Length, LinearSpeed,
    MagnificationFilter, MarkerSize, MeshFaceRendering, Name, Opacity, OpticalDensity,
    PointShading, Position2D, Position3D, Range1D, Scale3D, ShowLabels, SphericalHarmonicsDegree,
    StrokeWidth, Text, Thumbnail, Timestamp, TransformRelation, Translation3D, Unit, Url,
    ValueRange, Vector3D, VideoCodec, Visible, VoxelSize,
};
use re_sdk_types::{archetypes, components};
use re_viewer_context::gpu_bridge::colormap_edit_or_view_ui_with_selection;

/// Crates a component ui registry and registers all editors of this crate to it.
///
/// ⚠️ This is supposed to be the only export of this crate.
/// This crate is meant to be a leaf crate in the viewer ecosystem and should only be used by the `re_viewer` crate itself.
pub fn create_component_ui_registry() -> re_viewer_context::ComponentUiRegistry {
    re_tracing::profile_function!();

    let mut registry = re_viewer_context::ComponentUiRegistry::new(re_arrow_ui::arrow_ui);

    // Color components:
    registry.add_singleline_edit_or_view::<Color>(color::edit_rgba32);
    registry.add_singleline_array_edit_or_view::<Color>(color::edit_rgba32_array);
    registry.add_singleline_edit_or_view::<AlbedoFactor>(color::edit_rgba32);

    // 0-inf float components:
    registry.add_singleline_edit_or_view::<AngularSpeed>(edit_f64_min_to_max_float);
    registry.add_singleline_edit_or_view::<AxisLength>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<CellSize>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<DepthMeter>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<FillRatio>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<ForceDistance>(edit_f64_zero_to_max);
    registry.add_singleline_edit_or_view::<GammaCorrection>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<GridSpacing>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<ImagePlaneDistance>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<Length>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<LinearSpeed>(edit_f64_zero_to_max);
    registry.add_singleline_edit_or_view::<MarkerSize>(edit_ui_points);
    registry.add_singleline_edit_or_view::<OpticalDensity>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<NearClipPlane>(edit_f32_zero_to_max);
    registry.add_singleline_edit_or_view::<StrokeWidth>(edit_ui_points);

    // float min-max components:
    registry.add_singleline_edit_or_view::<DrawOrder>(edit_f32_min_to_max_float);
    registry.add_singleline_edit_or_view::<ForceStrength>(edit_f64_min_to_max_float);
    registry.add_singleline_edit_or_view::<components::Scalar>(edit_f64_min_to_max_float);

    // float 0-1 components:
    registry.add_singleline_edit_or_view::<Opacity>(edit_f32_zero_to_one);
    registry.add_singleline_edit_or_view::<Volume>(edit_f32_zero_to_one);

    // integer range components:
    registry.add_singleline_edit_or_view::<ForceIterations>(|ctx, ui, value| {
        edit_u64_range(ctx, ui, value, 1..=5)
    });
    registry.add_singleline_edit_or_view::<SphericalHarmonicsDegree>(|ctx, ui, value| {
        edit_u32_range(ctx, ui, value, 0..=SphericalHarmonicsDegree::MAX)
    });

    // Bool components:
    registry.add_singleline_edit_or_view::<Enabled>(edit_bool);
    registry.add_singleline_edit_or_view::<LockRangeDuringZoom>(edit_bool);
    registry.add_singleline_edit_or_view::<ShowLabels>(edit_bool);
    registry.add_singleline_edit_or_view::<Visible>(edit_bool);

    // `IsKeyframe` is logged data with no blueprint override path, so force
    // read-only: any edit here would have nowhere to flow.
    registry.add_singleline_edit_or_view::<IsKeyframe>(|ctx, ui, value| {
        edit_bool(
            ctx,
            ui,
            &mut re_viewer_context::MaybeMutRef::Ref(value.as_ref()),
        )
    });

    // Date components:
    registry.add_singleline_edit_or_view::<Timestamp>(view_timestamp);

    // Text components:
    registry.add_singleline_edit_or_view::<Text>(edit_singleline_string);
    // The web view loads its URL whenever it changes, so not on every typed character.
    registry.add_singleline_edit_or_view_for_component::<Text>(
        re_sdk_types::blueprint::archetypes::WebViewContent::descriptor_url().component,
        |ctx, ui, _component_descriptor, url| edit_singleline_string_on_commit(ctx, ui, url),
    );
    registry.add_multiline_edit_or_view::<Text>(edit_multiline_string);
    registry.add_singleline_edit_or_view::<Name>(edit_singleline_string);
    registry.add_multiline_edit_or_view::<Name>(edit_multiline_string);
    registry.add_singleline_edit_or_view::<Unit>(edit_singleline_string);
    registry.add_singleline_edit_or_view(transform_frame_id::edit_or_view_transform_frame_id);

    // Enums:
    // TODO(#6974): Enums editors trivial and always the same, provide them automatically!
    registry.add_singleline_edit_or_view::<AggregationPolicy>(edit_view_enum);
    registry.add_singleline_edit_or_view::<BackgroundKind>(edit_view_enum);
    registry.add_singleline_edit_or_view::<BoundsFit>(edit_view_enum);
    registry.add_singleline_edit_or_view::<Corner2D>(edit_view_enum);
    registry.add_singleline_edit_or_view::<MeshFaceRendering>(edit_view_enum);
    registry.add_singleline_edit_or_view::<EntryKind>(edit_view_enum);
    registry.add_singleline_edit_or_view::<Eye3DKind>(edit_view_enum);
    registry.add_singleline_edit_or_view::<FillMode>(edit_view_enum);
    registry.add_singleline_edit_or_view::<GraphLayoutDirection>(edit_view_enum);
    registry.add_singleline_edit_or_view::<GraphType>(edit_view_enum);
    registry.add_singleline_edit_or_view::<InterpolationMode>(edit_view_enum);
    registry.add_singleline_edit_or_view::<LinkAxis>(edit_view_enum);
    registry.add_singleline_edit_or_view::<TextLogLayout>(edit_view_enum);
    registry.add_singleline_edit_or_view::<PointShading>(edit_view_enum);
    registry.add_singleline_edit_or_view::<PointsDisplay>(edit_view_enum);
    registry.add_singleline_edit_or_view::<TooltipMode>(edit_view_enum);
    registry.add_singleline_edit_or_view::<MapProvider>(
        edit_view_enum_with_variant_available::<
            MapProvider,
            crate::map_provider::MapProviderVariantAvailable,
        >,
    );
    registry.add_singleline_edit_or_view::<MagnificationFilter>(edit_view_enum);
    registry.add_singleline_edit_or_view::<TransformEdgeFilter>(edit_view_enum);
    registry.add_singleline_edit_or_view::<TransformFrameFilter>(edit_view_enum);
    registry.add_singleline_edit_or_view::<TransformRelation>(edit_view_enum);
    registry.add_singleline_edit_or_view::<ViewDensity>(edit_view_enum);
    registry.add_singleline_edit_or_view::<VideoCodec>(|ctx, ui, value| {
        // Hack to make this field never editable.
        // Editing the codec rarely makes sense and isn't supported by the visualizer.
        // (to change this we'd have to do a blueprint query, but `VideoStreamCache` needs more context for that
        // and the result is almost certainly just decoding failure)
        edit_view_enum(
            ctx,
            ui,
            &mut re_viewer_context::MaybeMutRef::Ref(value.as_ref()),
        )
    });

    // Vec2 components:
    registry.add_singleline_edit_or_view::<Position2D>(edit_or_view_vec2d);

    // Vec3 components:
    registry.add_singleline_edit_or_view::<HalfSize3D>(edit_or_view_vec3d_positive);
    registry.add_singleline_edit_or_view::<Position3D>(edit_or_view_vec3d);
    registry.add_singleline_edit_or_view::<Scale3D>(edit_or_view_vec3d);
    registry.add_singleline_edit_or_view::<Translation3D>(edit_or_view_vec3d);
    registry.add_singleline_edit_or_view::<Vector3D>(edit_or_view_vec3d);
    registry.add_singleline_edit_or_view::<VoxelSize>(edit_or_view_vec3d_positive);

    // Components that refer to views:
    registry.add_singleline_edit_or_view::<ViewMaximized>(view_view_id);

    registry.add_singleline_edit_or_view::<RootContainer>(view_uuid);

    // Range1D components:
    registry.add_singleline_edit_or_view::<Range1D>(edit_view_range1d);
    registry.add_singleline_edit_or_view::<ValueRange>(edit_view_range1d);

    // --------------------------------------------------------------------------------
    // All other special components:
    // --------------------------------------------------------------------------------

    registry.add_multiline_edit_or_view(time_range::time_range_multiline_edit_or_view_ui);
    registry.add_singleline_edit_or_view(time_range::time_range_singleline_view_ui);

    // `Colormap` _is_ an enum, but its custom editor is far better.
    registry.add_singleline_edit_or_view::<components::Colormap>(|ctx, ui, map| {
        colormap_edit_or_view_ui_with_selection(ctx, ui, map, ColormapSelection::Standard)
    });
    // Include the grid map colormap category iff we have a `GridMap:colormap` component identifier.
    registry.add_singleline_edit_or_view_for_component::<components::Colormap>(
        archetypes::GridMap::descriptor_colormap().component,
        |ctx, ui, _component_descriptor, map| {
            colormap_edit_or_view_ui_with_selection(ctx, ui, map, ColormapSelection::IncludeGridMap)
        },
    );

    registry.add_multiline_edit_or_view(visual_bounds2d::multiline_edit_visual_bounds2d);
    registry.add_singleline_edit_or_view(visual_bounds2d::singleline_edit_visual_bounds2d);

    registry.add_multiline_edit_or_view(transforms::multiline_view_transform_mat3x3);
    registry.add_singleline_edit_or_view(transforms::singleline_view_transform_mat3x3);

    registry.add_singleline_edit_or_view(image_format::edit_or_view_image_format);
    registry.add_singleline_edit_or_view(resolution::edit_or_view_resolution);

    registry
        .add_singleline_edit_or_view(view_coordinates::singleline_edit_or_view_view_coordinates);
    registry.add_multiline_edit_or_view(view_coordinates::multiline_edit_or_view_view_coordinates);

    registry.add_singleline_edit_or_view(radius::edit_radius_ui);
    registry.add_singleline_edit_or_view(marker_shape::edit_marker_shape_ui);

    registry.add_singleline_edit_or_view(pinhole::singleline_view_pinhole);
    registry.add_multiline_edit_or_view(pinhole::multiline_view_pinhole);

    line_strip::register_linestrip_component_ui(&mut registry);
    geo_line_string::register_geo_line_string_component_ui(&mut registry);

    registry.add_singleline_edit_or_view(entity_path::edit_or_view_entity_path);

    registry.add_singleline_edit_or_view(video_timestamp::edit_or_view_timestamp);

    registry.add_singleline_edit_or_view(lat_lon::singleline_view_lat_lon);

    registry.add_singleline_edit_or_view(zoom_level::edit_zoom_level);

    registry.add_singleline_edit_or_view(plane3d::edit_or_view_plane3d);
    registry.add_multiline_edit_or_view(plane3d::multiline_edit_or_view_plane3d);

    registry.add_singleline_array_edit_or_view(timeline_columns::edit_or_view_columns_singleline);
    registry.add_multiline_array_edit_or_view(timeline_columns::edit_or_view_columns_multiline);

    registry.add_singleline_array_edit_or_view(text_log_columns::edit_or_view_columns_singleline);
    registry.add_multiline_array_edit_or_view(text_log_columns::edit_or_view_columns_multiline);

    // --------------------------------------------------------------------------------
    // Table cell components:
    // --------------------------------------------------------------------------------

    registry.add_singleline_view_raw::<Url>(table_cells::redap_uri_button);
    registry.add_singleline_view_raw::<Thumbnail>(table_cells::redap_thumbnail);
    registry.add_singleline_edit_or_view_raw::<Flag>(table_cells::table_flag);
    registry.add_singleline_edit_or_view_raw::<Bool>(table_cells::checkbox);
    registry.add_singleline_array_edit_or_view::<LayerName>(table_cells::layer_names);

    registry
}
