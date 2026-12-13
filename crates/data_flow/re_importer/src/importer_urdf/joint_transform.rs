//! Utilities for computing joint transforms with an URDF.

use re_sdk_types::archetypes::Transform3D;
use re_sdk_types::external::glam;
use urdf_rs::{Joint, JointType};

use super::{quat_from_rpy, unit_joint_axis};
use crate::kinematic_tree::unit_quat_or_identity;
use crate::{JointTransform, JointValueCountMismatch, MultiDofJointType, UnsupportedJointType};

/// The values of a joint, by its type.
enum JointValues {
    /// The angle in radians.
    Continuous(f64),

    Fixed,

    /// `x, y, z, qx, qy, qz, qw`
    Floating([f64; 7]),

    /// `x, y, theta`
    Planar([f64; 3]),

    /// The distance in meters.
    Prismatic(f64),

    /// The angle in radians.
    Revolute(f64),

    /// `qx, qy, qz, qw`
    Spherical([f64; 4]),
}

/// The error returned by [`compute_transform3d`].
#[deprecated(
    since = "0.44.0",
    note = "Use `re_importer::UnsupportedJointType` instead"
)]
pub type Error = UnsupportedJointType;

/// Computes a [`Transform3D`] for a joint at the given value, and logs any warnings.
///
/// See [`compute_joint_transform`] for the meaning of `value` and `clamp`.
#[deprecated(
    since = "0.44.0",
    note = "Use `compute_joint_transform` and convert the result with `Transform3D::from`"
)]
pub fn compute_transform3d(
    joint: &Joint,
    value: f64,
    clamp: bool,
) -> Result<Transform3D, UnsupportedJointType> {
    let transform = compute_joint_transform(joint, value, clamp)?;
    for warning in &transform.warnings {
        re_log::warn!("{warning}");
    }
    Ok(transform.into())
}

/// Deprecated paths to [`compute_joint_transform`] and [`JointTransform`].
pub mod internal {
    pub use super::compute_joint_transform;

    #[deprecated(since = "0.44.0", note = "Use `re_importer::JointTransform` instead")]
    pub type JointTransform = crate::JointTransform;
}

/// The number of values that pose `joint`, see [`compute_joint_transform_from_values`].
pub fn num_joint_values(joint: &Joint) -> usize {
    match joint.joint_type {
        JointType::Fixed => 0,
        JointType::Revolute | JointType::Continuous | JointType::Prismatic => 1,
        JointType::Planar => 3,
        JointType::Spherical => 4,
        JointType::Floating => 7,
    }
}

/// Computes the transform from the joint's parent link to its child link, for a joint with a single value.
///
/// `value` is either an angle in radians (revolute/continuous joint)
/// or a distance in meters (prismatic joint), and is ignored for fixed joints.
/// The frames are the plain link names, without any frame prefix.
///
/// If `clamp` is true, values outside joint limits are clamped and a warning is added.
/// If `clamp` is false, values outside limits are used as-is without warnings.
///
/// The joint axis does not have to be a unit vector.
/// A joint whose axis is zero-length or not finite does not move.
///
/// Fails for floating, planar and spherical joints: use [`compute_joint_transform_from_values`] for those.
pub fn compute_joint_transform(
    joint: &Joint,
    value: f64,
    clamp: bool,
) -> Result<JointTransform, UnsupportedJointType> {
    let unsupported = |joint_type| UnsupportedJointType {
        joint: joint.name.clone(),
        joint_type,
    };
    let values = match joint.joint_type {
        JointType::Fixed => JointValues::Fixed,
        JointType::Revolute => JointValues::Revolute(value),
        JointType::Continuous => JointValues::Continuous(value),
        JointType::Prismatic => JointValues::Prismatic(value),
        JointType::Floating => return Err(unsupported(MultiDofJointType::Floating)),
        JointType::Planar => return Err(unsupported(MultiDofJointType::Planar)),
        JointType::Spherical => return Err(unsupported(MultiDofJointType::Spherical)),
    };
    Ok(joint_transform_at(joint, &values, clamp))
}

/// Computes the transform from the joint's parent link to its child link, for the joint at `values`.
///
/// `values` has [`num_joint_values`] elements, relative to the joint's origin:
/// * revolute and continuous: the angle in radians
/// * prismatic: the distance in meters
/// * planar: `x, y, theta`, the position in the plane perpendicular to the joint axis and the angle about the axis
/// * spherical: the rotation as a quaternion `qx, qy, qz, qw`
/// * floating: the position `x, y, z`, followed by the rotation as a quaternion `qx, qy, qz, qw`
///
/// Fixed joints ignore `values`.
/// Quaternions are normalized.
///
/// The `x` and `y` directions of a planar joint are the joint frame's X and Y axes, rotated along the
/// shortest arc that takes the joint frame's Z axis to the joint axis.
/// For the common axis `0 0 1` they are the joint frame's own X and Y axes.
///
/// The frames are the plain link names, without any frame prefix.
///
/// If `clamp` is true, values outside the limits of a revolute or prismatic joint are clamped and a warning is added.
///
/// The joint axis does not have to be a unit vector.
/// A joint whose axis is zero-length or not finite does not move.
pub fn compute_joint_transform_from_values(
    joint: &Joint,
    values: &[f64],
    clamp: bool,
) -> Result<JointTransform, JointValueCountMismatch> {
    let mismatch = |layout| JointValueCountMismatch {
        joint: joint.name.clone(),
        layout,
        expected: num_joint_values(joint),
        actual: values.len(),
    };

    let values = match joint.joint_type {
        JointType::Fixed => JointValues::Fixed,
        JointType::Revolute => {
            let &[angle] = values else {
                return Err(mismatch("the angle in radians"));
            };
            JointValues::Revolute(angle)
        }
        JointType::Continuous => {
            let &[angle] = values else {
                return Err(mismatch("the angle in radians"));
            };
            JointValues::Continuous(angle)
        }
        JointType::Prismatic => {
            let &[distance] = values else {
                return Err(mismatch("the distance in meters"));
            };
            JointValues::Prismatic(distance)
        }
        JointType::Planar => {
            let &[x, y, theta] = values else {
                return Err(mismatch("x, y, theta"));
            };
            JointValues::Planar([x, y, theta])
        }
        JointType::Spherical => {
            let &[qx, qy, qz, qw] = values else {
                return Err(mismatch("qx, qy, qz, qw"));
            };
            JointValues::Spherical([qx, qy, qz, qw])
        }
        JointType::Floating => {
            let &[x, y, z, qx, qy, qz, qw] = values else {
                return Err(mismatch("x, y, z, qx, qy, qz, qw"));
            };
            JointValues::Floating([x, y, z, qx, qy, qz, qw])
        }
    };
    Ok(joint_transform_at(joint, &values, clamp))
}

/// The transform of `joint` at `values`, whose variant decides how the joint moves.
fn joint_transform_at(joint: &Joint, values: &JointValues, clamp: bool) -> JointTransform {
    let Joint {
        name,
        joint_type: _,
        origin,
        parent,
        child,
        axis: _,
        limit,
        calibration: _,
        dynamics: _,
        mimic: _,
        safety_controller: _,
    } = joint;

    let urdf_rs::Pose {
        xyz: origin_xyz,
        rpy: origin_rpy,
    } = origin;

    let origin_quat = quat_from_rpy(origin_rpy);
    let origin_translation = glam::Vec3::new(
        origin_xyz[0] as f32,
        origin_xyz[1] as f32,
        origin_xyz[2] as f32,
    );

    let axis = unit_joint_axis(joint);
    let mut warnings = Vec::new();
    let mut clamped = |value: f64, quantity: &str, unit: &str| {
        if clamp && !(limit.lower <= value && value <= limit.upper) {
            warnings.push(format!(
                "Joint {name:?} {quantity} {value:.4} {unit} is outside limits [{:.4}, {:.4}] {unit}. Clamping.",
                limit.lower, limit.upper
            ));
            value.clamp(limit.lower, limit.upper)
        } else {
            value
        }
    };
    let rotation_about_axis =
        |angle: f64| glam::Quat::from_scaled_axis(axis.unwrap_or(glam::Vec3::ZERO) * angle as f32);

    let (translation, rotation) = match *values {
        // Continuous joints have no limits.
        JointValues::Continuous(angle) => (glam::Vec3::ZERO, rotation_about_axis(angle)),

        JointValues::Fixed => (glam::Vec3::ZERO, glam::Quat::IDENTITY),

        JointValues::Floating([x, y, z, qx, qy, qz, qw]) => (
            glam::DVec3::new(x, y, z).as_vec3(),
            unit_quat_or_identity([qx, qy, qz, qw]).as_quat(),
        ),

        JointValues::Planar([x, y, theta]) => match axis {
            Some(axis) => (
                glam::Quat::from_rotation_arc(glam::Vec3::Z, axis)
                    * glam::Vec3::new(x as f32, y as f32, 0.0),
                rotation_about_axis(theta),
            ),
            None => (glam::Vec3::ZERO, glam::Quat::IDENTITY),
        },

        JointValues::Prismatic(distance) => (
            axis.unwrap_or(glam::Vec3::ZERO) * clamped(distance, "distance", "m") as f32,
            glam::Quat::IDENTITY,
        ),

        JointValues::Revolute(angle) => (
            glam::Vec3::ZERO,
            rotation_about_axis(clamped(angle, "angle", "rad")),
        ),

        JointValues::Spherical(xyzw) => (glam::Vec3::ZERO, unit_quat_or_identity(xyzw).as_quat()),
    };

    // The joint's motion is expressed in the joint frame, which the origin places in the parent link.
    JointTransform {
        translation: origin_translation + origin_quat * translation,
        quaternion: origin_quat * rotation,
        parent_frame: parent.link.clone(),
        child_frame: child.link.clone(),
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests that the origin rotation of prismatic joint axes is correctly applied.
    #[test]
    fn test_prismatic_axis_rotation() {
        // A parallel gripper with two `y+` prismatic axes pointing in opposite directions w.r.t. the parent link.
        const URDF: &str = r#"
            <robot name="gripper">
              <link name="hand"/><link name="left"/><link name="right"/>
              <joint name="left_joint" type="prismatic">
                <parent link="hand"/><child link="left"/>
                <origin xyz="0 0 0.0584" rpy="0 0 0"/><axis xyz="0 1 0"/>
                <limit lower="0" upper="0.04" effort="100" velocity="0.2"/>
              </joint>
              <joint name="right_joint" type="prismatic">
                <parent link="hand"/><child link="right"/>
                <origin xyz="0 0 0.0584" rpy="0 0 3.141592653589793"/><axis xyz="0 1 0"/>
                <limit lower="0" upper="0.04" effort="100" velocity="0.2"/>
              </joint>
            </robot>"#;

        let robot = urdf_rs::read_from_string(URDF).expect("the test URDF should parse");
        let slide = |name: &str| {
            let joint = robot
                .joints
                .iter()
                .find(|joint| joint.name == name)
                .expect("the test URDF declares this joint");
            compute_joint_transform(joint, 0.04, false)
                .expect("a prismatic joint is supported")
                .translation
        };

        // We expect the two gripper parts to move in opposite direction w.r.t. the parent.
        let (left, right) = (slide("left_joint"), slide("right_joint"));
        assert!((left.y - 0.04).abs() < 1e-6, "left finger at {left:?}");
        assert!((right.y + 0.04).abs() < 1e-6, "right finger at {right:?}");
    }

    /// A revolute joint with a rotated origin keeps its translation at the origin.
    #[test]
    fn test_revolute_translation_stays_at_the_joint_origin() {
        const URDF: &str = r#"
            <robot name="arm">
              <link name="a"/><link name="b"/>
              <joint name="elbow" type="revolute">
                <parent link="a"/><child link="b"/>
                <origin xyz="0.088 0 0" rpy="1.5707963267948966 0 0"/><axis xyz="0 0 1"/>
                <limit lower="-2.9" upper="2.9" effort="100" velocity="2.0"/>
              </joint>
            </robot>"#;

        let robot = urdf_rs::read_from_string(URDF).expect("the test URDF should parse");
        let joint = &robot.joints[0];
        let transform = compute_joint_transform(joint, 0.5, false).expect("revolute is supported");
        assert!((transform.translation - glam::Vec3::new(0.088, 0.0, 0.0)).length() < 1e-6);
    }

    /// Non-unit axes, which are common in URDF files, act like their unit-length direction.
    #[test]
    fn test_non_unit_axis_is_normalized() {
        const URDF: &str = r#"
            <robot name="arm">
              <link name="a"/><link name="b"/><link name="c"/>
              <joint name="hinge" type="continuous">
                <parent link="a"/><child link="b"/><axis xyz="0 0 0.1"/>
              </joint>
              <joint name="slide" type="prismatic">
                <parent link="b"/><child link="c"/><axis xyz="0 2 2"/>
                <limit lower="0" upper="1" effort="1" velocity="1"/>
              </joint>
            </robot>"#;

        let robot = urdf_rs::read_from_string(URDF).expect("the test URDF should parse");

        for angle in [0.5, -0.5] {
            let hinge = compute_joint_transform(&robot.joints[0], angle, false).expect("supported");
            let expected = glam::Quat::from_rotation_z(angle as f32);
            assert!(
                hinge.quaternion.angle_between(expected) < 1e-6,
                "hinge rotation at {angle}: {:?}",
                hinge.quaternion
            );
        }

        let slide = compute_joint_transform(&robot.joints[1], 1.0, false).expect("supported");
        let expected = glam::Vec3::new(0.0, 1.0, 1.0) / 2.0_f32.sqrt();
        assert!(
            (slide.translation - expected).length() < 1e-6,
            "slide translation {:?}",
            slide.translation
        );
    }

    /// A base that is attached with one joint of each multi-DOF type, each at an origin rotated a quarter turn about Z.
    fn multi_dof_joint(joint_type: &str, axis: &str) -> Joint {
        let urdf = format!(
            r#"
            <robot name="base">
              <link name="world"/><link name="base"/>
              <joint name="root" type="{joint_type}">
                <parent link="world"/><child link="base"/>
                <origin xyz="1 0 0" rpy="0 0 1.5707963267948966"/><axis xyz="{axis}"/>
              </joint>
            </robot>"#
        );
        let robot = urdf_rs::read_from_string(&urdf).expect("the test URDF should parse");
        robot.joints[0].clone()
    }

    fn quarter_turn_z() -> glam::Quat {
        glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)
    }

    /// `q` and `-q` are the same rotation.
    #[track_caller]
    fn assert_same_rotation(actual: glam::Quat, expected: glam::Quat) {
        assert!(
            actual.dot(expected).abs() > 1.0 - 1e-6,
            "expected rotation {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn test_floating_joint() {
        let joint = multi_dof_joint("floating", "0 0 1");
        assert_eq!(num_joint_values(&joint), 7);

        let (sin, cos) = std::f64::consts::FRAC_PI_4.sin_cos();
        // Not normalized.
        let values = [1.0, 0.0, 0.0, 0.0, 0.0, 2.0 * sin, 2.0 * cos];
        let transform =
            compute_joint_transform_from_values(&joint, &values, true).expect("seven values");

        // The joint's motion happens in the joint frame, which the origin has rotated.
        assert!(
            (transform.translation - glam::Vec3::new(1.0, 1.0, 0.0)).length() < 1e-6,
            "translation {:?}",
            transform.translation
        );
        let half_turn = glam::Quat::from_rotation_z(std::f32::consts::PI);
        assert_same_rotation(transform.quaternion, half_turn);
        assert_eq!(transform.parent_frame, "world");
        assert_eq!(transform.child_frame, "base");
    }

    #[test]
    fn test_spherical_joint() {
        let joint = multi_dof_joint("spherical", "0 0 1");
        assert_eq!(num_joint_values(&joint), 4);

        let transform = compute_joint_transform_from_values(&joint, &[0.0, 0.0, 0.0, 1.0], false)
            .expect("four values");
        assert!((transform.translation - glam::Vec3::X).length() < 1e-6);
        assert_same_rotation(transform.quaternion, quarter_turn_z());
    }

    #[test]
    fn test_planar_joint() {
        let joint = multi_dof_joint("planar", "0 0 1");
        assert_eq!(num_joint_values(&joint), 3);

        let values = [1.0, 2.0, std::f64::consts::FRAC_PI_2];
        let transform =
            compute_joint_transform_from_values(&joint, &values, false).expect("three values");
        assert!(
            (transform.translation - glam::Vec3::new(-1.0, 1.0, 0.0)).length() < 1e-6,
            "translation {:?}",
            transform.translation
        );
        let half_turn = glam::Quat::from_rotation_z(std::f32::consts::PI);
        assert_same_rotation(transform.quaternion, half_turn);

        // With another axis, the motion stays in the plane perpendicular to it.
        let joint = multi_dof_joint("planar", "1 0 0");
        let transform = compute_joint_transform_from_values(&joint, &[1.0, 2.0, 0.0], false)
            .expect("three values");
        let in_joint_frame = quarter_turn_z().inverse() * (transform.translation - glam::Vec3::X);
        assert!(
            (in_joint_frame - glam::Vec3::new(0.0, 2.0, -1.0)).length() < 1e-6,
            "translation in the joint frame {in_joint_frame:?}"
        );
    }

    #[test]
    fn test_number_of_values_is_checked() {
        let floating = multi_dof_joint("floating", "0 0 1");
        let err = compute_joint_transform_from_values(&floating, &[0.0], false)
            .expect_err("a floating joint takes seven values");
        assert_eq!((err.expected, err.actual), (7, 1));

        assert!(compute_joint_transform(&floating, 0.0, false).is_err());

        let fixed = multi_dof_joint("fixed", "0 0 1");
        assert_eq!(num_joint_values(&fixed), 0);
        assert_eq!(
            compute_joint_transform_from_values(&fixed, &[], false),
            compute_joint_transform_from_values(&fixed, &[1.0], false),
        );
    }
}
