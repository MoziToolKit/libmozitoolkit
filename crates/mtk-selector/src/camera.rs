//! Blender-style 3D orbit/pan/zoom/fly camera with Perspective <-> Top-Down Ortho switching,
//! frustum extraction for visibility-driven chunk streaming, and screen projection for Gizmo picking.

use glam::{Mat3, Mat4, Vec2, Vec3, Vec4};

use crate::protocol::SelectionBox;
use crate::state::gizmo::Ray;
use crate::state::ViewMode;

/// Minimum perspective orbit distance (safely above `z_near = 0.25` for close-up block inspection).
pub const MIN_DISTANCE: f32 = 1.5;
/// Maximum orbit distance for expansive Minecraft saves.
pub const MAX_DISTANCE: f32 = 3600.0;
/// Blender default turntable sensitivity (`0.4°` per logical pixel, `DNA_userdef_types.h`).
const ORBIT_SENSITIVITY_RAD_PER_PX: f32 = 0.4_f32 * (std::f32::consts::PI / 180.0);
/// Blender exact discrete wheel zoom step (`1.2x` out / `1/1.2x` in, `view3d_navigate_view_zoom.cc`).
pub const WHEEL_ZOOM_FACTOR: f32 = 1.2;
/// Top-down near-vertical pitch used during `Perspective3D <-> TopDownOrtho` transitions.
const TOP_DOWN_TRANSITION_PITCH: f32 = std::f32::consts::FRAC_PI_2 - 1e-3;
/// Default Blender-style smooth view duration for mode switches & focus glides (seconds).
const SMOOTH_VIEW_DURATION_SECS: f32 = 0.28;
/// Subtle inertial landing duration when opening a world (seconds).
const INTRO_SETTLE_DURATION_SECS: f32 = 0.75;

/// Easing curve for smooth camera transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransitionEasing {
    /// Blender `SmoothView` cubic smoothstep (`3t² - 2t³`, `view3d_navigate_smoothview.cc:520`).
    SmoothStep,
    /// Inertial deceleration (`1 - (1 - t)³`) for initial world load settle.
    EaseOutCubic,
}

impl TransitionEasing {
    #[inline]
    fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::SmoothStep => t * t * (3.0 - 2.0 * t),
            Self::EaseOutCubic => {
                let inv = 1.0 - t;
                1.0 - inv * inv * inv
            }
        }
    }
}

/// Active smooth camera transition (Blender `SmoothView3DStore` equivalent).
#[derive(Debug, Clone)]
struct CameraTransition {
    src_target: Vec3,
    dst_target: Vec3,
    src_distance: f32,
    dst_distance: f32,
    src_yaw: f32,
    yaw_delta: f32,
    src_pitch: f32,
    dst_pitch: f32,
    src_ortho_blend: f32,
    dst_ortho_blend: f32,
    /// Target mode applied when the transition finishes (`TopDownOrtho` switches at `t = 1.0`).
    final_mode: ViewMode,
    /// Final `distance` committed when settling into `TopDownOrtho` (matched to visible height).
    final_ortho_distance: Option<f32>,
    elapsed: f32,
    duration: f32,
    easing: TransitionEasing,
}

/// Drift-free snapshot captured at the start of an Auto-Depth orbit drag
/// (mirrors Blender's `ViewOpsData::init` + `dyn_ofs` in `view3d_navigate.cc`).
#[derive(Debug, Clone, Copy)]
pub struct OrbitAnchor {
    /// World-space surface pivot picked under the mouse cursor at MMB press.
    pub pivot: Vec3,
    /// Camera `target` captured right after retargeting depth along the view axis.
    pub init_target: Vec3,
    /// Initial orthonormal camera-to-world basis `[right, up, back]`.
    pub init_basis: Mat3,
    /// Initial yaw & pitch at orbit start.
    pub init_yaw: f32,
    pub init_pitch: f32,
    /// Accumulated logical-pixel pointer travel since orbit start.
    pub accum_dx: f32,
    pub accum_dy: f32,
}

/// Six normalized inward-facing frustum planes (`n.x * x + n.y * y + n.z * z + d >= 0` is inside).
#[derive(Debug, Clone, Copy)]
pub struct Frustum {
    pub planes: [Vec4; 6],
}

impl Frustum {
    /// Extracts 6 frustum planes from a wgpu (`[0..1]` depth) `view_proj` matrix (Gribb-Hartmann).
    pub fn from_view_proj(vp: Mat4) -> Self {
        let r0 = vp.row(0);
        let r1 = vp.row(1);
        let r2 = vp.row(2);
        let r3 = vp.row(3);

        let raw = [
            r3 + r0, // Left
            r3 - r0, // Right
            r3 + r1, // Bottom
            r3 - r1, // Top
            r2,      // Near (wgpu z >= 0)
            r3 - r2, // Far  (wgpu z <= w)
        ];
        let mut planes = [Vec4::ZERO; 6];
        for (i, p) in raw.into_iter().enumerate() {
            let len = p.truncate().length();
            planes[i] = if len > 1e-6 { p / len } else { p };
        }
        Self { planes }
    }

    /// Returns `true` if the world-space AABB `[min, max]` intersects or lies inside the frustum.
    pub fn intersects_aabb(&self, min: Vec3, max: Vec3) -> bool {
        for p in &self.planes {
            let px = if p.x >= 0.0 { max.x } else { min.x };
            let py = if p.y >= 0.0 { max.y } else { min.y };
            let pz = if p.z >= 0.0 { max.z } else { min.z };
            if p.x * px + p.y * py + p.z * pz + p.w < 0.0 {
                return false;
            }
        }
        true
    }
}

/// Blender-aligned viewport camera operating in Minecraft world coordinates (`+Y` up).
#[derive(Debug, Clone)]
pub struct SelectorCamera {
    /// Orbit pivot target in world coordinates.
    pub target: Vec3,
    /// Distance from camera eye to `target`.
    pub distance: f32,
    /// Horizontal yaw in radians (`0` looks toward `-Z` north).
    pub yaw: f32,
    /// Vertical pitch in radians (`> 0` looks downward from above).
    pub pitch: f32,
    /// Vertical FOV in radians for perspective projection.
    pub fov_y: f32,
    /// Saved 3D perspective orientation restored when explicitly toggling off `TopDownOrtho`.
    saved_3d_yaw: f32,
    saved_3d_pitch: f32,
    /// Active view mode.
    pub mode: ViewMode,
    /// Homogeneous projection blend (`0.0` = pure perspective, `1.0` = pure orthographic) used
    /// during smooth `Perspective3D <-> TopDownOrtho` transitions for zero-snap framing.
    ortho_blend: f32,
    /// Active smooth camera transition (canceled immediately on manual navigation input).
    transition: Option<CameraTransition>,
}

impl SelectorCamera {
    pub fn new(target: Vec3, distance: f32) -> Self {
        Self {
            target,
            distance: distance.clamp(MIN_DISTANCE, MAX_DISTANCE),
            yaw: 0.65,
            pitch: 0.62,
            fov_y: 50.0_f32.to_radians(),
            saved_3d_yaw: 0.65,
            saved_3d_pitch: 0.62,
            mode: ViewMode::Perspective3D,
            ortho_blend: 0.0,
            transition: None,
        }
    }

    /// Returns the intended view mode (reflects the destination mode while a transition is in flight).
    #[inline]
    pub fn intended_mode(&self) -> ViewMode {
        self.transition
            .as_ref()
            .map(|tr| tr.final_mode)
            .unwrap_or(self.mode)
    }

    /// Cancels any active smooth transition immediately, keeping the current interpolated pose.
    pub fn cancel_transition(&mut self) {
        if self.transition.take().is_some() && self.mode == ViewMode::Perspective3D {
            self.ortho_blend = 0.0;
        }
    }

    /// Advances any active smooth transition by `dt` seconds. Returns `true` if still animating.
    pub fn update_transition(&mut self, dt: f32) -> bool {
        let Some(mut tr) = self.transition.take() else {
            return false;
        };
        tr.elapsed += dt.max(0.0);
        let raw_t = if tr.duration > 1e-4 {
            (tr.elapsed / tr.duration).clamp(0.0, 1.0)
        } else {
            1.0
        };

        if raw_t >= 1.0 {
            self.target = tr.dst_target;
            match tr.final_mode {
                ViewMode::TopDownOrtho => {
                    self.mode = ViewMode::TopDownOrtho;
                    self.distance = tr
                        .final_ortho_distance
                        .unwrap_or(tr.dst_distance)
                        .clamp(MIN_DISTANCE, MAX_DISTANCE);
                    self.yaw = 0.0;
                    self.pitch = std::f32::consts::FRAC_PI_2 - 1e-4;
                    self.ortho_blend = 0.0;
                }
                ViewMode::Perspective3D => {
                    self.mode = ViewMode::Perspective3D;
                    self.distance = tr.dst_distance.clamp(MIN_DISTANCE, MAX_DISTANCE);
                    self.yaw = tr.src_yaw + tr.yaw_delta;
                    self.pitch = tr.dst_pitch.clamp(-1.52, 1.52);
                    self.saved_3d_yaw = self.yaw;
                    self.saved_3d_pitch = self.pitch;
                    self.ortho_blend = 0.0;
                }
            }
            return false;
        }

        let k = tr.easing.eval(raw_t);
        self.target = tr.src_target.lerp(tr.dst_target, k);
        self.distance = (tr.src_distance + (tr.dst_distance - tr.src_distance) * k)
            .clamp(MIN_DISTANCE, MAX_DISTANCE);
        self.yaw = tr.src_yaw + tr.yaw_delta * k;
        self.pitch = (tr.src_pitch + (tr.dst_pitch - tr.src_pitch) * k)
            .clamp(-1.52, TOP_DOWN_TRANSITION_PITCH);
        self.ortho_blend =
            (tr.src_ortho_blend + (tr.dst_ortho_blend - tr.src_ortho_blend) * k).clamp(0.0, 1.0);
        self.transition = Some(tr);
        true
    }

    /// Starts a subtle inertial settle animation from a small angular/distance offset into the
    /// initial landing pose right when the selector window first appears.
    pub fn start_intro_settle(&mut self) {
        if self.mode != ViewMode::Perspective3D {
            return;
        }
        let dst_target = self.target;
        let dst_distance = self.distance.clamp(MIN_DISTANCE, MAX_DISTANCE);
        let dst_yaw = self.yaw;
        let dst_pitch = self.pitch.clamp(-1.45, 1.45);

        let src_yaw = dst_yaw - 0.18;
        let src_pitch = (dst_pitch + 0.08).clamp(-1.45, 1.45);
        let src_distance = (dst_distance * 1.16).clamp(MIN_DISTANCE, MAX_DISTANCE);

        self.yaw = src_yaw;
        self.pitch = src_pitch;
        self.distance = src_distance;
        self.ortho_blend = 0.0;
        self.saved_3d_yaw = dst_yaw;
        self.saved_3d_pitch = dst_pitch;

        self.transition = Some(CameraTransition {
            src_target: dst_target,
            dst_target,
            src_distance,
            dst_distance,
            src_yaw,
            yaw_delta: shortest_angle_delta(src_yaw, dst_yaw),
            src_pitch,
            dst_pitch,
            src_ortho_blend: 0.0,
            dst_ortho_blend: 0.0,
            final_mode: ViewMode::Perspective3D,
            final_ortho_distance: None,
            elapsed: 0.0,
            duration: INTRO_SETTLE_DURATION_SECS,
            easing: TransitionEasing::EaseOutCubic,
        });
    }

    /// Smoothly transitions between `Perspective3D` and `TopDownOrtho` (Blender `Numpad 7` SmoothView),
    /// matching visible framing and blending perspective <-> orthographic projection seamlessly.
    pub fn animate_to_mode(&mut self, target_mode: ViewMode) {
        if self.intended_mode() == target_mode && self.transition.is_none() {
            return;
        }
        let tan_half = (self.fov_y * 0.5).tan();

        match target_mode {
            ViewMode::TopDownOrtho => {
                // Only remember the user's 3D orientation if we aren't already mid-transition to TopDown.
                let already_heading_top = self
                    .transition
                    .as_ref()
                    .is_some_and(|tr| tr.final_mode == ViewMode::TopDownOrtho);
                if self.mode == ViewMode::Perspective3D && !already_heading_top {
                    self.saved_3d_yaw = self.yaw;
                    self.saved_3d_pitch = self.pitch.clamp(-1.45, 1.45);
                }
                if self.mode == ViewMode::TopDownOrtho {
                    self.transition = None;
                    self.ortho_blend = 0.0;
                    return;
                }

                let desired_hh = (self.distance * tan_half).clamp(MIN_DISTANCE, 2200.0);
                let dst_ortho_dist = (desired_hh / 0.65).clamp(MIN_DISTANCE, MAX_DISTANCE);
                let matched_persp_dist = (desired_hh / tan_half).clamp(MIN_DISTANCE, MAX_DISTANCE);

                self.transition = Some(CameraTransition {
                    src_target: self.target,
                    dst_target: self.target,
                    src_distance: self.distance,
                    dst_distance: matched_persp_dist,
                    src_yaw: self.yaw,
                    yaw_delta: shortest_angle_delta(self.yaw, 0.0),
                    src_pitch: self.pitch,
                    dst_pitch: TOP_DOWN_TRANSITION_PITCH,
                    src_ortho_blend: self.ortho_blend,
                    dst_ortho_blend: 1.0,
                    final_mode: ViewMode::TopDownOrtho,
                    final_ortho_distance: Some(dst_ortho_dist),
                    elapsed: 0.0,
                    duration: SMOOTH_VIEW_DURATION_SECS,
                    easing: TransitionEasing::SmoothStep,
                });
            }
            ViewMode::Perspective3D => {
                if self.mode == ViewMode::TopDownOrtho {
                    // Enter Perspective3D at ortho_blend = 1.0 with exact matching framing (0-px pop).
                    let hh = self.ortho_half_height();
                    let matched_persp_dist = (hh / tan_half).clamp(MIN_DISTANCE, MAX_DISTANCE);
                    self.mode = ViewMode::Perspective3D;
                    self.yaw = 0.0;
                    self.pitch = TOP_DOWN_TRANSITION_PITCH;
                    self.distance = matched_persp_dist;
                    self.ortho_blend = 1.0;
                }

                let dst_yaw = self.saved_3d_yaw;
                let dst_pitch = self.saved_3d_pitch.clamp(-1.45, 1.45);

                self.transition = Some(CameraTransition {
                    src_target: self.target,
                    dst_target: self.target,
                    src_distance: self.distance,
                    dst_distance: self.distance,
                    src_yaw: self.yaw,
                    yaw_delta: shortest_angle_delta(self.yaw, dst_yaw),
                    src_pitch: self.pitch,
                    dst_pitch,
                    src_ortho_blend: self.ortho_blend,
                    dst_ortho_blend: 0.0,
                    final_mode: ViewMode::Perspective3D,
                    final_ortho_distance: None,
                    elapsed: 0.0,
                    duration: SMOOTH_VIEW_DURATION_SECS,
                    easing: TransitionEasing::SmoothStep,
                });
            }
        }
    }

    /// Smoothly toggles between `Perspective3D` and `TopDownOrtho`.
    pub fn toggle_top_down_smooth(&mut self) -> ViewMode {
        let next = match self.intended_mode() {
            ViewMode::Perspective3D => ViewMode::TopDownOrtho,
            ViewMode::TopDownOrtho => ViewMode::Perspective3D,
        };
        self.animate_to_mode(next);
        next
    }

    /// Smoothly glides the camera to a new `(target, distance)` while preserving current orientation
    /// and mode (Blender `Frame Selected` SmoothView).
    pub fn animate_focus(&mut self, dst_target: Vec3, dst_distance: f32) {
        let dst_distance = dst_distance.clamp(MIN_DISTANCE, MAX_DISTANCE);
        let final_mode = self.mode;
        self.transition = Some(CameraTransition {
            src_target: self.target,
            dst_target,
            src_distance: self.distance,
            dst_distance,
            src_yaw: self.yaw,
            yaw_delta: 0.0,
            src_pitch: self.pitch,
            dst_pitch: self.pitch,
            src_ortho_blend: self.ortho_blend,
            dst_ortho_blend: 0.0,
            final_mode,
            final_ortho_distance: (final_mode == ViewMode::TopDownOrtho).then_some(dst_distance),
            elapsed: 0.0,
            duration: SMOOTH_VIEW_DURATION_SECS,
            easing: TransitionEasing::SmoothStep,
        });
    }

    /// Smoothly glides to frame a selection box comfortably in the viewport.
    pub fn animate_frame_box(&mut self, selection: &SelectionBox) {
        let dst_target = selection.center();
        let extent = selection.aabb_max() - selection.aabb_min();
        let radius = (extent.length() * 0.5).max(8.0);
        let dst_distance = (radius * 2.1).clamp(12.0, 1500.0);
        self.animate_focus(dst_target, dst_distance);
    }

    /// Smoothly glides to focus a player's saved position and look direction in 3D Perspective.
    pub fn animate_focus_player(&mut self, pos: [f64; 3], rotation: [f32; 2]) {
        let player_pos = Vec3::new(pos[0] as f32, pos[1] as f32 + 1.6, pos[2] as f32);
        let mc_yaw = rotation[0].to_radians();
        let look_dir = Vec3::new(-mc_yaw.sin(), 0.0, mc_yaw.cos()).normalize_or_zero();
        let dst_target = player_pos + look_dir * 8.0;
        let dst_yaw = (-look_dir.x).atan2(-look_dir.z);
        let dst_pitch = 0.55;
        let dst_distance = 42.0;

        if self.mode == ViewMode::TopDownOrtho {
            let tan_half = (self.fov_y * 0.5).tan();
            let hh = self.ortho_half_height();
            self.mode = ViewMode::Perspective3D;
            self.yaw = 0.0;
            self.pitch = TOP_DOWN_TRANSITION_PITCH;
            self.distance = (hh / tan_half).clamp(MIN_DISTANCE, MAX_DISTANCE);
            self.ortho_blend = 1.0;
        }
        self.saved_3d_yaw = dst_yaw;
        self.saved_3d_pitch = dst_pitch;

        self.transition = Some(CameraTransition {
            src_target: self.target,
            dst_target,
            src_distance: self.distance,
            dst_distance,
            src_yaw: self.yaw,
            yaw_delta: shortest_angle_delta(self.yaw, dst_yaw),
            src_pitch: self.pitch,
            dst_pitch,
            src_ortho_blend: self.ortho_blend,
            dst_ortho_blend: 0.0,
            final_mode: ViewMode::Perspective3D,
            final_ortho_distance: None,
            elapsed: 0.0,
            duration: SMOOTH_VIEW_DURATION_SECS,
            easing: TransitionEasing::SmoothStep,
        });
    }

    /// Positions the camera to look at a player's last location using their look yaw/pitch.
    pub fn focus_player(&mut self, pos: [f64; 3], rotation: [f32; 2]) {
        let player_pos = Vec3::new(pos[0] as f32, pos[1] as f32 + 1.6, pos[2] as f32);
        // Minecraft yaw: 0 = +Z, 90 = -X, 180 = -Z, -90 = +X.
        let mc_yaw = rotation[0].to_radians();
        let look_dir = Vec3::new(-mc_yaw.sin(), 0.0, mc_yaw.cos()).normalize_or_zero();
        self.target = player_pos + look_dir * 8.0;
        self.distance = 42.0;
        self.yaw = (-look_dir.x).atan2(-look_dir.z);
        self.pitch = 0.55;
        self.saved_3d_yaw = self.yaw;
        self.saved_3d_pitch = self.pitch;
        self.mode = ViewMode::Perspective3D;
    }

    /// Frames a selection box comfortably within the viewport.
    pub fn frame_box(&mut self, selection: &SelectionBox) {
        self.target = selection.center();
        let extent = selection.aabb_max() - selection.aabb_min();
        let radius = (extent.length() * 0.5).max(8.0);
        self.distance = (radius * 2.1).clamp(12.0, 1500.0);
    }

    /// Switches between 3D Perspective and Top-Down Orthographic surface views immediately.
    pub fn set_mode(&mut self, mode: ViewMode) {
        self.transition = None;
        self.ortho_blend = 0.0;
        if self.mode == mode {
            return;
        }
        match mode {
            ViewMode::TopDownOrtho => {
                self.saved_3d_yaw = self.yaw;
                self.saved_3d_pitch = self.pitch;
                self.yaw = 0.0;
                self.pitch = std::f32::consts::FRAC_PI_2 - 1e-4;
                self.mode = ViewMode::TopDownOrtho;
            }
            ViewMode::Perspective3D => {
                self.yaw = self.saved_3d_yaw;
                self.pitch = self.saved_3d_pitch.clamp(-1.45, 1.45);
                self.mode = ViewMode::Perspective3D;
            }
        }
    }

    /// Camera eye position in Minecraft world space.
    pub fn eye_position(&self) -> Vec3 {
        if self.mode == ViewMode::TopDownOrtho {
            return self.target + Vec3::new(0.0, self.distance.max(32.0) + 256.0, 0.0);
        }
        let cp = self.pitch.cos();
        let sp = self.pitch.sin();
        let cy = self.yaw.cos();
        let sy = self.yaw.sin();
        let offset = Vec3::new(sy * cp, sp, cy * cp) * self.distance;
        self.target + offset
    }

    /// Camera forward, right, and up basis vectors.
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        if self.mode == ViewMode::TopDownOrtho {
            return (-Vec3::Y, Vec3::X, -Vec3::Z);
        }
        let forward = (self.target - self.eye_position()).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        (forward, right, up)
    }

    /// Orthonormal camera-to-world orientation matrix `[right, up, back]` for 3D turntable angles.
    #[inline]
    fn orientation_mat3(&self) -> Mat3 {
        let cp = self.pitch.cos();
        let sp = self.pitch.sin();
        let cy = self.yaw.cos();
        let sy = self.yaw.sin();
        let back = Vec3::new(sy * cp, sp, cy * cp);
        let right = Vec3::new(cy, 0.0, -sy);
        let up = Vec3::new(-sy * sp, cp, -cy * sp);
        Mat3::from_cols(right, up, back)
    }

    /// Slides `target` and `distance` along the current view ray to match the depth of `pivot`
    /// without moving the camera eye or shifting any pixel on screen (Blender `Auto Depth` in
    /// `view3d_navigate.cc`).
    pub fn retarget_depth_along_view(&mut self, pivot: Vec3) {
        if self.mode != ViewMode::Perspective3D {
            return;
        }
        let eye = self.eye_position();
        let (forward, _, _) = self.basis();
        let depth_along_view = (pivot - eye).dot(forward);
        if depth_along_view > 0.5 {
            let new_dist = depth_along_view.clamp(MIN_DISTANCE, MAX_DISTANCE);
            self.distance = new_dist;
            self.target = eye + forward * new_dist;
        }
    }

    /// Begins a drift-free 3D orbit drag around `pivot` (or the existing `target` if `None`).
    pub fn begin_orbit(&mut self, pivot: Option<Vec3>) -> OrbitAnchor {
        let pivot_world = if let Some(p) = pivot {
            self.retarget_depth_along_view(p);
            p
        } else {
            self.target
        };
        OrbitAnchor {
            pivot: pivot_world,
            init_target: self.target,
            init_basis: self.orientation_mat3(),
            init_yaw: self.yaw,
            init_pitch: self.pitch,
            accum_dx: 0.0,
            accum_dy: 0.0,
        }
    }

    /// Leaves `TopDownOrtho` smoothly into `Perspective3D` (Blender `Auto Perspective`), matching
    /// visible framing and locking the orbit pivot to the picked surface point under the cursor.
    pub fn enter_perspective_orbit_from_top_down(&mut self, pivot: Option<Vec3>) -> OrbitAnchor {
        if self.mode == ViewMode::TopDownOrtho {
            let hh = self.ortho_half_height();
            let equiv_dist = (hh / (self.fov_y * 0.5).tan()).clamp(MIN_DISTANCE, MAX_DISTANCE);
            self.mode = ViewMode::Perspective3D;
            self.yaw = 0.0;
            self.pitch = 1.50;
            self.saved_3d_yaw = self.yaw;
            self.saved_3d_pitch = self.pitch;
            self.distance = equiv_dist;
            if let Some(p) = pivot {
                self.target.y = p.y;
            }
        }
        self.begin_orbit(pivot)
    }

    /// Applies an Auto-Depth orbit delta around `anchor.pivot` (`view3d_orbit_apply_dyn_ofs`).
    /// Keeps `anchor.pivot` pinned to its exact initial screen pixel with zero drift.
    pub fn orbit_with_anchor(
        &mut self,
        anchor: &mut OrbitAnchor,
        logical_dx: f32,
        logical_dy: f32,
    ) {
        anchor.accum_dx += logical_dx;
        anchor.accum_dy += logical_dy;
        self.yaw = anchor.init_yaw - anchor.accum_dx * ORBIT_SENSITIVITY_RAD_PER_PX;
        self.pitch =
            (anchor.init_pitch + anchor.accum_dy * ORBIT_SENSITIVITY_RAD_PER_PX).clamp(-1.52, 1.52);
        self.saved_3d_yaw = self.yaw;
        self.saved_3d_pitch = self.pitch;

        let delta_rot = self.orientation_mat3() * anchor.init_basis.transpose();
        self.target = anchor.pivot + delta_rot * (anchor.init_target - anchor.pivot);
    }

    /// Standard turntable orbit around `self.target` (used by RMB fly-look).
    /// Leaves TopDownOrtho smoothly from the current top-down angle without snapping.
    pub fn orbit(&mut self, logical_dx: f32, logical_dy: f32) {
        if self.mode == ViewMode::TopDownOrtho {
            let hh = self.ortho_half_height();
            self.distance = (hh / (self.fov_y * 0.5).tan()).clamp(MIN_DISTANCE, MAX_DISTANCE);
            self.mode = ViewMode::Perspective3D;
            self.yaw = 0.0;
            self.pitch = 1.50;
        }
        self.yaw -= logical_dx * ORBIT_SENSITIVITY_RAD_PER_PX;
        self.pitch = (self.pitch + logical_dy * ORBIT_SENSITIVITY_RAD_PER_PX).clamp(-1.52, 1.52);
        self.saved_3d_yaw = self.yaw;
        self.saved_3d_pitch = self.pitch;
    }

    /// Screen-plane pan (Blender Shift+MMB drag) using logical-pixel deltas & logical height.
    pub fn pan(&mut self, logical_dx: f32, logical_dy: f32, logical_viewport_height: f32) {
        let (_, right, up) = self.basis();
        let h = logical_viewport_height.max(1.0);
        let world_per_pixel = match self.mode {
            ViewMode::Perspective3D => (2.0 * self.distance * (self.fov_y * 0.5).tan()) / h,
            ViewMode::TopDownOrtho => (2.0 * self.ortho_half_height()) / h,
        };
        self.target -= right * (logical_dx * world_per_pixel);
        self.target += up * (logical_dy * world_per_pixel);
    }

    /// Zooms by multiplicative `factor` (`< 1` zooms in, `> 1` zooms out) while keeping the
    /// world point under cursor `(ndc_x, ndc_y)` pinned on screen (Blender `Zoom to Mouse Position`,
    /// `view_zoom_to_window_xy_3d`).
    pub fn zoom_at_ndc(&mut self, factor: f32, ndc_x: f32, ndc_y: f32, aspect: f32) {
        let old_dist = self.distance.max(MIN_DISTANCE);
        let new_dist = (old_dist * factor).clamp(MIN_DISTANCE, MAX_DISTANCE);
        let aspect = aspect.max(0.05);

        match self.mode {
            ViewMode::Perspective3D => {
                let actual_factor = new_dist / old_dist;
                if (actual_factor - 1.0).abs() < 1e-6 {
                    return;
                }
                let (_, right, up) = self.basis();
                let hh = old_dist * (self.fov_y * 0.5).tan();
                let hw = hh * aspect;
                let dvec = right * (ndc_x * hw) + up * (ndc_y * hh);
                self.target += dvec * (1.0 - actual_factor);
                self.distance = new_dist;
            }
            ViewMode::TopDownOrtho => {
                let old_hh = self.ortho_half_height();
                self.distance = new_dist;
                let new_hh = self.ortho_half_height();
                let actual_scale = new_hh / old_hh.max(1e-4);
                if (actual_scale - 1.0).abs() < 1e-6 {
                    return;
                }
                let (_, right, up) = self.basis();
                let hw = old_hh * aspect;
                let dvec = right * (ndc_x * hw) + up * (ndc_y * old_hh);
                self.target += dvec * (1.0 - actual_scale);
            }
        }
    }

    /// Free-fly movement (WASD + Q/E while holding RMB).
    pub fn fly_move(&mut self, forward_input: f32, right_input: f32, up_input: f32, speed: f32) {
        let (forward, right, _) = self.basis();
        let flat_forward = if self.mode == ViewMode::TopDownOrtho {
            -Vec3::Z
        } else {
            forward
        };
        self.target +=
            (flat_forward * forward_input + right * right_input + Vec3::Y * up_input) * speed;
    }

    /// Half-height of the orthographic frustum in world blocks.
    #[inline]
    pub fn ortho_half_height(&self) -> f32 {
        (self.distance * 0.65).clamp(MIN_DISTANCE, 2200.0)
    }

    /// View matrix (right-handed).
    pub fn view_matrix(&self) -> Mat4 {
        let eye = self.eye_position();
        let up = match self.mode {
            ViewMode::TopDownOrtho => -Vec3::Z,
            ViewMode::Perspective3D => Vec3::Y,
        };
        look_at_rh(eye, self.target, up)
    }

    /// Projection matrix (wgpu `[0..1]` depth range).
    /// Supports seamless homogeneous perspective <-> orthographic blending during smooth transitions.
    pub fn proj_matrix(&self, aspect: f32) -> Mat4 {
        let aspect = aspect.max(0.05);
        match self.mode {
            ViewMode::Perspective3D => {
                let p_persp = perspective_rh_zo(self.fov_y, aspect, 0.25, 8192.0);
                if self.ortho_blend <= 1e-4 {
                    return p_persp;
                }
                let hh = (self.distance * (self.fov_y * 0.5).tan()).max(MIN_DISTANCE);
                let hw = hh * aspect;
                // Scale P_ortho homogeneously by `self.distance` so points on the target plane
                // (`z_view = -distance`) keep identical clip_w & exact 1:1 screen scale for all b in [0, 1].
                let p_ortho_scaled =
                    orthographic_rh_zo(-hw, hw, -hh, hh, 0.25, 8192.0) * self.distance;
                let b = self.ortho_blend.clamp(0.0, 1.0);
                p_persp * (1.0 - b) + p_ortho_scaled * b
            }
            ViewMode::TopDownOrtho => {
                let hh = self.ortho_half_height();
                let hw = hh * aspect;
                orthographic_rh_zo(-hw, hw, -hh, hh, 0.25, 8192.0)
            }
        }
    }

    /// Computes the horizontal world-space XZ footprint `(min_x, max_x, min_z, max_z)` actually
    /// visible inside the current viewport window, clamped to `max_horizon_blocks` from the camera.
    ///
    /// This lets streaming fill the entire window viewport (no artificial small circle borders)
    /// in both Top-Down Ortho and 3D Perspective modes.
    pub fn visible_xz_footprint(
        &self,
        aspect: f32,
        max_horizon_blocks: f32,
    ) -> (f32, f32, f32, f32) {
        let aspect = aspect.max(0.05);
        let horizon = max_horizon_blocks.max(128.0);

        if self.mode == ViewMode::TopDownOrtho {
            let hh = self.ortho_half_height().min(horizon);
            let hw = (hh * aspect).min(horizon * aspect.max(1.0));
            return (
                self.target.x - hw,
                self.target.x + hw,
                self.target.z - hh,
                self.target.z + hh,
            );
        }

        let eye = self.eye_position();
        let mut min_x = self.target.x.min(eye.x);
        let mut max_x = self.target.x.max(eye.x);
        let mut min_z = self.target.z.min(eye.z);
        let mut max_z = self.target.z.max(eye.z);

        // Cast 9 viewport sample rays (4 corners, 4 edge midpoints, center) against the Minecraft
        // world Y slab (`[-64, target.y, 320]`) and horizon sphere to tightly bound visible XZ.
        let sample_ndc: [(f32, f32); 9] = [
            (-1.0, -1.0),
            (1.0, -1.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (0.0, -1.0),
            (0.0, 1.0),
            (-1.0, 0.0),
            (1.0, 0.0),
            (0.0, 0.0),
        ];
        let planes_y = [-64.0_f32, self.target.y.clamp(-64.0, 320.0), 320.0_f32];

        for (nx, ny) in sample_ndc {
            let ray = self.screen_to_ray(nx, ny, aspect);
            let mut hit_any = false;
            for &py in &planes_y {
                if ray.dir.y.abs() > 1e-4 {
                    let t = (py - ray.origin.y) / ray.dir.y;
                    if t > 0.0 {
                        let clamped_t = t.min(horizon);
                        let p = ray.origin + ray.dir * clamped_t;
                        min_x = min_x.min(p.x);
                        max_x = max_x.max(p.x);
                        min_z = min_z.min(p.z);
                        max_z = max_z.max(p.z);
                        hit_any = true;
                    }
                }
            }
            if !hit_any {
                // Ray pointing nearly horizontally / skyward: extend to horizon along XZ.
                let p = ray.origin + ray.dir * horizon;
                min_x = min_x.min(p.x);
                max_x = max_x.max(p.x);
                min_z = min_z.min(p.z);
                max_z = max_z.max(p.z);
            }
        }

        // Clamp final XZ box so extreme grazing horizon angles stay bounded around the camera/target.
        let cx = eye.x.clamp(min_x, max_x);
        let cz = eye.z.clamp(min_z, max_z);
        (
            min_x.max(cx - horizon),
            max_x.min(cx + horizon),
            min_z.max(cz - horizon),
            max_z.min(cz + horizon),
        )
    }

    /// Combined `proj * view` matrix.
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.proj_matrix(aspect) * self.view_matrix()
    }

    /// Current camera frustum for visibility-driven chunk streaming & culling.
    pub fn frustum(&self, aspect: f32) -> Frustum {
        Frustum::from_view_proj(self.view_proj(aspect))
    }

    /// Projects a world-space point into viewport pixel coordinates (`[0..width, 0..height]`).
    /// Returns `None` if behind the camera.
    pub fn project_to_screen(
        &self,
        world_pos: Vec3,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Option<Vec2> {
        let aspect = viewport_w / viewport_h.max(1.0);
        let clip = self.view_proj(aspect) * world_pos.extend(1.0);
        if clip.w <= 1e-4 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        if ndc.z < -0.1 || ndc.z > 1.1 {
            return None;
        }
        let sx = (ndc.x + 1.0) * 0.5 * viewport_w;
        let sy = (1.0 - ndc.y) * 0.5 * viewport_h;
        Some(Vec2::new(sx, sy))
    }

    /// Unprojects normalized screen coordinates (`ndc_x`, `ndc_y` in `-1..=1`) into a world ray.
    pub fn screen_to_ray(&self, ndc_x: f32, ndc_y: f32, aspect: f32) -> Ray {
        let inv_vp = self.view_proj(aspect).inverse();
        let near_h = inv_vp * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
        let far_h = inv_vp * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        let near = near_h.truncate() / near_h.w.max(1e-6);
        let far = far_h.truncate() / far_h.w.max(1e-6);
        Ray {
            origin: near,
            dir: (far - near).normalize_or_zero(),
        }
    }
}

#[inline]
fn shortest_angle_delta(from: f32, to: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let mut diff = (to - from).rem_euclid(tau);
    if diff > std::f32::consts::PI {
        diff -= tau;
    }
    diff
}

fn look_at_rh(eye: Vec3, center: Vec3, up: Vec3) -> Mat4 {
    let f = (center - eye).normalize_or_zero();
    let s = f.cross(up).normalize_or_zero();
    let u = s.cross(f);
    Mat4::from_cols(
        Vec4::new(s.x, u.x, -f.x, 0.0),
        Vec4::new(s.y, u.y, -f.y, 0.0),
        Vec4::new(s.z, u.z, -f.z, 0.0),
        Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

fn perspective_rh_zo(fov_y_radians: f32, aspect: f32, z_near: f32, z_far: f32) -> Mat4 {
    let f = 1.0 / (fov_y_radians * 0.5).tan();
    let r = z_far / (z_near - z_far);
    Mat4::from_cols(
        Vec4::new(f / aspect, 0.0, 0.0, 0.0),
        Vec4::new(0.0, f, 0.0, 0.0),
        Vec4::new(0.0, 0.0, r, -1.0),
        Vec4::new(0.0, 0.0, r * z_near, 0.0),
    )
}

fn orthographic_rh_zo(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let rml = right - left;
    let tmb = top - bottom;
    let fmn = far - near;
    Mat4::from_cols(
        Vec4::new(2.0 / rml, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / tmb, 0.0, 0.0),
        Vec4::new(0.0, 0.0, -1.0 / fmn, 0.0),
        Vec4::new(
            -(right + left) / rml,
            -(top + bottom) / tmb,
            -near / fmn,
            1.0,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_center_ray_hits_camera_target() {
        let cam = SelectorCamera::new(Vec3::new(100.0, 64.0, -50.0), 40.0);
        let ray = cam.screen_to_ray(0.0, 0.0, 16.0 / 9.0);
        let to_target = (cam.target - ray.origin).normalize();
        assert!(ray.dir.dot(to_target) > 0.9999);
    }

    #[test]
    fn top_down_ortho_ray_points_straight_down() {
        let mut cam = SelectorCamera::new(Vec3::new(16.0, 70.0, 32.0), 60.0);
        cam.set_mode(ViewMode::TopDownOrtho);
        let ray = cam.screen_to_ray(0.0, 0.0, 1.5);
        assert!(ray.dir.dot(-Vec3::Y) > 0.9999);
        assert!((ray.origin.x - 16.0).abs() < 1e-2);

        cam.set_mode(ViewMode::Perspective3D);
        assert_eq!(cam.mode, ViewMode::Perspective3D);
        assert!(cam.pitch < 1.0);
    }

    #[test]
    fn frustum_accepts_target_and_rejects_behind_camera() {
        let cam = SelectorCamera::new(Vec3::new(0.0, 64.0, 0.0), 50.0);
        let frustum = cam.frustum(16.0 / 9.0);
        assert!(frustum.intersects_aabb(Vec3::new(-8.0, 56.0, -8.0), Vec3::new(8.0, 72.0, 8.0)));

        let eye = cam.eye_position();
        let (fwd, _, _) = cam.basis();
        let behind = eye - fwd * 80.0;
        assert!(!frustum.intersects_aabb(behind - Vec3::splat(4.0), behind + Vec3::splat(4.0)));
    }

    #[test]
    fn frustum_handles_zoomed_out_negative_coords_and_top_down_ortho() {
        let mut cam = SelectorCamera::new(Vec3::new(300.0, 70.0, -700.0), 480.0);
        cam.yaw = 0.8;
        cam.pitch = 0.45;
        let frustum = cam.frustum(16.0 / 9.0);
        // Tile right at target (480 blocks from eye) MUST be inside frustum.
        assert!(frustum.intersects_aabb(
            Vec3::new(288.0, -64.0, -704.0),
            Vec3::new(320.0, 320.0, -672.0)
        ));
        // Tile behind eye MUST be rejected.
        let eye = cam.eye_position();
        let (fwd, _, _) = cam.basis();
        let behind = eye - fwd * 120.0;
        assert!(!frustum.intersects_aabb(
            Vec3::new(behind.x - 16.0, -64.0, behind.z - 16.0),
            Vec3::new(behind.x + 16.0, 320.0, behind.z + 16.0)
        ));

        // Top-Down Ortho frustum accepts target tile and rejects distant off-screen tile.
        cam.set_mode(ViewMode::TopDownOrtho);
        let ortho_f = cam.frustum(16.0 / 9.0);
        assert!(ortho_f.intersects_aabb(
            Vec3::new(288.0, -64.0, -704.0),
            Vec3::new(320.0, 320.0, -672.0)
        ));
        assert!(!ortho_f.intersects_aabb(
            Vec3::new(2000.0, -64.0, 2000.0),
            Vec3::new(2032.0, 320.0, 2032.0)
        ));
    }

    #[test]
    fn project_to_screen_maps_target_to_viewport_center() {
        let cam = SelectorCamera::new(Vec3::new(10.0, 70.0, -20.0), 40.0);
        let screen = cam
            .project_to_screen(cam.target, 1280.0, 720.0)
            .expect("target in front");
        assert!((screen.x - 640.0).abs() < 1.0);
        assert!((screen.y - 360.0).abs() < 1.0);
    }

    #[test]
    fn auto_depth_orbit_keeps_offcenter_pivot_pinned_on_screen() {
        let mut cam = SelectorCamera::new(Vec3::new(0.0, 64.0, 0.0), 200.0);
        let w = 1280.0;
        let h = 720.0;
        // Pick an off-center surface point far from the screen center and at a different depth.
        let ray = cam.screen_to_ray(0.45, -0.30, w / h);
        let pivot = ray.origin + ray.dir * 135.0;

        let eye_before = cam.eye_position();
        let screen_before = cam
            .project_to_screen(pivot, w, h)
            .expect("pivot visible before orbit");

        let mut anchor = cam.begin_orbit(Some(pivot));

        // 1. Retargeting depth along the view ray must NOT move the eye or jump any screen pixel.
        assert!((cam.eye_position() - eye_before).length() < 1e-3);
        let screen_after_init = cam
            .project_to_screen(pivot, w, h)
            .expect("pivot visible right after begin_orbit");
        assert!((screen_after_init - screen_before).length() < 1e-2);

        // 2. Orbiting arbitrarily (including multiple steps) keeps pivot pinned to the exact screen pixel
        //    and preserves constant Euclidean distance from eye to pivot.
        let radius_init = (cam.eye_position() - pivot).length();
        for (dx, dy) in [(45.0, 20.0), (120.0, -35.0), (-200.0, 60.0), (310.0, -15.0)] {
            cam.orbit_with_anchor(&mut anchor, dx, dy);
            let screen_now = cam
                .project_to_screen(pivot, w, h)
                .expect("pivot stays visible during orbit");
            assert!(
                (screen_now - screen_before).length() < 0.25,
                "pivot drifted on screen: before={screen_before:?}, now={screen_now:?}"
            );
            let radius_now = (cam.eye_position() - pivot).length();
            assert!(
                (radius_now - radius_init).abs() < 1e-2,
                "orbit radius drifted: init={radius_init}, now={radius_now}"
            );
        }
    }

    #[test]
    fn zoom_at_ndc_keeps_cursor_point_pinned_in_persp_and_ortho() {
        let w = 1280.0;
        let h = 720.0;
        let aspect = w / h;
        let ndc_x = -0.35;
        let ndc_y = 0.25;

        // Perspective3D
        let mut cam = SelectorCamera::new(Vec3::new(100.0, 70.0, -50.0), 180.0);
        let ray = cam.screen_to_ray(ndc_x, ndc_y, aspect);
        let pivot = ray.origin + ray.dir * 260.0;
        cam.retarget_depth_along_view(pivot);
        let screen_before = cam
            .project_to_screen(pivot, w, h)
            .expect("pivot visible before zoom");

        for _ in 0..5 {
            cam.zoom_at_ndc(1.0 / WHEEL_ZOOM_FACTOR, ndc_x, ndc_y, aspect);
        }
        let screen_after = cam
            .project_to_screen(pivot, w, h)
            .expect("pivot visible after zoom");
        assert!(
            (screen_after - screen_before).length() < 0.5,
            "persp zoom-to-mouse drifted: before={screen_before:?}, after={screen_after:?}"
        );

        // TopDownOrtho
        cam.set_mode(ViewMode::TopDownOrtho);
        let ortho_ray = cam.screen_to_ray(ndc_x, ndc_y, aspect);
        let ortho_pivot = Vec3::new(ortho_ray.origin.x, 70.0, ortho_ray.origin.z);
        let ortho_before = cam
            .project_to_screen(ortho_pivot, w, h)
            .expect("ortho pivot visible");
        cam.zoom_at_ndc(WHEEL_ZOOM_FACTOR, ndc_x, ndc_y, aspect);
        let ortho_after = cam
            .project_to_screen(ortho_pivot, w, h)
            .expect("ortho pivot visible after zoom");
        assert!(
            (ortho_after - ortho_before).length() < 0.5,
            "ortho zoom-to-mouse drifted: before={ortho_before:?}, after={ortho_after:?}"
        );
    }

    #[test]
    fn intro_settle_eases_into_exact_landing_pose() {
        let mut cam = SelectorCamera::new(Vec3::new(10.0, 64.0, -20.0), 50.0);
        let landing_yaw = cam.yaw;
        let landing_pitch = cam.pitch;
        let landing_dist = cam.distance;

        cam.start_intro_settle();
        assert!((cam.yaw - landing_yaw).abs() > 0.1);
        assert!(cam.distance > landing_dist);

        // Mid-way through intro: still animating and strictly between start and end.
        assert!(cam.update_transition(INTRO_SETTLE_DURATION_SECS * 0.5));
        assert!((cam.yaw - landing_yaw).abs() < 0.1);

        // Completion lands exactly on the initial target pose.
        assert!(!cam.update_transition(INTRO_SETTLE_DURATION_SECS));
        assert!((cam.yaw - landing_yaw).abs() < 1e-4);
        assert!((cam.pitch - landing_pitch).abs() < 1e-4);
        assert!((cam.distance - landing_dist).abs() < 1e-3);
    }

    #[test]
    fn smooth_persp_to_top_down_ortho_preserves_framing_and_shortest_arc() {
        let mut cam = SelectorCamera::new(Vec3::new(32.0, 70.0, -48.0), 80.0);
        // Set yaw near 2π - 0.2 so shortest arc to 0.0 is +0.2 rad (not -6.08 rad).
        cam.yaw = std::f32::consts::TAU - 0.2;
        cam.pitch = 0.6;
        let expected_hh = cam.distance * (cam.fov_y * 0.5).tan();

        cam.animate_to_mode(ViewMode::TopDownOrtho);
        assert_eq!(cam.intended_mode(), ViewMode::TopDownOrtho);
        assert_eq!(cam.mode, ViewMode::Perspective3D);

        // Mid-transition: yaw moves forward across 2π (shortest arc), ortho_blend is ~0.5,
        // and projection matrix remains invertible & finite.
        assert!(cam.update_transition(SMOOTH_VIEW_DURATION_SECS * 0.5));
        assert!(cam.ortho_blend > 0.4 && cam.ortho_blend < 0.6);
        let mid_vp = cam.view_proj(16.0 / 9.0);
        assert!(mid_vp.determinant().abs() > 1e-6);

        // Finish transition into TopDownOrtho with matching visible half-height.
        assert!(!cam.update_transition(SMOOTH_VIEW_DURATION_SECS));
        assert_eq!(cam.mode, ViewMode::TopDownOrtho);
        assert!((cam.ortho_half_height() - expected_hh).abs() < 0.1);

        // Toggle back to Perspective3D: restores saved 3D pitch & yaw smoothly.
        cam.toggle_top_down_smooth();
        assert_eq!(cam.intended_mode(), ViewMode::Perspective3D);
        assert_eq!(cam.mode, ViewMode::Perspective3D);
        assert!(!cam.update_transition(SMOOTH_VIEW_DURATION_SECS * 1.1));
        assert!((cam.pitch - 0.6).abs() < 1e-3);
        assert!(shortest_angle_delta(cam.yaw, std::f32::consts::TAU - 0.2).abs() < 1e-3);
        assert_eq!(cam.ortho_blend, 0.0);
    }
}
