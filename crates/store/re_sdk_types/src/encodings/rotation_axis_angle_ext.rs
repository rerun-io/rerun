use super::RotationAxisAngle;
use crate::encodings::{Angle, Vec3D};

impl RotationAxisAngle {
    /// The identity rotation, representing no rotation.
    pub const IDENTITY: Self = Self {
        axis: Vec3D([1.0, 0.0, 0.0]), // Might as well use a zero vector here, but putting in the X axis is less error prone.
        angle: Angle::ZERO,
    };

    /// A rotation that represents an invalid transform.
    pub const INVALID: Self = Self {
        axis: Vec3D::ZERO,
        angle: Angle::ZERO,
    };

    /// Create a new rotation from an axis and an angle.
    #[inline]
    pub fn new(axis: impl Into<Vec3D>, angle: impl Into<Angle>) -> Self {
        Self {
            axis: axis.into(),
            angle: angle.into(),
        }
    }
}

impl<V: Into<Vec3D>, A: Into<Angle>> From<(V, A)> for RotationAxisAngle {
    fn from((axis, angle): (V, A)) -> Self {
        Self::new(axis, angle)
    }
}

#[cfg(feature = "glam")]
impl TryFrom<RotationAxisAngle> for glam::Quat {
    type Error = ();

    #[inline]
    #[expect(clippy::disallowed_methods, reason = "The axis is normalized first")]
    fn try_from(val: RotationAxisAngle) -> Result<Self, ()> {
        let axis: glam::Vec3 = val.axis.into();
        axis.try_normalize()
            .map(|axis| Self::from_axis_angle(axis, val.angle.radians()))
            .ok_or(())
    }
}

#[cfg(feature = "mint")]
impl TryFrom<RotationAxisAngle> for mint::Quaternion<f32> {
    type Error = ();

    #[inline]
    fn try_from(val: RotationAxisAngle) -> Result<Self, ()> {
        let [x, y, z] = val.axis.0;
        let length_recip = (x * x + y * y + z * z).sqrt().recip();
        if 0.0 < length_recip && length_recip.is_finite() {
            let (sin, cos) = (val.angle.radians() * 0.5).sin_cos();
            let [x, y, z] = [x, y, z].map(|v| v * length_recip * sin);
            Ok([x, y, z, cos].into())
        } else {
            Err(())
        }
    }
}

impl Default for RotationAxisAngle {
    #[inline]
    fn default() -> Self {
        Self::IDENTITY
    }
}
