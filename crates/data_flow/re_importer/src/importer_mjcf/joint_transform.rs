//! Computes the motion of single MJCF joints, the way MuJoCo's forward kinematics does.
//!
//! MuJoCo applies a body's joints in order, each in the body frame as moved by the joints before it.
//! A body's pose relative to its parent is therefore `reference · J₁(q₁) · … · Jₙ(qₙ)`, where each `Jᵢ`
//! only depends on its own joint values, so that every joint can have a transform of its own.
//! A free joint is the exception: its values are the body's pose itself, and replace the reference pose.

use mjcf_rs::Pose;
use re_sdk_types::external::glam::{DQuat, DVec3};

use super::model::{MjcfJoint, MjcfJointType};
use crate::JointValueCountMismatch;
use crate::kinematic_tree::unit_quat_or_identity;

/// How the values of a joint move its body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JointMotion {
    /// From the frame before the joint to the frame after it, which is the identity at the joint's reference value.
    Relative(Pose),

    /// The pose of the joint's body in its parent body, which replaces the body's reference pose.
    Absolute(Pose),
}

impl MjcfJoint {
    /// The number of values that pose this joint, which is the size of its slice of MuJoCo's `qpos`.
    pub fn num_values(&self) -> usize {
        match self.joint_type {
            MjcfJointType::Hinge | MjcfJointType::Slide => 1,
            MjcfJointType::Ball => 4,
            MjcfJointType::Free => 7,
        }
    }
}

/// Computes the motion of `joint` at `values`, which are the joint's slice of MuJoCo's `qpos`.
///
/// Quaternions are in MuJoCo's `wxyz` order, and are normalized like MuJoCo does.
/// If `clamp` is true, values outside a limited joint's range are clamped and a warning is returned.
pub fn compute_joint_motion(
    joint: &MjcfJoint,
    values: &[f64],
    clamp: bool,
) -> Result<(JointMotion, Vec<String>), JointValueCountMismatch> {
    let mismatch = |layout| JointValueCountMismatch {
        joint: joint.name.clone(),
        layout,
        expected: joint.num_values(),
        actual: values.len(),
    };
    let mut warnings = Vec::new();

    let motion = match joint.joint_type {
        MjcfJointType::Hinge => {
            let &[angle] = values else {
                return Err(mismatch("the angle in radians"));
            };
            let angle = clamped(joint, angle, clamp, "angle", "rad", &mut warnings);
            #[expect(
                clippy::disallowed_methods,
                reason = "The axis of a hinge joint is a unit vector"
            )]
            let rotation = DQuat::from_axis_angle(joint.axis, angle - joint.reference);
            JointMotion::Relative(rotation_about(joint.anchor, rotation))
        }

        MjcfJointType::Slide => {
            let &[distance] = values else {
                return Err(mismatch("the distance in meters"));
            };
            let distance = clamped(joint, distance, clamp, "distance", "m", &mut warnings);
            JointMotion::Relative(Pose::from_translation(
                joint.axis * (distance - joint.reference),
            ))
        }

        MjcfJointType::Ball => {
            let &[w, x, y, z] = values else {
                return Err(mismatch("qw, qx, qy, qz"));
            };
            let mut rotation = unit_quat_or_identity([x, y, z, w]);

            // MuJoCo limits the rotation angle of a ball joint to the upper end of its range.
            if clamp && let Some(range) = &joint.range {
                let (axis, angle) = shortest_axis_angle(rotation);
                let upper = *range.end();
                if angle > upper {
                    warnings.push(out_of_range_warning(
                        joint, "angle", "rad", angle, 0.0, upper,
                    ));
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "The axis of a unit quaternion is a unit vector"
                    )]
                    let clamped_rotation = DQuat::from_axis_angle(axis, upper);
                    rotation = clamped_rotation;
                }
            }

            JointMotion::Relative(rotation_about(joint.anchor, rotation))
        }

        MjcfJointType::Free => {
            let &[x, y, z, qw, qx, qy, qz] = values else {
                return Err(mismatch("x, y, z, qw, qx, qy, qz"));
            };
            JointMotion::Absolute(Pose::from_parts(
                DVec3::new(x, y, z),
                unit_quat_or_identity([qx, qy, qz, qw]),
            ))
        }
    };

    Ok((motion, warnings))
}

/// `value`, clamped to the joint's range with a warning if `clamp` is set and the joint is limited.
fn clamped(
    joint: &MjcfJoint,
    value: f64,
    clamp: bool,
    quantity: &str,
    unit: &str,
    warnings: &mut Vec<String>,
) -> f64 {
    if clamp
        && let Some(range) = &joint.range
        && !range.contains(&value)
    {
        let (lower, upper) = (*range.start(), *range.end());
        warnings.push(out_of_range_warning(
            joint, quantity, unit, value, lower, upper,
        ));
        value.clamp(lower, upper)
    } else {
        value
    }
}

fn out_of_range_warning(
    joint: &MjcfJoint,
    quantity: &str,
    unit: &str,
    value: f64,
    lower: f64,
    upper: f64,
) -> String {
    format!(
        "Joint {:?} {quantity} {value:.4} {unit} is outside limits [{lower:.4}, {upper:.4}] {unit}. Clamping.",
        joint.name
    )
}

/// A rotation that keeps `anchor` in place.
fn rotation_about(anchor: DVec3, rotation: DQuat) -> Pose {
    Pose::from_parts(anchor - rotation * anchor, rotation)
}

/// The axis and angle of `rotation`, with the angle in `[0, π]`.
fn shortest_axis_angle(rotation: DQuat) -> (DVec3, f64) {
    let rotation = if rotation.w < 0.0 {
        -rotation
    } else {
        rotation
    };
    rotation.to_axis_angle()
}
