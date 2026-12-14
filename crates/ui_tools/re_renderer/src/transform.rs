//! Transformation utilities.
//!
//! Some space definitions to keep in mind:
//!
//! Texture coordinates:
//! * origin top left
//! * full texture ([left; right], [top; bottom]):
//!   ([0; 1], [0; 1])
//!
//! NDC:
//! * origin center
//! * full screen ([left; right], [top; bottom]):
//!   ([-1; 1], [1; -1])
//!
//! Pixel coordinates:
//! * origin top left
//! * full screen ([left; right], [top; bottom]):
//!   ([0; `screen_extent.x`], [0; `screen_extent.y`])

use crate::rect::RectF32;

/// Transforms texture coordinates to normalized device coordinates (NDC).
#[inline]
pub fn ndc_from_pixel(pixel_coord: glam::Vec2, screen_extent: glam::UVec2) -> glam::Vec2 {
    glam::vec2(
        pixel_coord.x / screen_extent.x as f32 * 2.0 - 1.0,
        1.0 - pixel_coord.y / screen_extent.y as f32 * 2.0,
    )
}

/// Defines a transformation from a rectangular region of interest into a rectangular target region.
///
/// This is "pan and scan".
///
/// Transforms the range of `region_of_interest` to the range of `region`.
#[derive(Clone, Debug)]
pub struct RectTransform {
    /// The region of the scene that should be visible.
    pub region_of_interest: RectF32,

    /// The full scene.
    pub region: RectF32,
}

impl RectTransform {
    /// No-op rect transform that transforms from a unit rectangle to a unit rectangle.
    pub const IDENTITY: Self = Self {
        region_of_interest: RectF32::UNIT,
        region: RectF32::UNIT,
    };

    /// Computes a transformation matrix that applies the rect transform to the NDC space.
    ///
    /// This matrix is expected to be the left most transformation in the vertex transformation chain.
    /// It causes the area described by `region_of_interest` to be mapped to the area described by `region`.
    /// Meaning, that `region` represents the full screen of the NDC space.
    ///
    /// This means that only the relation of the rectangles in `RectTransform` is important.
    /// Scaling or moving both rectangles by the same amount does not change the result.
    pub fn to_ndc_scale_and_translation(&self) -> glam::Mat4 {
        // The center of `region_of_interest` in NDC moves to the center of the screen.
        // It is computed from the difference of the two centers, which stays precise
        // when both rectangles are tiny and far from the origin.
        // The y axis is flipped in NDC.
        let center_offset = self.region_of_interest.center() - self.region.center();
        let roi_center_ndc = 2.0 * center_offset / self.region.extent * glam::vec2(1.0, -1.0);

        let scale = self.region.extent / self.region_of_interest.extent;
        let translation = -roi_center_ndc;

        glam::Mat4::from_scale(scale.extend(1.0))
            * glam::Mat4::from_translation(translation.extend(0.0))
    }

    pub fn scale(&self) -> glam::Vec2 {
        self.region_of_interest.extent / self.region.extent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub fn to_ndc_scale_and_translation() {
        let region = RectF32 {
            min: glam::vec2(1.0, 1.0),
            extent: glam::vec2(2.0, 3.0),
        };

        // Identity
        {
            let rect_transform = RectTransform {
                region_of_interest: region,
                region,
            };
            let identity = rect_transform.to_ndc_scale_and_translation();
            assert_eq!(identity, glam::Mat4::IDENTITY);
        }

        // Scale
        {
            let scale_factor = glam::vec2(2.0, 0.25);

            let rect_transform = RectTransform {
                region_of_interest: RectF32 {
                    // Move the roi to the middle of the region.
                    min: region.center() - region.extent * scale_factor * 0.5,
                    extent: region.extent * scale_factor,
                },
                region,
            };
            let scale = rect_transform.to_ndc_scale_and_translation();
            assert_eq!(
                scale,
                glam::Mat4::from_scale(1.0 / scale_factor.extend(1.0))
            );
            assert_eq!(rect_transform.scale(), scale_factor);
        }

        // Translation
        {
            let translation_vec = glam::vec2(1.0, 2.0);

            let rect_transform = RectTransform {
                region_of_interest: RectF32 {
                    min: region.min + translation_vec * region.extent,
                    extent: region.extent,
                },
                region,
            };
            let translation = rect_transform.to_ndc_scale_and_translation();
            assert_eq!(
                translation,
                glam::Mat4::from_translation(
                    glam::vec3(-translation_vec.x, translation_vec.y, 0.0) * 2.0
                )
            );
            assert_eq!(rect_transform.scale(), glam::Vec2::ONE);
        }

        // Scale + translation
        {
            let scale_factor = glam::vec2(2.0, 0.25);
            let translation_vec = glam::vec2(1.0, 2.0);

            let rect_transform = RectTransform {
                region_of_interest: RectF32 {
                    // Move the roi to the middle of the region and then apply translation
                    min: region.center() - region.extent * scale_factor * 0.5
                        + translation_vec * region.extent,
                    extent: region.extent * scale_factor,
                },
                region,
            };
            let scale_and_translation = rect_transform.to_ndc_scale_and_translation();
            assert_eq!(
                scale_and_translation,
                glam::Mat4::from_scale(1.0 / scale_factor.extend(1.0))
                    * glam::Mat4::from_translation(
                        glam::vec3(-translation_vec.x, translation_vec.y, 0.0) * 2.0
                    )
            );
            assert_eq!(rect_transform.scale(), scale_factor);
        }
    }

    /// A region of interest that is many orders of magnitude smaller than the region
    /// still maps its corners onto the corners of the screen.
    #[test]
    pub fn to_ndc_scale_and_translation_tiny_region_of_interest() {
        let region = RectF32 {
            min: glam::vec2(-497.0, -499.999),
            extent: glam::vec2(1000.0, 1000.0),
        };
        let region_of_interest = RectF32 {
            min: glam::vec2(2.9, 0.0),
            extent: glam::vec2(0.2, 2e-3),
        };
        let ndc_from_region =
            |pos: glam::Vec2| 2.0 * (pos - region.center()) / region.extent * glam::vec2(1.0, -1.0);

        let transform = RectTransform {
            region_of_interest,
            region,
        }
        .to_ndc_scale_and_translation();

        let top_left =
            transform.project_point3(ndc_from_region(region_of_interest.min).extend(0.0));
        let bottom_right =
            transform.project_point3(ndc_from_region(region_of_interest.max()).extend(0.0));
        assert!(
            (top_left.truncate() - glam::vec2(-1.0, 1.0))
                .abs()
                .max_element()
                < 1e-3
        );
        assert!(
            (bottom_right.truncate() - glam::vec2(1.0, -1.0))
                .abs()
                .max_element()
                < 1e-3
        );
    }
}
