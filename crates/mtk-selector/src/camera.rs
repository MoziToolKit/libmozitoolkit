//! Blender-style 3D orbit/pan/zoom/fly camera with Perspective <-> Top-Down Ortho switching,
//! frustum extraction for visibility-driven chunk streaming, and screen projection for Gizmo picking.

use glam::{Mat4, Vec2, Vec3, Vec4};

use crate::protocol::SelectionBox;
use crate::state::gizmo::Ray;
use crate::state::ViewMode;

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
}

impl SelectorCamera {
    pub fn new(target: Vec3, distance: f32) -> Self {
        Self {
            target,
            distance: distance.clamp(4.0, 2048.0),
            yaw: 0.65,
            pitch: 0.62,
            fov_y: 50.0_f32.to_radians(),
            saved_3d_yaw: 0.65,
            saved_3d_pitch: 0.62,
            mode: ViewMode::Perspective3D,
        }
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

    /// Switches between 3D Perspective and Top-Down Orthographic surface views.
    pub fn set_mode(&mut self, mode: ViewMode) {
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

    /// Toggles between 3D Perspective and Top-Down Orthographic views.
    pub fn toggle_top_down(&mut self) -> ViewMode {
        let next = match self.mode {
            ViewMode::Perspective3D => ViewMode::TopDownOrtho,
            ViewMode::TopDownOrtho => ViewMode::Perspective3D,
        };
        self.set_mode(next);
        next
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

    /// Orbit rotation (Blender MMB drag) using logical-pixel deltas.
    /// Leaves TopDownOrtho smoothly from the current top-down angle without snapping.
    pub fn orbit(&mut self, logical_dx: f32, logical_dy: f32) {
        if self.mode == ViewMode::TopDownOrtho {
            self.mode = ViewMode::Perspective3D;
            self.yaw = 0.0;
            self.pitch = 1.42;
        }
        let sensitivity = 0.006;
        self.yaw -= logical_dx * sensitivity;
        self.pitch = (self.pitch + logical_dy * sensitivity).clamp(-1.52, 1.52);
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

    /// Smooth multiplicative scroll zoom.
    pub fn zoom(&mut self, scroll_delta: f32) {
        let factor = (-scroll_delta * 0.12).exp();
        self.distance = (self.distance * factor).clamp(4.0, 3600.0);
    }

    /// Blender Ctrl+MMB vertical drag zoom using logical-pixel delta.
    pub fn zoom_drag(&mut self, logical_dy: f32) {
        let factor = (logical_dy * 0.008).exp();
        self.distance = (self.distance * factor).clamp(4.0, 3600.0);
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
        (self.distance * 0.65).clamp(4.0, 2200.0)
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
    pub fn proj_matrix(&self, aspect: f32) -> Mat4 {
        let aspect = aspect.max(0.05);
        match self.mode {
            ViewMode::Perspective3D => perspective_rh_zo(self.fov_y, aspect, 0.25, 8192.0),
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
}
