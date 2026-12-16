//! Fits scene content and UI-point margins into a 2D viewport.

use re_sdk_types::blueprint::components::BoundsFit;

/// Scene area and margin in UI points.
#[derive(Clone, Copy, Debug)]
pub struct FitItem {
    /// Scene area.
    pub scene_rect: egui::Rect,

    /// Margin in UI points relative to `scene_rect`.
    ///
    /// `min` extends the minimum edge of `scene_rect` and `max` extends its maximum edge.
    /// The axes follow the scene axes.
    pub ui_margin: egui::Rect,
}

impl FitItem {
    /// Scene area without a margin.
    pub fn scene(scene_rect: egui::Rect) -> Self {
        Self {
            scene_rect,
            ui_margin: egui::Rect::ZERO,
        }
    }

    /// Sets the margin in UI points.
    pub fn with_ui_margin(self, ui_margin: egui::Rect) -> Self {
        Self { ui_margin, ..self }
    }

    /// Returns the scene area with its margin at `points_per_scene_unit` on each axis.
    fn rect_at(&self, points_per_scene_unit: egui::Vec2) -> egui::Rect {
        egui::Rect::from_min_max(
            self.scene_rect.min + self.ui_margin.min.to_vec2() / points_per_scene_unit,
            self.scene_rect.max + self.ui_margin.max.to_vec2() / points_per_scene_unit,
        )
    }
}

/// Maximum zoom-out factor for margins relative to scene content.
const MAX_ZOOM_OUT: f32 = 2.0;

/// Span of scene content without size on an axis.
///
/// Matches the size of the default `VisualBounds2D`.
pub const ZERO_SIZE_SPAN: f32 = 100.0;

/// Fits scene items and their margins into the viewport.
///
/// With [`BoundsFit::Letterbox`], both axes share one scale.
/// With [`BoundsFit::Stretch`], each axis has its own scale,
/// and margins use the scale of their axis.
/// An axis without content size then spans [`ZERO_SIZE_SPAN`],
/// and each axis spans at least about one `f32` step per UI point.
///
/// Margins can zoom out the view by at most [`MAX_ZOOM_OUT`].
/// Axes that still do not fit are cut around the center of the scene content.
///
/// Returns `None` when there is no scene content or the viewport has no size on an axis.
/// With [`BoundsFit::Letterbox`], it also returns `None` when the scene content has no size.
pub fn fit_into_viewport(
    items: impl Iterator<Item = FitItem> + Clone,
    viewport_size: egui::Vec2,
    fit: BoundsFit,
) -> Option<egui::Rect> {
    let content = items.clone().fold(egui::Rect::NOTHING, |rect, item| {
        rect.union(item.scene_rect)
    });
    let content = match fit {
        BoundsFit::Letterbox => content,
        BoundsFit::Stretch => egui::Rect::from_center_size(
            content.center(),
            egui::vec2(
                stretch_span(content.x_range(), viewport_size.x),
                stretch_span(content.y_range(), viewport_size.y),
            ),
        ),
    };
    let items = std::iter::chain(items, std::iter::once(FitItem::scene(content)));

    let max_scale = viewport_size / content.size();
    let valid = |scale: f32| scale.is_finite() && 0.0 < scale;

    fn bounds_at(items: impl Iterator<Item = FitItem>, scale: egui::Vec2) -> egui::Rect {
        items.fold(egui::Rect::NOTHING, |rect, item| {
            rect.union(item.rect_at(scale))
        })
    }
    // The bounds on each axis only depend on the scale of that axis.
    let fits_x = |scale: f32| {
        bounds_at(items.clone(), egui::Vec2::splat(scale)).width() * scale <= viewport_size.x
    };
    let fits_y = |scale: f32| {
        bounds_at(items.clone(), egui::Vec2::splat(scale)).height() * scale <= viewport_size.y
    };

    let scale = match fit {
        BoundsFit::Letterbox => {
            let max_scale = max_scale.min_elem();
            if !valid(max_scale) {
                return None;
            }
            egui::Vec2::splat(largest_fitting_scale(max_scale, |scale| {
                fits_x(scale) && fits_y(scale)
            }))
        }
        BoundsFit::Stretch => {
            if !valid(max_scale.x) || !valid(max_scale.y) {
                return None;
            }
            egui::vec2(
                largest_fitting_scale(max_scale.x, fits_x),
                largest_fitting_scale(max_scale.y, fits_y),
            )
        }
    };

    // Limit each axis to the viewport size at the selected scale.
    let bounds = bounds_at(items, scale);
    let max_size = viewport_size / scale;
    let cut = |range: egui::Rangef, max_len: f32, center: f32| {
        if range.span() <= max_len {
            range
        } else {
            egui::Rangef::new(center - 0.5 * max_len, center + 0.5 * max_len)
        }
    };
    Some(egui::Rect::from_x_y_ranges(
        cut(bounds.x_range(), max_size.x, content.center().x),
        cut(bounds.y_range(), max_size.y, content.center().y),
    ))
}

/// Returns the span of `range` to fit into `viewport_len` UI points with [`BoundsFit::Stretch`].
///
/// That is [`ZERO_SIZE_SPAN`] when `range` has no size,
/// and at least about one `f32` step around `range` per UI point.
fn stretch_span(range: egui::Rangef, viewport_len: f32) -> f32 {
    let span = if range.span() == 0.0 {
        ZERO_SIZE_SPAN
    } else {
        range.span()
    };
    let min_span = viewport_len * range.min.abs().max(range.max.abs()) * f32::EPSILON;
    span.max(min_span)
}

/// Returns the largest scale between `max_scale / MAX_ZOOM_OUT` and `max_scale` for which `fits` holds.
///
/// Returns the smallest scale if none fits.
fn largest_fitting_scale(max_scale: f32, fits: impl Fn(f32) -> bool) -> f32 {
    let min_scale = max_scale / MAX_ZOOM_OUT;
    if fits(max_scale) {
        max_scale
    } else if !fits(min_scale) {
        min_scale
    } else {
        let (mut fitting, mut too_big) = (min_scale, max_scale);
        for _ in 0..20 {
            let mid = f32::midpoint(fitting, too_big);
            if fits(mid) {
                fitting = mid;
            } else {
                too_big = mid;
            }
        }
        fitting
    }
}
