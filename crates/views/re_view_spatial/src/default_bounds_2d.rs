//! Fits scene content and UI-point margins into a 2D viewport.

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

    /// Returns the scene area with its margin at `points_per_scene_unit`.
    fn rect_at(&self, points_per_scene_unit: f32) -> egui::Rect {
        egui::Rect::from_min_max(
            self.scene_rect.min + self.ui_margin.min.to_vec2() / points_per_scene_unit,
            self.scene_rect.max + self.ui_margin.max.to_vec2() / points_per_scene_unit,
        )
    }
}

/// Maximum zoom-out factor for margins relative to scene content.
const MAX_ZOOM_OUT: f32 = 2.0;

/// Fits scene items and their margins into the viewport.
///
/// Margins can zoom out the view by at most [`MAX_ZOOM_OUT`].
/// Axes that still do not fit are cut around the center of the scene content.
///
/// Returns `None` when the scene content has no size or the viewport is empty.
pub fn fit_into_viewport(
    items: impl Iterator<Item = FitItem> + Clone,
    viewport_size: egui::Vec2,
) -> Option<egui::Rect> {
    let content = items.clone().fold(egui::Rect::NOTHING, |rect, item| {
        rect.union(item.scene_rect)
    });

    let max_scale = (viewport_size.x / content.width()).min(viewport_size.y / content.height());
    if !max_scale.is_finite() || max_scale <= 0.0 {
        return None;
    }

    fn bounds_at(items: impl Iterator<Item = FitItem>, scale: f32) -> egui::Rect {
        items.fold(egui::Rect::NOTHING, |rect, item| {
            rect.union(item.rect_at(scale))
        })
    }
    let fits = |scale: f32| {
        let size = bounds_at(items.clone(), scale).size() * scale;
        size.x <= viewport_size.x && size.y <= viewport_size.y
    };

    // Find the largest scale that fits between `min_scale` and `max_scale`.
    let min_scale = max_scale / MAX_ZOOM_OUT;
    let scale = if fits(max_scale) {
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
