use egui::{NumExt as _, Rect};
use glam::{Mat4, Quat, Vec3, vec3};
use re_log_types::EntityPath;
use re_math::IsoTransform;
use re_sdk_types::blueprint::archetypes::EyeControls3D;
use re_sdk_types::blueprint::components::{AngularSpeed, Eye3DKind};
use re_sdk_types::components::{LinearSpeed, Position3D, Vector3D};
use re_ui::ContextExt as _;
use re_view::controls::{
    DRAG_PAN3D_BUTTON, ROLL_MOUSE, ROLL_MOUSE_ALT, ROLL_MOUSE_MODIFIER, ROTATE3D_BUTTON,
    RuntimeModifiers, SPEED_UP_3D_MODIFIER,
};
use re_viewer_context::{ViewContext, ViewerContext};
use re_viewport_blueprint::{ViewProperty, ViewPropertyQueryError};

use crate::pinhole_wrapper::PinholeWrapper;
use crate::scene_bounding_boxes::SceneBoundingBoxes;
use crate::ui::SpatialViewState;

/// An eye in a 3D view.
///
/// Note: we prefer the word "eye" to not confuse it with logged cameras.
///
/// Our view-space uses RUB (X=Right, Y=Up, Z=Back).
#[derive(
    Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize, re_byte_size::SizeBytes,
)]
pub struct Eye {
    pub world_from_rub_view: IsoTransform,

    /// If no angle is present, this is an orthographic camera.
    pub fov_y: Option<f32>,
}

impl Eye {
    pub const DEFAULT_FOV_Y: f32 = 55.0_f32 * std::f32::consts::TAU / 360.0;

    pub const PERSPECTIVE_NEAR_PLANE: f32 = 0.01;

    pub fn from_camera(camera: &PinholeWrapper) -> Option<Self> {
        let fov_y = camera.pinhole.fov_y();

        Some(Self {
            world_from_rub_view: camera.world_from_rub_view()?,
            fov_y: Some(fov_y),
        })
    }

    pub fn near(&self) -> f32 {
        if self.is_perspective() {
            Self::PERSPECTIVE_NEAR_PLANE // TODO(emilk)
        } else {
            -1000.0 // TODO(andreas)
        }
    }

    pub fn far(&self) -> f32 {
        if self.is_perspective() {
            f32::INFINITY
        } else {
            1000.0
        }
    }

    pub fn ui_from_world(&self, space2d_rect: Rect) -> Mat4 {
        let aspect_ratio = space2d_rect.width() / space2d_rect.height();

        let projection = if let Some(fov_y) = self.fov_y {
            glam::camera::rh::proj::directx::perspective_infinite(fov_y, aspect_ratio, self.near())
        } else {
            glam::camera::rh::proj::directx::orthographic(
                space2d_rect.left(),
                space2d_rect.right(),
                space2d_rect.bottom(),
                space2d_rect.top(),
                self.near(),
                self.far(),
            )
        };

        Mat4::from_translation(vec3(space2d_rect.center().x, space2d_rect.center().y, 0.0))
            * Mat4::from_scale(0.5 * vec3(space2d_rect.width(), -space2d_rect.height(), 1.0))
            * projection
            * self.world_from_rub_view.inverse()
    }

    pub fn is_perspective(&self) -> bool {
        self.fov_y.is_some()
    }

    // pub fn is_orthographic(&self) -> bool {
    //     self.fov_y.is_none()
    // }

    /// Picking ray for a given pointer in the parent space
    /// (i.e. prior to camera transform, "world" space)
    pub fn picking_ray(&self, screen_rect: Rect, pointer: glam::Vec2) -> re_math::Ray3 {
        if let Some(fov_y) = self.fov_y {
            let (w, h) = (screen_rect.width(), screen_rect.height());
            let aspect_ratio = w / h;
            let f = (fov_y * 0.5).tan();
            let px = (2.0 * (pointer.x - screen_rect.left()) / w - 1.0) * f * aspect_ratio;
            let py = (1.0 - 2.0 * (pointer.y - screen_rect.top()) / h) * f;
            let ray_dir = self
                .world_from_rub_view
                .transform_vector3(glam::vec3(px, py, -1.0));
            re_math::Ray3::from_origin_dir(self.pos_in_world(), ray_dir.normalize_or_zero())
        } else {
            // The ray originates on the camera plane, not from the camera position
            let ray_dir = self.world_from_rub_view.rotation().mul_vec3(glam::Vec3::Z);
            let origin = self.world_from_rub_view.translation()
                + self.world_from_rub_view.rotation().mul_vec3(glam::Vec3::X) * pointer.x
                + self.world_from_rub_view.rotation().mul_vec3(glam::Vec3::Y) * pointer.y
                + ray_dir * self.near();

            re_math::Ray3::from_origin_dir(origin, ray_dir)
        }
    }

    pub fn pos_in_world(&self) -> glam::Vec3 {
        self.world_from_rub_view.translation()
    }

    pub fn forward_in_world(&self) -> glam::Vec3 {
        self.world_from_rub_view.rotation() * -Vec3::Z // because we use RUB
    }

    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        let translation = self
            .world_from_rub_view
            .translation()
            .lerp(other.world_from_rub_view.translation(), t);
        let rotation = self
            .world_from_rub_view
            .rotation()
            .slerp(other.world_from_rub_view.rotation(), t);

        let fov_y = if t < 0.02 {
            self.fov_y
        } else if t > 0.98 {
            other.fov_y
        } else if self.fov_y.is_none() && other.fov_y.is_none() {
            None
        } else {
            // TODO(andreas): Interpolating between perspective and ortho is untested and likely more involved than this.
            Some(egui::lerp(
                self.fov_y.unwrap_or(0.01)..=other.fov_y.unwrap_or(0.01),
                t,
            ))
        };

        Self {
            world_from_rub_view: IsoTransform::from_rotation_translation(rotation, translation),
            fov_y,
        }
    }
}

/// The world space planes bounding what an [`Eye`] sees, widened by [`Self::MARGIN`].
///
/// All normals point into the frustum, so a point is outside as soon as it has a negative distance
/// to any one plane. There is no far plane, it is at infinity.
///
/// The margin makes this wider than the viewport, so it tells you what is certainly off screen,
/// not what is on screen.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedEyeFrustum {
    planes: [re_math::Plane3; 5],
}

impl ExtendedEyeFrustum {
    /// How much wider than the viewport the frustum is on each side, as a fraction of the half
    /// angle.
    ///
    /// The frustum is one frame behind what is on screen, so this covers the movement in between.
    const MARGIN: f32 = 0.25;

    /// Largest half angle a side plane may have once the margin is applied.
    const MAX_HALF_ANGLE: f32 = std::f32::consts::FRAC_PI_2;

    /// Widens a half angle of the field of view by [`Self::MARGIN`], never narrowing it.
    fn widen(half_fov: f32) -> f32 {
        half_fov.max((half_fov * (1.0 + Self::MARGIN)).min(Self::MAX_HALF_ANGLE))
    }

    /// `None` for an orthographic eye, which is bounded by a box rather than by angles.
    pub fn new(eye: &Eye, aspect_ratio: f32) -> Option<Self> {
        // TODO(#2497): Implement the orthographic camera frustum.
        let fov_y = eye.fov_y?;

        let origin = eye.pos_in_world();
        let rotation = eye.world_from_rub_view.rotation();
        let right = rotation * Vec3::X;
        let up = rotation * Vec3::Y;
        let forward = rotation * -Vec3::Z;

        let half_fov_y = 0.5 * fov_y;
        let half_fov_x = (half_fov_y.tan() * aspect_ratio).atan();

        let (sin_x, cos_x) = Self::widen(half_fov_x).sin_cos();
        let (sin_y, cos_y) = Self::widen(half_fov_y).sin_cos();

        Some(Self {
            planes: [
                // The near plane sits at the eye itself.
                re_math::Plane3::from_normal_point(forward, origin),
                re_math::Plane3::from_normal_point(forward * sin_x + right * cos_x, origin),
                re_math::Plane3::from_normal_point(forward * sin_x - right * cos_x, origin),
                re_math::Plane3::from_normal_point(forward * sin_y + up * cos_y, origin),
                re_math::Plane3::from_normal_point(forward * sin_y - up * cos_y, origin),
            ],
        })
    }

    /// The frustum the 3D view was drawn with last frame, if it has been drawn at all.
    pub fn last_frame(view_state: &dyn re_viewer_context::ViewState) -> Option<Self> {
        let state = view_state.as_any().downcast_ref::<SpatialViewState>()?;
        let eye = state.state_3d.eye_state.last_eye?;
        let aspect_ratio = state.state_3d.eye_state.last_aspect_ratio?;
        Self::new(&eye, aspect_ratio)
    }

    /// Is the entire box on the outside of one of the planes?
    ///
    /// Boxes straddling two planes without entering the frustum still count as inside.
    pub fn is_fully_outside(&self, bbox: &re_math::BoundingBox) -> bool {
        if !bbox.is_finite() {
            // Non-finite bounds count as inside.
            return false;
        }

        let corners = bbox.corners();
        self.planes
            .iter()
            .any(|plane| corners.iter().all(|corner| plane.distance(*corner) < 0.0))
    }
}

#[derive(Clone, Debug, PartialEq, re_byte_size::SizeBytes)]
struct EyeInterpolation {
    elapsed_time: f32,
    start: Eye,
}

impl EyeInterpolation {
    pub fn target_time(start: &Eye, stop: &Eye) -> Option<f32> {
        // Take more time if the rotation is big:
        let angle_difference = start
            .world_from_rub_view
            .rotation()
            .angle_between(stop.world_from_rub_view.rotation());

        // Threshold to avoid doing pointless interpolations that trigger frame requests.
        let distance = start.pos_in_world().distance(stop.pos_in_world());
        if angle_difference < 0.01 && distance < 0.0001 {
            None
        } else {
            Some(egui::remap_clamp(
                angle_difference,
                0.0..=std::f32::consts::PI,
                0.2..=0.7,
            ))
        }
    }
}

/// Some non-persistent state for the eye.
///
/// Note: we use "eye" so we don't confuse this with logged camera.
#[derive(Default, Clone, Debug, PartialEq, re_byte_size::SizeBytes)]
pub struct EyeState {
    /// Vertical field of view in radians.
    fov_y: Option<f32>,

    velocity: Vec3,

    gamepad_interaction: Option<GamepadInteraction>,

    /// The last tracked entity.
    ///
    /// This should not be used to get the current tracked entity, get that
    /// via view properties instead.
    pub last_tracked_entity: Option<EntityPath>,

    interpolation: Option<EyeInterpolation>,

    /// How many radians the camera has spun.
    spin: Option<f64>,

    pub last_eye: Option<Eye>,

    /// Width divided by height of the viewport the last time the view was drawn.
    pub last_aspect_ratio: Option<f32>,

    /// The time this was last interacted with in egui time.
    ///
    /// None: Hasn't been interacted with yet.
    pub last_interaction_time: Option<f64>,
    pub last_look_target: Option<Vec3>,
    pub last_orbit_radius: Option<f32>,
    pub last_eye_up: Option<Vec3>,
}

#[derive(Clone, Debug, PartialEq, re_byte_size::SizeBytes)]
struct GamepadInteraction {
    pos: Vec3,
    look_target: Vec3,
    eye_up: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GamepadNavigationStatus {
    Disconnected,
    ConnectedInactive,
    Active,
}

/// Utility struct for handling eye control parameter changes,
/// e.g. via user input or blueprint.
pub(crate) struct EyeController {
    pos: Vec3,
    look_target: Vec3,
    kind: Eye3DKind,
    speed: f64,
    eye_up: Vec3,
    fov_y: Option<f32>,

    did_interact: bool,
}

impl EyeController {
    /// Avoids zentith/nadir singularity.
    const MAX_PITCH: f32 = 0.99 * 0.25 * std::f32::consts::TAU;

    /// Avoids breaking the view by zooming in too far.
    pub const MIN_ORBIT_DISTANCE: f32 = Eye::PERSPECTIVE_NEAR_PLANE * 2.0;

    /// Cap on the orbital camera radius, as a multiple of the scene bounding box diagonal.
    ///
    /// Only applied when scroll-to-zoom wants to grow the radius further. Zoom-in, rotate,
    /// pan, WASD, and every other form of motion are left alone — this is intentionally a
    /// local restriction on orbital zoom-out only, not a general movement envelope. The 2D
    /// view has its own, separate zoom-out cap (see `ui_2d::MAX_ZOOM_OUT_FACTOR`).
    ///
    /// If the radius already exceeds this (e.g. right after loading) the current radius is
    /// used as the cap instead, so the camera isn't pulled back in.
    const MAX_ORBITAL_ZOOM_OUT_FACTOR: f32 = 5.0;

    fn get_eye(&self) -> Eye {
        Eye {
            world_from_rub_view: IsoTransform::look_at_rh(
                self.pos,
                // Check that the positions we base look target on are far enough
                // apart here because if the eye is this zoomed in, look target
                // likely is a value that can drastically change from small inputs
                // because of float precision.
                if self.pos.distance_squared(self.look_target)
                    < (Self::MIN_ORBIT_DISTANCE * 0.5).powi(2)
                {
                    self.pos + Vec3::Y
                } else {
                    self.look_target
                },
                self.up(),
            )
            .unwrap_or_else(|| IsoTransform::from_translation(self.pos))
            .inverse(),
            fov_y: Some(self.fov_y.unwrap_or(Eye::DEFAULT_FOV_Y)),
        }
    }

    fn from_blueprint(
        ctx: &ViewContext<'_>,
        eye_property: &ViewProperty,
        fov_y: Option<f32>,
    ) -> Result<Self, ViewPropertyQueryError> {
        let kind = eye_property
            .component_or_fallback::<Eye3DKind>(ctx, EyeControls3D::descriptor_kind().component)?;

        let speed = **eye_property.component_or_fallback::<LinearSpeed>(
            ctx,
            EyeControls3D::descriptor_speed().component,
        )?;

        let pos = Vec3::from(eye_property.component_or_fallback::<Position3D>(
            ctx,
            EyeControls3D::descriptor_position().component,
        )?);

        let look_target = Vec3::from(eye_property.component_or_fallback::<Position3D>(
            ctx,
            EyeControls3D::descriptor_look_target().component,
        )?);

        let eye_up = Vec3::from_array(
            eye_property
                .component_or_fallback::<Vector3D>(
                    ctx,
                    EyeControls3D::descriptor_eye_up().component,
                )?
                .0
                .0,
        );

        Ok(Self {
            pos,
            look_target,
            kind,
            speed,
            eye_up,
            did_interact: false,
            fov_y,
        })
    }

    fn copy_from_eye(&mut self, eye: &Eye) {
        self.pos = eye.pos_in_world();
        self.look_target = eye.pos_in_world() + eye.forward_in_world();
        self.eye_up = eye.world_from_rub_view.transform_vector3(Vec3::Y);
        self.fov_y = eye.fov_y;
    }

    /// Saves the subset of eye controls that can change through user input to the blueprint.
    /// Does nothing if no interaction happened.
    fn save_to_blueprint(
        &self,
        ctx: &ViewerContext<'_>,
        eye_property: &ViewProperty,
        old_pos: Vec3,
        old_look_target: Vec3,
        old_eye_up: Vec3,
    ) {
        if !self.did_interact {
            return;
        }

        // If any of these change because of interactions don't use fallback for the other.
        if self.pos != old_pos || self.look_target != old_look_target {
            eye_property.save_blueprint_component(
                ctx,
                &EyeControls3D::descriptor_position(),
                &Position3D::from(self.pos),
            );
            eye_property.save_blueprint_component(
                ctx,
                &EyeControls3D::descriptor_look_target(),
                &Position3D::from(self.look_target),
            );
        }

        if self.eye_up != old_eye_up {
            eye_property.save_blueprint_component(
                ctx,
                &EyeControls3D::descriptor_eye_up(),
                &Vector3D::from(self.eye_up),
            );
        }
    }

    /// Normalized world-direction we are looking at.
    fn fwd(&self) -> Vec3 {
        (self.look_target - self.pos).normalize_or(Vec3::Y)
    }

    /// Normalized up vector, guaranteed to not be parallel to [`Self::fwd`].
    fn up(&self) -> Vec3 {
        let fwd = self.fwd();
        let right = if fwd.dot(Vec3::Z).abs() > 0.9999 {
            Vec3::X
        } else {
            fwd.cross(Vec3::Z)
        };

        let fallback = fwd.cross(right).normalize_or_zero();

        let res = self.eye_up.normalize_or(fallback);

        if res.dot(fwd).abs() > 0.9999 {
            fallback
        } else {
            res
        }
    }

    /// `[-tau/4, +tau/4]`
    fn pitch(&self) -> f32 {
        self.fwd().dot(self.up()).clamp(-1.0, 1.0).asin()
    }

    /// Distance from eye position to look target.
    fn radius(&self) -> f32 {
        self.pos.distance(self.look_target)
    }

    fn rotation(&self) -> Quat {
        glam::camera::rh::view::look_to_quat(self.fwd(), self.up()).inverse()
    }

    fn apply_rotation_and_radius(&mut self, rot: Quat, d: f32) {
        let new_fwd = rot * Vec3::NEG_Z * d; // view-coordinates are RUB
        match self.kind {
            Eye3DKind::FirstPerson => {
                self.look_target = self.pos + new_fwd;
            }
            Eye3DKind::Orbital => {
                self.pos = self.look_target - new_fwd;
            }
        }
    }

    /// Rotate based on a certain number of pixel delta.
    pub fn rotate(&mut self, delta: egui::Vec2) {
        let sensitivity = 0.004; // radians-per-point. TODO(emilk): take fov_y and canvas size into account
        self.rotate_radians(sensitivity * delta);
    }

    /// Rotate based on a yaw/pitch delta in radians.
    fn rotate_radians(&mut self, delta: egui::Vec2) {
        let mut rot = self.rotation();
        let radius = self.radius();

        let old_pitch = self.pitch();

        // 2-dof rotation

        // Apply change in heading:
        #[expect(clippy::disallowed_methods, reason = "`up` returns a unit vector")]
        let heading_delta = Quat::from_axis_angle(self.up(), -delta.x);
        rot = heading_delta * rot;

        // We need to clamp pitch to avoid nadir/zenith singularity:
        let new_pitch = (old_pitch - delta.y).clamp(-Self::MAX_PITCH, Self::MAX_PITCH);
        let pitch_delta = new_pitch - old_pitch;

        // Apply change in pitch:
        rot *= Quat::from_rotation_x(pitch_delta);

        // Avoid numeric drift:
        rot = rot.normalize();

        self.apply_rotation_and_radius(rot, radius);
    }

    /// Rotate around forward axis
    fn roll(&mut self, rect: &egui::Rect, pointer_pos: egui::Pos2, delta: egui::Vec2) {
        let mut rot = self.rotation();
        let radius = self.radius();
        // steering-wheel model
        let rel = pointer_pos - rect.center();
        let delta_angle = delta.rot90().dot(rel) / rel.length_sq();
        let rot_delta = Quat::from_rotation_z(delta_angle);

        let up_in_view = rot.inverse() * self.eye_up;

        rot *= rot_delta;

        // Permanently change our up-axis, at least until the user resets the view:
        self.eye_up = (rot * up_in_view).normalize_or_zero();

        // Prevent numeric drift:
        rot = rot.normalize();

        self.apply_rotation_and_radius(rot, radius);
    }

    /// Given a delta in view-space, translate the eye.
    fn translate(&mut self, delta_in_view: egui::Vec2) {
        let rot = self.rotation();
        let up = rot * Vec3::Y;
        let right = rot * -Vec3::X; // TODO(emilk): why do we need a negation here? O.o

        let translate = delta_in_view.x * right + delta_in_view.y * up;

        self.pos += translate;
        self.look_target += translate;
    }

    fn handle_drag(&mut self, response: &egui::Response, drag_threshold: f32) {
        if response.drag_delta().length() > drag_threshold {
            let roll = response.dragged_by(ROLL_MOUSE)
                || (response.dragged_by(ROLL_MOUSE_ALT)
                    && response
                        .ctx
                        .input(|i| i.modifiers.contains(ROLL_MOUSE_MODIFIER)));
            if roll {
                if let Some(pointer_pos) = response.ctx.pointer_latest_pos() {
                    self.roll(&response.rect, pointer_pos, response.drag_delta());
                }
            } else if response.dragged_by(ROTATE3D_BUTTON) {
                self.rotate(response.drag_delta());
            } else if response.dragged_by(DRAG_PAN3D_BUTTON) {
                // The pan speed is selected to make the panning feel natural for orbit mode,
                // but it should probably take FOV and screen size into account
                let pan_speed = 0.001 * self.speed;
                let delta_in_view = pan_speed as f32 * response.drag_delta();

                self.translate(delta_in_view);
            }
        }
    }

    /// Handle zoom/scroll input.
    fn handle_zoom(&mut self, egui_ctx: &egui::Context, scene_bounding_box: &re_math::BoundingBox) {
        let zoom_factor = egui_ctx.input(|input| {
            // egui's default horizontal_scroll_modifier is shift, which is also our speed-up modifier.
            // This means that a user who wants to speed up scroll-to-zoom will generate a horizontal scroll delta.
            // To support that, we have to check and use the horizontal delta if no vertical delta is present (see: #11813).
            let scroll_delta = input.smooth_scroll_delta.x + input.smooth_scroll_delta.y;
            input.zoom_delta() * (scroll_delta / 200.0).exp()
        });

        if zoom_factor == 1.0 {
            return;
        }

        match self.kind {
            Eye3DKind::Orbital => {
                let radius = self.pos.distance(self.look_target);

                // Cap zoom-out against the scene bounding box. If we're already past the cap
                // (e.g. right after loading) use the current radius instead — no snap-back.
                let max_radius = max_orbital_radius(scene_bounding_box).max(radius);
                let new_radius = (radius / zoom_factor).clamp(Self::MIN_ORBIT_DISTANCE, max_radius);

                // The user may be scrolling to move the camera closer, but are not realizing
                // the radius is now tiny.
                // TODO(emilk): inform the users somehow that scrolling won't help, and that they should use WSAD instead.
                // It might be tempting to start moving the camera here on scroll, but that would is bad for other reasons.

                if f32::MIN_POSITIVE < new_radius {
                    self.pos = self.look_target - self.fwd() * new_radius;
                    self.did_interact = true;
                }
            }
            Eye3DKind::FirstPerson => {
                // Move along the forward axis when zooming in first person mode.
                let delta = (zoom_factor - 1.0) * self.speed as f32;
                let fwd = self.fwd();
                self.pos += delta * fwd;
                self.look_target = self.pos + fwd;
                self.did_interact = true;
            }
        }
    }

    /// Listen to WSAD and QE to move the eye.
    fn handle_keyboard_navigation(&mut self, eye_state: &mut EyeState, egui_ctx: &egui::Context) {
        let mut requires_repaint = false;

        egui_ctx.input(|input| {
            let dt = input.stable_dt.at_most(0.1);

            // X=right, Y=up, Z=back
            let mut local_movement = Vec3::ZERO;
            local_movement.z -= input.key_down(egui::Key::W) as i32 as f32;
            local_movement.z += input.key_down(egui::Key::S) as i32 as f32;
            local_movement.x -= input.key_down(egui::Key::A) as i32 as f32;
            local_movement.x += input.key_down(egui::Key::D) as i32 as f32;
            local_movement.y -= input.key_down(egui::Key::Q) as i32 as f32;
            local_movement.y += input.key_down(egui::Key::E) as i32 as f32;
            local_movement = local_movement.normalize_or_zero();

            let rot = self.rotation();

            let world_movement = rot * (self.speed as f32 * local_movement);

            // If input is zero, don't continue moving with velocity. Since we're no longer interacting
            // we don't want to continue writing to blueprint and creating undo points.
            eye_state.velocity = if local_movement == Vec3::ZERO {
                Vec3::ZERO
            } else {
                egui::lerp(
                    eye_state.velocity..=world_movement,
                    egui::emath::exponential_smooth_factor(0.90, 0.2, dt),
                )
            };
            let delta = eye_state.velocity * dt;

            self.pos += delta;
            self.look_target += delta;

            self.did_interact |= local_movement != Vec3::ZERO;
            requires_repaint = local_movement != Vec3::ZERO
                || eye_state.velocity.length() > 0.01 * self.speed as f32;
        });

        if requires_repaint {
            egui_ctx.request_repaint();
        }
    }

    /// Listen to an active gamepad to move the eye.
    fn handle_gamepad_navigation(
        &mut self,
        eye_state: &mut EyeState,
        egui_ctx: &egui::Context,
        enabled: bool,
    ) -> GamepadNavigationStatus {
        if !enabled {
            return GamepadNavigationStatus::Disconnected;
        }

        re_gamepad::set_event_waker(egui_ctx.ui_waker());

        let dt = egui_ctx.input(|input| input.stable_dt.at_most(0.1));
        let Some(navigation) = re_gamepad::navigation_from_active_gamepad(dt) else {
            return GamepadNavigationStatus::Disconnected;
        };

        if !navigation.is_active() {
            eye_state.velocity = Vec3::ZERO;
            return GamepadNavigationStatus::ConnectedInactive;
        }

        let local_movement = navigation.local_movement;
        let speed = (self.speed as f32) * navigation.speed_multiplier;
        let world_movement = self.rotation() * (speed * local_movement);

        eye_state.velocity = if local_movement == Vec3::ZERO {
            Vec3::ZERO
        } else {
            egui::lerp(
                eye_state.velocity..=world_movement,
                egui::emath::exponential_smooth_factor(0.90, 0.2, dt),
            )
        };
        let delta = eye_state.velocity * dt;

        self.pos += delta;
        self.look_target += delta;

        if navigation.look_delta_radians.length_squared() > 1.0e-6 {
            self.rotate_radians(egui::vec2(
                navigation.look_delta_radians.x,
                navigation.look_delta_radians.y,
            ));
        }

        self.did_interact |= navigation.is_active();
        let requires_repaint =
            navigation.is_active() || eye_state.velocity.length() > 0.01 * self.speed as f32;

        if requires_repaint {
            egui_ctx.request_repaint();
        }

        GamepadNavigationStatus::Active
    }

    fn handle_input(
        &mut self,
        eye_state: &mut EyeState,
        response: &egui::Response,
        drag_threshold: f32,
        scene_bounding_box: &re_math::BoundingBox,
        enable_gamepad_navigation: bool,
    ) -> GamepadNavigationStatus {
        // Modify speed based on modifiers:
        let os = response.ctx.os();
        response.ctx.input(|input| {
            if input.modifiers.contains(SPEED_UP_3D_MODIFIER) {
                self.speed *= 10.0;
            }
            if input.modifiers.contains(RuntimeModifiers::slow_down(&os)) {
                self.speed *= 0.1;
            }
        });

        // Dragging even below the [`drag_threshold`] should be considered interaction.
        // Otherwise we flicker in and out of "has interacted" too quickly.
        self.did_interact |= response.drag_delta().length() > 0.0;

        self.handle_drag(response, drag_threshold);

        if response.hovered() {
            self.handle_zoom(&response.ctx, scene_bounding_box);
        }

        if response.has_focus() {
            self.handle_keyboard_navigation(eye_state, &response.ctx);
        } else if response.clicked() || self.did_interact {
            response.request_focus();
        }

        let gamepad_navigation_status =
            self.handle_gamepad_navigation(eye_state, &response.ctx, enable_gamepad_navigation);

        if self.did_interact {
            eye_state.last_interaction_time = Some(response.ctx.time());
        }

        gamepad_navigation_status
    }
}

/// Cap on the orbital zoom-out radius, derived from the scene bounding box diagonal.
///
/// Returns `1.0e17` (a large fallback that avoids infinities downstream) when no usable scene
/// bounding box is available.
fn max_orbital_radius(scene_bounding_box: &re_math::BoundingBox) -> f32 {
    // `1.0e17` fallback is chosen with generous margin of an observed crash due to infinity.
    let fallback = 1.0e17;

    if !scene_bounding_box.is_finite() || scene_bounding_box.is_nothing() {
        return fallback;
    }
    let scene_diagonal = scene_bounding_box.size().length();
    if !scene_diagonal.is_finite() || scene_diagonal <= 0.0 {
        return fallback;
    }
    (scene_diagonal * EyeController::MAX_ORBITAL_ZOOM_OUT_FACTOR)
        .max(EyeController::MIN_ORBIT_DISTANCE)
}

pub fn find_camera(cameras: &[PinholeWrapper], needle: &EntityPath) -> Option<Eye> {
    let mut found_camera = None;

    for camera in cameras {
        if &camera.ent_path == needle {
            if found_camera.is_some() {
                return None; // More than one camera
            }
            found_camera = Some(camera);
        }
    }

    found_camera.and_then(Eye::from_camera)
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t) * (1. - t)
}

impl EyeState {
    /// Sets the eye in an interpolation state, which completes after [`EyeInterpolation::target_time`]
    /// or when the interpolated eye has reached the eye either defined in blueprint or from the eye we're
    /// currently tracking.
    pub fn start_interpolation(&mut self) {
        if let Some(start) = self.last_eye {
            self.interpolation = Some(EyeInterpolation {
                elapsed_time: 0.0,
                start,
            });
        }
    }

    fn stop_interpolation(&mut self) {
        self.interpolation = None;
    }

    /// Gets and updates the current target eye from/to the blueprint.
    fn control_and_sync_with_blueprint(
        &mut self,
        ctx: &ViewContext<'_>,
        eye_property: &ViewProperty,
        response: &egui::Response,
        cameras: &[PinholeWrapper],
        bounding_boxes: &SceneBoundingBoxes,
        enable_gamepad_navigation: bool,
    ) -> Result<Eye, ViewPropertyQueryError> {
        let mut eye_controller = EyeController::from_blueprint(ctx, eye_property, self.fov_y)?;

        // Save values before mutating the eye to check if they changed later.
        let EyeController {
            pos: old_pos,
            look_target: old_look_target,
            eye_up: old_eye_up,
            ..
        } = eye_controller;

        if let Some(gamepad_interaction) = &self.gamepad_interaction {
            eye_controller.pos = gamepad_interaction.pos;
            eye_controller.look_target = gamepad_interaction.look_target;
            eye_controller.eye_up = gamepad_interaction.eye_up;
        }

        let mut drag_threshold = 0.0;

        let tracking_entity = eye_property
            .component_or_empty::<re_sdk_types::components::EntityPath>(
                EyeControls3D::descriptor_tracking_entity().component,
            )?
            .filter(|tracking_entity| !tracking_entity.is_empty());

        if let Some(tracking_entity) = &tracking_entity {
            let tracking_entity = EntityPath::from(tracking_entity.as_str());
            if find_camera(cameras, &tracking_entity).is_some() {
                drag_threshold = 0.04;
            }
        }

        // Handle spinning before inputs because some inputs depend on view direction.
        self.handle_spinning(ctx, eye_property, &mut eye_controller)?;

        // We do input before tracking entity, because the input can cause the eye
        // to stop tracking.
        let gamepad_navigation_status = eye_controller.handle_input(
            self,
            response,
            drag_threshold,
            &bounding_boxes.current,
            enable_gamepad_navigation,
        );

        match gamepad_navigation_status {
            GamepadNavigationStatus::Active => {
                self.gamepad_interaction = Some(GamepadInteraction {
                    pos: eye_controller.pos,
                    look_target: eye_controller.look_target,
                    eye_up: eye_controller.eye_up,
                });
            }
            GamepadNavigationStatus::ConnectedInactive | GamepadNavigationStatus::Disconnected => {
                if self.gamepad_interaction.take().is_some() {
                    eye_controller.did_interact = true;
                }
            }
        }

        // If we interacted we write to the blueprint so reset spin offset.
        if eye_controller.did_interact {
            self.spin = None;
        }

        // Gamepad input is not tracked by egui's `is_interacting` undo heuristic. Avoid creating
        // one undo point per poll frame by only writing the final pose when the gamepad returns to
        // neutral or disconnects.
        // TODO(michael): find a nicer way to handle this, e.g. through a dedicated `interacting()` function.
        if gamepad_navigation_status != GamepadNavigationStatus::Active {
            eye_controller.save_to_blueprint(
                ctx.viewer_ctx,
                eye_property,
                old_pos,
                old_look_target,
                old_eye_up,
            );
        }

        if let Some(tracked_eye) = self.handle_tracking_entity(
            ctx,
            eye_property,
            cameras,
            bounding_boxes,
            &mut eye_controller,
            old_pos,
            old_look_target,
            old_eye_up,
            tracking_entity.as_ref(),
        ) {
            return Ok(tracked_eye);
        }

        self.last_look_target = Some(eye_controller.look_target);
        self.last_orbit_radius = Some(eye_controller.pos.distance(eye_controller.look_target));
        self.last_eye_up = Some(eye_controller.up());

        Ok(eye_controller.get_eye())
    }

    /// Handles both tracking and clearing tracked entity.
    ///
    /// If we are tracking an entity, this will return the current eye we should use.
    fn handle_tracking_entity(
        &mut self,
        ctx: &ViewContext<'_>,
        eye_property: &ViewProperty,
        cameras: &[PinholeWrapper],
        bounding_boxes: &SceneBoundingBoxes,
        eye_controller: &mut EyeController,
        old_pos: Vec3,
        old_look_target: Vec3,
        old_eye_up: Vec3,
        tracking_entity: Option<&re_sdk_types::components::EntityPath>,
    ) -> Option<Eye> {
        if let Some(tracking_entity) = &tracking_entity {
            let tracking_entity = EntityPath::from(tracking_entity.as_str());

            let new_tracking = self.last_tracked_entity.as_ref() != Some(&tracking_entity);
            if new_tracking {
                self.start_interpolation();
                self.last_tracked_entity = Some(tracking_entity.clone());
            }

            // If the position that doesn't move by changing the eye's rotation changed.
            let did_eye_orbit_center_change = match eye_controller.kind {
                Eye3DKind::FirstPerson => eye_controller.pos != old_pos,
                Eye3DKind::Orbital => eye_controller.look_target != old_look_target,
            };

            if let Some(target_eye) = find_camera(cameras, &tracking_entity) {
                if eye_controller.did_interact
                    && (eye_controller.pos != old_pos
                        || eye_controller.look_target != old_look_target)
                {
                    // When we stop tracking, set the blueprint eye state to the tracked view.
                    eye_controller.copy_from_eye(&target_eye);
                    eye_controller.save_to_blueprint(
                        ctx.viewer_ctx,
                        eye_property,
                        old_pos,
                        old_look_target,
                        old_eye_up,
                    );
                    eye_property.clear_blueprint_component(
                        ctx.viewer_ctx,
                        EyeControls3D::descriptor_tracking_entity(),
                    );
                } else {
                    return Some(target_eye);
                }
            } else {
                // Note that we may want to focus on an _instance_ instead in the future:
                // The problem with that is that there may be **many** instances (think point cloud)
                // and they may not be consistent over time.
                // -> we don't know the bounding box of every instance (right now)
                // -> tracking instances over time may not be desired
                //    (this can happen with entities as well, but is less likely).
                //
                // For future reference, it's also worth pointing out that for interactions in the view we
                // already have the 3D position:
                // if let Some(SelectedSpaceContext::ThreeD {
                //     pos: Some(clicked_point),
                //     ..
                // }) = ctx.selection_state().hovered_space_context()

                if let Some(entity_bbox) = bounding_boxes
                    .region_of_interest_per_entity
                    .get(&tracking_entity.hash())
                {
                    // If we're tracking something new, set the current position & look target to the correct view.
                    if new_tracking {
                        let fwd = eye_controller.fwd();
                        let radius = entity_bbox.centered_bounding_sphere_radius() * 1.5;
                        let radius = if radius < 0.0001 {
                            // Handle zero-sized bounding boxes:
                            (bounding_boxes
                                .region_of_interest_current
                                .centered_bounding_sphere_radius()
                                * 1.5)
                                .at_least(0.02)
                        } else {
                            radius
                        };
                        eye_controller.pos = eye_controller.look_target - fwd * radius;
                        // Force write of pos and look target to not use fallbacks for that.
                        eye_property.save_blueprint_component(
                            ctx.viewer_ctx,
                            &EyeControls3D::descriptor_position(),
                            &Position3D::from(eye_controller.pos),
                        );

                        eye_property.save_blueprint_component(
                            ctx.viewer_ctx,
                            &EyeControls3D::descriptor_look_target(),
                            &Position3D::from(eye_controller.look_target),
                        );
                    }

                    let orbit_radius = eye_controller.pos.distance(eye_controller.look_target);

                    let pos = entity_bbox.center();

                    let fwd = eye_controller.fwd();

                    match eye_controller.kind {
                        Eye3DKind::FirstPerson => {
                            eye_controller.pos = pos;
                            eye_controller.look_target = pos + fwd;
                        }
                        Eye3DKind::Orbital => {
                            eye_controller.look_target = pos;
                            eye_controller.pos = pos - fwd * orbit_radius;
                        }
                    }
                }

                self.last_look_target = Some(eye_controller.look_target);
                self.last_eye_up = Some(eye_controller.eye_up);
                self.last_orbit_radius =
                    Some(eye_controller.pos.distance(eye_controller.look_target));

                // When we stop tracking, set the blueprint eye state to the tracked view.
                if eye_controller.did_interact && did_eye_orbit_center_change {
                    eye_controller.save_to_blueprint(
                        ctx.viewer_ctx,
                        eye_property,
                        old_pos,
                        old_look_target,
                        old_eye_up,
                    );

                    eye_property.clear_blueprint_component(
                        ctx.viewer_ctx,
                        EyeControls3D::descriptor_tracking_entity(),
                    );
                } else {
                    return Some(eye_controller.get_eye());
                }
            }
        } else {
            self.last_tracked_entity = None;
        }

        None
    }

    /// Spins the view if `spin_speed` isn't zero.
    fn handle_spinning(
        &mut self,
        ctx: &ViewContext<'_>,
        eye_property: &ViewProperty,
        eye_controller: &mut EyeController,
    ) -> Result<(), ViewPropertyQueryError> {
        let spin_speed = **eye_property.component_or_fallback::<AngularSpeed>(
            ctx,
            EyeControls3D::descriptor_spin_speed().component,
        )?;

        let mut apply_spin = |spin| {
            #[expect(clippy::disallowed_methods, reason = "`up` returns a unit vector")]
            let quat = Quat::from_axis_angle(eye_controller.up(), spin as f32);

            let fwd = quat * eye_controller.fwd();

            match eye_controller.kind {
                Eye3DKind::FirstPerson => {
                    eye_controller.look_target = eye_controller.pos + fwd;
                }
                Eye3DKind::Orbital => {
                    let d = eye_controller.pos.distance(eye_controller.look_target);
                    eye_controller.pos = eye_controller.look_target - fwd * d;
                }
            }
        };

        if spin_speed != 0.0 {
            let spin = self.spin.get_or_insert_default();

            *spin += spin_speed * ctx.egui_ctx().input(|i| i.stable_dt as f64).at_most(0.1);
            *spin %= std::f64::consts::TAU;

            apply_spin(*spin);

            // Request repaint if we're spinning.
            ctx.egui_ctx().request_repaint();
        }
        // If we just stopped spinning write new position to the blueprint.
        else if let Some(spin) = self.spin.take() {
            apply_spin(spin);
            eye_controller.did_interact = true;
        }

        Ok(())
    }

    pub fn focus_entity(
        &self,
        ctx: &ViewContext<'_>,
        cameras: &[PinholeWrapper],
        bounding_boxes: &SceneBoundingBoxes,
        eye_property: &ViewProperty,
        focused_entity: &EntityPath,
    ) -> Result<(), ViewPropertyQueryError> {
        let mut eye_controller = EyeController::from_blueprint(ctx, eye_property, self.fov_y)?;
        eye_controller.did_interact = true;
        let EyeController {
            pos: old_pos,
            look_target: old_look_target,
            eye_up: old_eye_up,
            ..
        } = eye_controller;
        // Focusing cameras is not something that happens now, since those are always tracked.
        if let Some(target_eye) = find_camera(cameras, focused_entity) {
            eye_controller.copy_from_eye(&target_eye);
        } else if let Some(entity_bbox) = bounding_boxes
            .region_of_interest_per_entity
            .get(&focused_entity.hash())
        {
            let fwd = self
                .last_eye
                .map(|eye| eye.forward_in_world())
                .unwrap_or_else(|| Vec3::splat(f32::sqrt(1.0 / 3.0)));
            let radius = entity_bbox.centered_bounding_sphere_radius() * 1.5;
            let radius = if radius < 0.0001 {
                // Handle zero-sized bounding boxes:
                (bounding_boxes
                    .region_of_interest_current
                    .centered_bounding_sphere_radius()
                    * 1.5)
                    .at_least(0.02)
            } else {
                radius
            };
            eye_controller.look_target = entity_bbox.center();
            eye_controller.pos = eye_controller.look_target - fwd * radius;
        }

        eye_controller.save_to_blueprint(
            ctx.viewer_ctx,
            eye_property,
            old_pos,
            old_look_target,
            old_eye_up,
        );

        eye_property
            .clear_blueprint_component(ctx.viewer_ctx, EyeControls3D::descriptor_tracking_entity());

        Ok(())
    }

    pub fn focus_point(
        &self,
        ctx: &ViewContext<'_>,
        bounding_boxes: &SceneBoundingBoxes,
        eye_property: &ViewProperty,
        focused_entity: &EntityPath,
        point_in_space: Vec3,
    ) -> Result<(), ViewPropertyQueryError> {
        let mut eye_controller = EyeController::from_blueprint(ctx, eye_property, self.fov_y)?;
        eye_controller.did_interact = true;

        let EyeController {
            pos: old_pos,
            look_target: old_look_target,
            eye_up: old_eye_up,
            ..
        } = eye_controller;

        let fwd = self
            .last_eye
            .map(|eye| eye.forward_in_world())
            .unwrap_or_else(|| Vec3::splat(f32::sqrt(1.0 / 3.0)));

        // Compute the distance from the current camera to the target point
        let current_eye_pos = self
            .last_eye
            .map(|eye| eye.pos_in_world())
            .unwrap_or(old_pos);
        let distance_to_target = current_eye_pos.distance(point_in_space);

        // Compute a radius from the target entity's bounding sphere
        let bbox_radius = bounding_boxes
            .per_entity
            .get(&focused_entity.hash())
            .map(|bbox| bbox.centered_bounding_sphere_radius() * 1.5)
            .filter(|radius| *radius >= 0.0001);

        // Use the minimum of both to avoid large jumps of the camera when clicking a nearby point
        let radius = bbox_radius
            .map(|bbox_radius| bbox_radius.min(distance_to_target))
            .unwrap_or(distance_to_target)
            .at_least(0.02);

        eye_controller.look_target = point_in_space;
        eye_controller.pos = point_in_space - fwd * radius;

        eye_controller.save_to_blueprint(
            ctx.viewer_ctx,
            eye_property,
            old_pos,
            old_look_target,
            old_eye_up,
        );
        eye_property
            .clear_blueprint_component(ctx.viewer_ctx, EyeControls3D::descriptor_tracking_entity());
        Ok(())
    }

    pub fn update(
        &mut self,
        ctx: &ViewContext<'_>,
        response: &egui::Response,
        pinhole_cameras: &[PinholeWrapper],
        bounding_boxes: &SceneBoundingBoxes,
        enable_gamepad_navigation: bool,
    ) -> Result<Eye, ViewPropertyQueryError> {
        let eye_property = ViewProperty::from_archetype::<EyeControls3D>(ctx);

        let target_eye = self.control_and_sync_with_blueprint(
            ctx,
            &eye_property,
            response,
            pinhole_cameras,
            bounding_boxes,
            enable_gamepad_navigation,
        )?;

        // If we use fallbacks for position and look target, continue to
        // interpolate to the new default eye. This gives much better robustness
        // with scenes that change over time.
        if eye_property
            .component_or_empty::<Position3D>(EyeControls3D::descriptor_position().component)?
            .is_none()
            && eye_property
                .component_or_empty::<Position3D>(
                    EyeControls3D::descriptor_look_target().component,
                )?
                .is_none()
        {
            // Calling [`Self::start_interpolation`] restarts the interpolation state.
            self.start_interpolation();
        }

        // Disable eye animations in tests
        let eye = if !ctx.egui_ctx().is_test()
            && let Some(interpolation) = &mut self.interpolation
            && let Some(target_time) =
                EyeInterpolation::target_time(&interpolation.start, &target_eye)
        {
            interpolation.elapsed_time += ctx.egui_ctx().input(|i| i.stable_dt).at_most(0.1);

            let t = interpolation.elapsed_time / target_time;
            let t = t.clamp(0.0, 1.0);
            let t = ease_out(t);

            if t < 1.0 {
                // Make sure to repaint if we're interpolating.
                ctx.egui_ctx().request_repaint();

                interpolation.start.lerp(&target_eye, t)
            } else {
                self.stop_interpolation();
                target_eye
            }
        } else {
            self.stop_interpolation();
            target_eye
        };

        self.last_eye = Some(eye);

        Ok(eye)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An eye at the origin looking down -Z, which is forward in our RUB view space.
    fn frustum() -> ExtendedEyeFrustum {
        ExtendedEyeFrustum::new(
            &Eye {
                world_from_rub_view: IsoTransform::IDENTITY,
                fov_y: Some(Eye::DEFAULT_FOV_Y),
            },
            16.0 / 9.0,
        )
        .expect("a perspective eye has a frustum")
    }

    fn unit_box_at(center: Vec3) -> re_math::BoundingBox {
        re_math::BoundingBox::from_center_size(center, Vec3::ONE)
    }

    #[test]
    fn box_straight_ahead_is_inside_and_one_behind_is_not() {
        assert!(!frustum().is_fully_outside(&unit_box_at(vec3(0.0, 0.0, -10.0))));
        assert!(frustum().is_fully_outside(&unit_box_at(vec3(0.0, 0.0, 10.0))));
    }

    #[test]
    fn box_far_off_to_the_side_or_above_is_outside() {
        assert!(frustum().is_fully_outside(&unit_box_at(vec3(100.0, 0.0, -10.0))));
        assert!(frustum().is_fully_outside(&unit_box_at(vec3(-100.0, 0.0, -10.0))));
        assert!(frustum().is_fully_outside(&unit_box_at(vec3(0.0, 100.0, -10.0))));
        assert!(frustum().is_fully_outside(&unit_box_at(vec3(0.0, -100.0, -10.0))));
    }

    /// A box wide enough to reach across the whole view stays inside, even though every one of its
    /// corners sits outside some plane.
    #[test]
    fn box_enclosing_the_eye_is_inside() {
        let big =
            re_math::BoundingBox::from_center_size(vec3(0.0, 0.0, -10.0), Vec3::splat(1000.0));
        assert!(!frustum().is_fully_outside(&big));
    }

    /// A box at the edge of a very wide field of view is inside.
    #[test]
    fn box_at_the_edge_of_a_wide_field_of_view_is_inside() {
        let fov_y = 170.0_f32.to_radians();
        let frustum = ExtendedEyeFrustum::new(
            &Eye {
                world_from_rub_view: IsoTransform::IDENTITY,
                fov_y: Some(fov_y),
            },
            16.0 / 9.0,
        )
        .expect("a perspective eye has a frustum");

        let depth = 10.0;
        let just_inside_the_top = (0.49 * fov_y).tan() * depth;
        assert!(!frustum.is_fully_outside(&unit_box_at(vec3(0.0, just_inside_the_top, -depth))));
    }

    #[test]
    fn orthographic_eye_has_no_frustum() {
        let eye = Eye {
            world_from_rub_view: IsoTransform::IDENTITY,
            fov_y: None,
        };
        assert!(ExtendedEyeFrustum::new(&eye, 16.0 / 9.0).is_none());
    }

    /// The frustum opens up wider than the viewport, so something just outside the edge still
    /// counts as inside.
    #[test]
    fn box_just_outside_the_viewport_edge_is_inside() {
        let half_fov_y = 0.5 * Eye::DEFAULT_FOV_Y;
        let depth = 10.0;
        let just_past_the_top = half_fov_y.tan() * depth * 1.1;
        assert!(!frustum().is_fully_outside(&unit_box_at(vec3(0.0, just_past_the_top, -depth))));
    }
}
