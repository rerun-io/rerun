//! The axes along which a 2D scene is mirrored when it is shown in the ui.

use emath::{Rect, RectTransform, Vec2, Vec2b};

/// The axes along which a 2D scene is flipped when it is shown in the ui.
///
/// Without mirroring, scene X points right and scene Y points down in the ui.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mirror(Vec2b);

impl Mirror {
    /// No axis is mirrored.
    pub const NONE: Self = Self(Vec2b::FALSE);

    /// Mirrors the axes that are `true` in `mirrored`.
    #[inline]
    pub fn new(mirrored: Vec2b) -> Self {
        Self(mirrored)
    }

    /// The axes that `transform` mirrors, which are the axes with a negative scale.
    #[inline]
    pub fn from_transform(transform: &RectTransform) -> Self {
        let scale = transform.scale();
        Self(Vec2b::new(scale.x < 0.0, scale.y < 0.0))
    }

    /// The axes along which `rect` has a negative size.
    #[inline]
    pub fn from_rect_size(rect: Rect) -> Self {
        Self(Vec2b::new(rect.width() < 0.0, rect.height() < 0.0))
    }

    /// `-1.0` along the mirrored axes and `1.0` along the others.
    #[inline]
    pub fn sign(self) -> Vec2 {
        let sign = |mirrored: bool| if mirrored { -1.0 } else { 1.0 };
        emath::vec2(sign(self.x), sign(self.y))
    }

    /// Swaps the min and max of `rect` along the mirrored axes.
    ///
    /// A [`RectTransform`] to or from the returned rect flips those axes.
    /// Flipping a rect twice gives back the rect, so this also turns a rect with a negative size
    /// along the mirrored axes into a rect with a positive size.
    #[inline]
    pub fn flip_rect(self, mut rect: Rect) -> Rect {
        if self.x {
            std::mem::swap(&mut rect.min.x, &mut rect.max.x);
        }
        if self.y {
            std::mem::swap(&mut rect.min.y, &mut rect.max.y);
        }
        rect
    }
}

impl From<Vec2b> for Mirror {
    #[inline]
    fn from(mirrored: Vec2b) -> Self {
        Self::new(mirrored)
    }
}

impl std::ops::Deref for Mirror {
    type Target = Vec2b;

    #[inline]
    fn deref(&self) -> &Vec2b {
        &self.0
    }
}
