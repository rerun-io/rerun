use egui::NumExt as _;
use nohash_hasher::IntMap;
use re_log_types::EntityPathHash;
use re_renderer::RobustBounds;
use re_view::MaxRadii;
use re_viewer_context::SystemExecutionOutput;

use crate::visualizers::iter_spatial_data;
use crate::{PickableRectSourceData, SpaceKind};

#[derive(Clone, re_byte_size::SizeBytes)]
pub struct SceneBoundingBoxes {
    /// Overall bounding box of the scene for the current query.
    pub current: re_math::BoundingBox,

    /// Bounding box that moves smoothly toward `current`.
    ///
    /// Resets when the current bounding box changes abruptly.
    /// Used for the default bounds of 2D views.
    pub smoothed: re_math::BoundingBox,

    /// Bounding box of the largest image or video frame, if it contains all others.
    ///
    /// `None` if there are no images.
    pub largest_image: Option<re_math::BoundingBox>,

    /// Per-entity bounding boxes for the current query.
    pub per_entity: IntMap<EntityPathHash, re_math::BoundingBox>,

    /// Largest point radii in the data for the current query
    pub max_point_radii: MaxRadii,

    /// Overall region of interest of the scene for the current query.
    ///
    /// For most entities this equals the bounding box, but may exclude outliers.
    /// Used by 3D camera framing and other heuristics.
    pub region_of_interest_current: re_math::BoundingBox,

    /// A region of interest that smoothly transitions to the current one.
    ///
    /// If discontinuities are detected, this will be reset immediately.
    pub region_of_interest_smoothed: re_math::BoundingBox,

    /// Per-entity regions of interest for the current query.
    pub region_of_interest_per_entity: IntMap<EntityPathHash, re_math::BoundingBox>,
}

impl Default for SceneBoundingBoxes {
    fn default() -> Self {
        Self {
            current: re_math::BoundingBox::nothing(),
            smoothed: re_math::BoundingBox::nothing(),
            largest_image: None,
            per_entity: IntMap::default(),
            max_point_radii: MaxRadii::default(),
            region_of_interest_current: re_math::BoundingBox::nothing(),
            region_of_interest_smoothed: re_math::BoundingBox::nothing(),
            region_of_interest_per_entity: IntMap::default(),
        }
    }
}

impl SceneBoundingBoxes {
    pub fn update(
        &mut self,
        ui: &egui::Ui,
        system_output: &SystemExecutionOutput,
        space_kind: SpaceKind,
    ) {
        re_tracing::profile_function!();

        let previous = self.current;
        let previous_region_of_interest = self.region_of_interest_current;
        self.current = re_math::BoundingBox::nothing();
        self.per_entity.clear();
        self.region_of_interest_current = re_math::BoundingBox::nothing();
        self.region_of_interest_per_entity.clear();
        self.max_point_radii = MaxRadii::new();
        self.largest_image = if space_kind == SpaceKind::TwoD {
            largest_image(system_output)
        } else {
            None
        };

        for data in iter_spatial_data(system_output) {
            for entity_bounds in data.iter_bounds() {
                // 2D objects under a pinhole are placed on its image plane. Since the image plane
                // distance may depend on the scene bounds, including them could create a feedback loop.
                if space_kind == SpaceKind::ThreeD && entity_bounds.subspace == SpaceKind::TwoD {
                    continue;
                }

                self.max_point_radii.merge(entity_bounds.max_point_radii);

                let RobustBounds {
                    exact,
                    region_of_interest,
                } = entity_bounds.bounds;

                self.per_entity
                    .entry(entity_bounds.entity_path_hash)
                    .and_modify(|entry| {
                        *entry = entry.union(exact);
                    })
                    .or_insert(exact);

                self.region_of_interest_per_entity
                    .entry(entity_bounds.entity_path_hash)
                    .and_modify(|entry| {
                        *entry = entry.union(region_of_interest);
                    })
                    .or_insert(region_of_interest);
            }
        }

        self.current = self
            .per_entity
            .values()
            .copied()
            .fold(re_math::BoundingBox::nothing(), re_math::BoundingBox::union);

        self.region_of_interest_current = self
            .region_of_interest_per_entity
            .values()
            .copied()
            .fold(re_math::BoundingBox::nothing(), re_math::BoundingBox::union);

        // Smooth default 2D bounds and 3D camera framing.
        smooth_towards(ui, &mut self.smoothed, self.current, previous);
        smooth_towards(
            ui,
            &mut self.region_of_interest_smoothed,
            self.region_of_interest_current,
            previous_region_of_interest,
        );
    }
}

/// Moves `smoothed` toward `current`, or resets it when `current` changes abruptly.
fn smooth_towards(
    ui: &egui::Ui,
    smoothed: &mut re_math::BoundingBox,
    current: re_math::BoundingBox,
    previous: re_math::BoundingBox,
) {
    let discontinuity = detect_discontinuity(current, previous);
    if !smoothed.is_finite() || smoothed.is_nothing() || discontinuity {
        *smoothed = current;
    } else {
        let dt = ui.input(|input| input.stable_dt.at_most(0.1));

        let reach_this_factor = 0.9;
        let in_this_many_secs = 0.2;
        let smoothing_factor =
            egui::emath::exponential_smooth_factor(reach_this_factor, in_this_many_secs, dt);

        let current_center = current.center();
        let current_size = current.size();

        let new_smoothed_center = smoothed.center().lerp(current_center, smoothing_factor);
        let new_smoothed_size = smoothed.size().lerp(current_size, smoothing_factor);

        *smoothed = re_math::BoundingBox::from_center_size(new_smoothed_center, new_smoothed_size);

        let current_diagonal_length = current_size.length();
        let sameness_threshold = current_diagonal_length * (0.1 / 100.0); // 0.1 percent of the diagonal.
        if new_smoothed_center.distance(current_center) > sameness_threshold
            || (new_smoothed_size.length() - current_diagonal_length) / current_diagonal_length
                > sameness_threshold
        {
            ui.request_repaint();
        }
    }
}

fn detect_discontinuity(current: re_math::BoundingBox, previous: re_math::BoundingBox) -> bool {
    if !previous.is_finite() {
        // Previous bounding box is not finite, so we can't compare.
        return true;
    }

    // Is the size jumping a lot?
    let current_size = current.size().length();
    let previous_size = previous.size().length();
    let size_change = (current_size - previous_size).abs();
    let size_change_ratio = size_change / previous_size;
    if size_change_ratio > 0.5 {
        // Box size change by more than 50% since the previous frame.
        return true;
    }

    // Did the center jump?
    let current_center = current.center();
    let previous_center = previous.center();
    let center_change = current_center.distance(previous_center);
    let center_change_ratio = center_change / previous_size;
    if center_change_ratio > 0.5 {
        // Center change by more than 50% of the previous size since the previous frame.
        return true;
    }

    false
}

/// Bounding box of the largest image or video frame, if it contains all others.
fn largest_image(system_output: &SystemExecutionOutput) -> Option<re_math::BoundingBox> {
    let image_bounds = || {
        iter_spatial_data(system_output)
            .flat_map(|data| &data.pickable_rects)
            .filter(|rect| !matches!(rect.source_data, PickableRectSourceData::Placeholder))
            .map(|rect| rect.textured_rect.bounding_box())
    };

    let area = |bbox: &re_math::BoundingBox| bbox.size().truncate().element_product();
    let largest = image_bounds().max_by(|a, b| area(a).total_cmp(&area(b)))?;

    let contains = |inner: re_math::BoundingBox| {
        largest.min.truncate().cmple(inner.min.truncate()).all()
            && inner.max.truncate().cmple(largest.max.truncate()).all()
    };
    image_bounds().all(contains).then_some(largest)
}
