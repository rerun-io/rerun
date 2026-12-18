use egui::NumExt as _;
use re_ui::ContextExt as _;

// TODO(andreas): It would be nice if these wouldn't need to be set on every single line/point builder.

/// Gap between lines and their outline.
pub const SIZE_BOOST_IN_POINTS_FOR_LINE_OUTLINES: f32 = 1.0;

/// Gap between points and their outline.
pub const SIZE_BOOST_IN_POINTS_FOR_POINT_OUTLINES: f32 = 2.5;

/// How strong the hover outline is, relative to the selection outline.
const HOVER_OUTLINE_OPACITY: f32 = 0.7;

/// Produce an [`re_renderer::OutlineConfig`] for a view with a bright or a dark background.
///
/// On a dark background the outline is a light band, centered on the edge of the object.
/// On a bright background it is a blue line outside of the object, plus a white line on the object itself,
/// which keeps the blue line apart from an object of a similar color.
pub fn outline_config(
    gui_ctx: &egui::Context,
    background_is_bright: bool,
) -> re_renderer::OutlineConfig {
    let tokens = gui_ctx.tokens();

    let stroke_width_ui_pts = f32::max(
        gui_ctx.hover_stroke().width,
        gui_ctx.selection_stroke().width,
    );
    let half_width_pixel = (gui_ctx.pixels_per_point() * 0.5 * stroke_width_ui_pts).at_least(0.5);

    // See also: SIZE_BOOST_IN_POINTS_FOR_LINE_OUTLINES

    let (color, outline_radius_pixel, inner_color) = if background_is_bright {
        (
            tokens.view_outline_color_on_bright_background,
            // A dark line on a bright background looks thinner than a bright line of the same width.
            1.5 * half_width_pixel,
            Some(re_renderer::Rgba::WHITE),
        )
    } else {
        (
            tokens.view_outline_color_on_dark_background,
            half_width_pixel,
            None,
        )
    };
    let selection_color = re_renderer::Rgba::from(color);

    re_renderer::OutlineConfig {
        outline_radius_pixel,
        inner_radius_pixel: half_width_pixel,
        color_layer_a: selection_color * HOVER_OUTLINE_OPACITY,
        color_layer_b: selection_color,
        inner_color,
    }
}
