//! Yefira-aligned 3D selection box gizmo (`Pos1`, `Pos2`, `Center` x `X/Y/Z/Center` handles),
//! screen-space 2D segment picking, and 1-block integer-snapped dragging math.

use glam::{Vec2, Vec3};

use crate::camera::SelectorCamera;
use crate::protocol::SelectionBox;

/// Screen-proportional axis length ratio (sleek non-overlapping proportions at both close & overview zoom).
pub const HANDLE_AXIS_RATIO: f32 = 0.105;
/// Screen-proportional corner hub half-extent ratio.
pub const HANDLE_CENTER_RATIO: f32 = 0.011;

/// World-space ray in Minecraft coordinates (`+X` East, `+Y` Up, `+Z` South).
#[derive(Debug, Clone, Copy)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

/// Which anchor on the selection box the gizmo belongs to (matches Yefira `CORNER_POS1/POS2/CENTER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GizmoAnchor {
    Pos1,
    Pos2,
    Center,
}

impl GizmoAnchor {
    pub const ALL: [GizmoAnchor; 3] = [GizmoAnchor::Pos1, GizmoAnchor::Pos2, GizmoAnchor::Center];

    /// World-space origin of this anchor on `selection`.
    pub fn world_origin(self, selection: &SelectionBox) -> Vec3 {
        match self {
            Self::Pos1 => Vec3::new(
                selection.min[0] as f32 + 0.5,
                selection.min[1] as f32 + 0.5,
                selection.min[2] as f32 + 0.5,
            ),
            Self::Pos2 => Vec3::new(
                selection.max[0] as f32 + 0.5,
                selection.max[1] as f32 + 0.5,
                selection.max[2] as f32 + 0.5,
            ),
            Self::Center => selection.center(),
        }
    }
}

/// Which axis or center cube of a gizmo anchor is targeted (matches Yefira `AXIS_X/Y/Z/CENTER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GizmoAxis {
    X,
    Y,
    Z,
    Center,
}

impl GizmoAxis {
    pub const AXES: [GizmoAxis; 3] = [GizmoAxis::X, GizmoAxis::Y, GizmoAxis::Z];

    #[inline]
    pub fn unit_dir(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
            Self::Center => Vec3::ZERO,
        }
    }
}

/// Combined interactive handle (anchor + axis/center).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GizmoHandle {
    pub anchor: GizmoAnchor,
    pub axis: GizmoAxis,
}

/// Interactive handle on the 3D World Anchor Move Gizmo (`X`/`Y`/`Z`/`Center` XZ-plane).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnchorHandle {
    pub axis: GizmoAxis,
}

/// Active world-anchor drag state.
#[derive(Debug, Clone)]
pub struct AnchorDrag {
    pub handle: AnchorHandle,
    pub initial_anchor: [f32; 3],
    pub was_editing: bool,
    pub axis_origin: Vec3,
    pub start_param: f32,
    pub plane_origin: Vec3,
    pub plane_normal: Vec3,
    pub start_hit: Vec3,
    pub snap_step: f32,
}

/// Active gizmo drag operation state.
#[derive(Debug, Clone)]
pub struct ActiveDrag {
    pub handle: GizmoHandle,
    pub initial_box: SelectionBox,
    pub axis_origin: Vec3,
    pub start_param: f32,
    pub plane_origin: Vec3,
    pub plane_normal: Vec3,
    pub start_hit: Vec3,
}

/// Intersects a ray with an infinite plane defined by `(point, normal)`.
pub fn ray_intersect_plane(ray: Ray, plane_point: Vec3, plane_normal: Vec3) -> Option<Vec3> {
    let denom = ray.dir.dot(plane_normal);
    if denom.abs() < 1e-6 {
        return None;
    }
    let t = (plane_point - ray.origin).dot(plane_normal) / denom;
    if t < 0.0 {
        return None;
    }
    Some(ray.origin + ray.dir * t)
}

/// Projects a ray onto a line `(line_origin, line_dir)` via closest-point parameter `s`.
pub fn closest_param_on_axis(ray: Ray, line_origin: Vec3, line_dir: Vec3) -> Option<f32> {
    let w0 = ray.origin - line_origin;
    let a = ray.dir.dot(ray.dir);
    let b = ray.dir.dot(line_dir);
    let c = line_dir.dot(line_dir);
    let d = ray.dir.dot(w0);
    let e = line_dir.dot(w0);
    let denom = a * c - b * b;
    if denom.abs() < 1e-6 {
        return None;
    }
    Some((a * e - b * d) / denom)
}

/// 2D Euclidean distance from point `p` to line segment `(a, b)`.
pub fn distance_point_to_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Yefira-style screen-space 2D segment picking across `Pos1`, `Pos2`, and `Center` arrow gizmos,
/// returning both the matched handle and its screen pixel distance.
#[allow(clippy::too_many_arguments)]
pub fn pick_gizmo_handle_with_dist(
    mouse_px: Vec2,
    viewport_w: f32,
    viewport_h: f32,
    scale_factor: f32,
    camera: &SelectorCamera,
    selection: &SelectionBox,
    top_down_ortho: bool,
) -> Option<(GizmoHandle, f32)> {
    let eye = camera.eye_position();
    let max_hit_px = 20.0 * scale_factor.max(1.0);
    let center_hit_px = 18.0 * scale_factor.max(1.0);
    let mut best_dist = max_hit_px;
    let mut best: Option<GizmoHandle> = None;

    for anchor in GizmoAnchor::ALL {
        let origin = anchor.world_origin(selection);
        let Some(screen_origin) = camera.project_to_screen(origin, viewport_w, viewport_h) else {
            continue;
        };
        let dist_to_eye = (origin - eye).length().max(0.5);
        let axis_len = if top_down_ortho {
            (camera.ortho_half_height() * 0.15).max(2.0)
        } else {
            dist_to_eye * HANDLE_AXIS_RATIO
        };

        // Check center cube first (slight priority when cursor is right on the anchor hub).
        let center_d = mouse_px.distance(screen_origin);
        if center_d < center_hit_px && center_d < best_dist {
            best_dist = center_d;
            best = Some(GizmoHandle {
                anchor,
                axis: GizmoAxis::Center,
            });
        }

        // Check X / Y / Z arrow shafts in screen space.
        for axis in GizmoAxis::AXES {
            if top_down_ortho && axis == GizmoAxis::Y {
                continue;
            }
            let tip = origin + axis.unit_dir() * axis_len;
            let Some(screen_tip) = camera.project_to_screen(tip, viewport_w, viewport_h) else {
                continue;
            };
            let d = distance_point_to_segment_2d(mouse_px, screen_origin, screen_tip);
            if d < best_dist {
                best_dist = d;
                best = Some(GizmoHandle { anchor, axis });
            }
        }
    }

    best.map(|h| (h, best_dist))
}

/// Screen-space 2D picking for the 3D World Anchor Move Gizmo (`X`/`Y`/`Z` arrows + `Center` hub).
#[allow(clippy::too_many_arguments)]
pub fn pick_anchor_handle_with_dist(
    mouse_px: Vec2,
    viewport_w: f32,
    viewport_h: f32,
    scale_factor: f32,
    camera: &SelectorCamera,
    anchor_pos: Vec3,
    top_down_ortho: bool,
) -> Option<(AnchorHandle, f32)> {
    let screen_origin = camera.project_to_screen(anchor_pos, viewport_w, viewport_h)?;
    let eye = camera.eye_position();
    let dist_to_eye = (anchor_pos - eye).length().max(0.5);
    let axis_len = if top_down_ortho {
        (camera.ortho_half_height() * 0.14).max(2.0)
    } else {
        dist_to_eye * HANDLE_AXIS_RATIO * 0.92
    };

    let max_hit_px = 20.0 * scale_factor.max(1.0);
    let center_hit_px = 20.0 * scale_factor.max(1.0);
    let mut best_dist = max_hit_px;
    let mut best: Option<AnchorHandle> = None;

    let center_d = mouse_px.distance(screen_origin);
    if center_d < center_hit_px && center_d < best_dist {
        best_dist = center_d;
        best = Some(AnchorHandle {
            axis: GizmoAxis::Center,
        });
    }

    for axis in GizmoAxis::AXES {
        if top_down_ortho && axis == GizmoAxis::Y {
            continue;
        }
        let tip = anchor_pos + axis.unit_dir() * axis_len;
        let Some(screen_tip) = camera.project_to_screen(tip, viewport_w, viewport_h) else {
            continue;
        };
        let d = distance_point_to_segment_2d(mouse_px, screen_origin, screen_tip);
        if d < best_dist {
            best_dist = d;
            best = Some(AnchorHandle { axis });
        }
    }

    best.map(|h| (h, best_dist))
}

#[inline]
pub fn snap_anchor_value(val: f32, snap_step: f32) -> f32 {
    if snap_step.is_finite() && snap_step > 0.0 {
        (val / snap_step).round() * snap_step
    } else {
        val
    }
}

/// Begins a 3D World Anchor drag for `handle`.
pub fn begin_anchor_drag(
    handle: AnchorHandle,
    ray: Ray,
    initial_anchor: [f32; 3],
    was_editing: bool,
    snap_step: f32,
) -> Option<AnchorDrag> {
    let origin = Vec3::from_array(initial_anchor);
    if handle.axis == GizmoAxis::Center {
        let plane_normal = Vec3::Y;
        let hit = ray_intersect_plane(ray, origin, plane_normal)?;
        return Some(AnchorDrag {
            handle,
            initial_anchor,
            was_editing,
            axis_origin: origin,
            start_param: 0.0,
            plane_origin: origin,
            plane_normal,
            start_hit: hit,
            snap_step,
        });
    }

    let axis = handle.axis.unit_dir();
    let start_param = closest_param_on_axis(ray, origin, axis)?;
    Some(AnchorDrag {
        handle,
        initial_anchor,
        was_editing,
        axis_origin: origin,
        start_param,
        plane_origin: origin,
        plane_normal: Vec3::Y,
        start_hit: origin,
        snap_step,
    })
}

/// Computes the updated (snapped) Minecraft world coordinate `[X, Y, Z]` during a 3D Anchor drag.
pub fn update_anchor_drag(drag: &AnchorDrag, ray: Ray) -> Option<[f32; 3]> {
    let mut next = drag.initial_anchor;
    if drag.handle.axis == GizmoAxis::Center {
        let hit = ray_intersect_plane(ray, drag.plane_origin, drag.plane_normal)?;
        let delta = hit - drag.start_hit;
        next[0] = snap_anchor_value(drag.initial_anchor[0] + delta.x, drag.snap_step)
            .clamp(-30_000_000.0, 30_000_000.0);
        next[2] = snap_anchor_value(drag.initial_anchor[2] + delta.z, drag.snap_step)
            .clamp(-30_000_000.0, 30_000_000.0);
        return Some(next);
    }

    let axis = drag.handle.axis.unit_dir();
    let param = closest_param_on_axis(ray, drag.axis_origin, axis)?;
    let delta = param - drag.start_param;
    match drag.handle.axis {
        GizmoAxis::X => {
            next[0] = snap_anchor_value(drag.initial_anchor[0] + delta, drag.snap_step)
                .clamp(-30_000_000.0, 30_000_000.0);
        }
        GizmoAxis::Y => {
            next[1] = snap_anchor_value(drag.initial_anchor[1] + delta, drag.snap_step)
                .clamp(-4096.0, 4096.0);
        }
        GizmoAxis::Z => {
            next[2] = snap_anchor_value(drag.initial_anchor[2] + delta, drag.snap_step)
                .clamp(-30_000_000.0, 30_000_000.0);
        }
        GizmoAxis::Center => {}
    }
    Some(next)
}

/// Begins a gizmo drag for `handle`.
pub fn begin_drag(handle: GizmoHandle, ray: Ray, selection: &SelectionBox) -> Option<ActiveDrag> {
    let origin = handle.anchor.world_origin(selection);
    if handle.axis == GizmoAxis::Center {
        let plane_normal = Vec3::Y;
        let hit = ray_intersect_plane(ray, origin, plane_normal)?;
        return Some(ActiveDrag {
            handle,
            initial_box: selection.clone(),
            axis_origin: origin,
            start_param: 0.0,
            plane_origin: origin,
            plane_normal,
            start_hit: hit,
        });
    }

    let axis = handle.axis.unit_dir();
    let start_param = closest_param_on_axis(ray, origin, axis)?;
    Some(ActiveDrag {
        handle,
        initial_box: selection.clone(),
        axis_origin: origin,
        start_param,
        plane_origin: origin,
        plane_normal: Vec3::Y,
        start_hit: origin,
    })
}

/// Computes an updated integer-snapped selection box for an active Yefira-style gizmo drag.
pub fn update_drag(drag: &ActiveDrag, ray: Ray) -> Option<SelectionBox> {
    let init = &drag.initial_box;

    if drag.handle.axis == GizmoAxis::Center {
        let hit = ray_intersect_plane(ray, drag.plane_origin, drag.plane_normal)?;
        let delta = hit - drag.start_hit;
        let dx = delta.x.round() as i32;
        let dz = delta.z.round() as i32;
        return Some(match drag.handle.anchor {
            GizmoAnchor::Center => SelectionBox {
                dimension: init.dimension.clone(),
                min: [
                    init.min[0].saturating_add(dx),
                    init.min[1],
                    init.min[2].saturating_add(dz),
                ],
                max: [
                    init.max[0].saturating_add(dx),
                    init.max[1],
                    init.max[2].saturating_add(dz),
                ],
            },
            GizmoAnchor::Pos1 => SelectionBox::from_corners(
                init.dimension.clone(),
                [
                    init.min[0].saturating_add(dx),
                    init.min[1],
                    init.min[2].saturating_add(dz),
                ],
                init.max,
            ),
            GizmoAnchor::Pos2 => SelectionBox::from_corners(
                init.dimension.clone(),
                init.min,
                [
                    init.max[0].saturating_add(dx),
                    init.max[1],
                    init.max[2].saturating_add(dz),
                ],
            ),
        });
    }

    let axis = drag.handle.axis.unit_dir();
    let param = closest_param_on_axis(ray, drag.axis_origin, axis)?;
    let delta_blocks = (param - drag.start_param).round() as i32;
    let axis_idx = match drag.handle.axis {
        GizmoAxis::X => 0,
        GizmoAxis::Y => 1,
        GizmoAxis::Z => 2,
        GizmoAxis::Center => return Some(init.clone()),
    };

    let clamp_coord = |idx: usize, val: i32| -> i32 {
        if idx == 1 {
            val.clamp(-64, 320)
        } else {
            val
        }
    };

    match drag.handle.anchor {
        GizmoAnchor::Center => {
            let mut next_min = init.min;
            let mut next_max = init.max;
            if axis_idx == 1 {
                let d = delta_blocks.clamp(-64 - init.min[1], 320 - init.max[1]);
                next_min[1] = init.min[1].saturating_add(d);
                next_max[1] = init.max[1].saturating_add(d);
            } else {
                next_min[axis_idx] = init.min[axis_idx].saturating_add(delta_blocks);
                next_max[axis_idx] = init.max[axis_idx].saturating_add(delta_blocks);
            }
            Some(SelectionBox {
                dimension: init.dimension.clone(),
                min: next_min,
                max: next_max,
            })
        }
        GizmoAnchor::Pos1 => {
            let mut p1 = init.min;
            p1[axis_idx] = clamp_coord(axis_idx, init.min[axis_idx].saturating_add(delta_blocks));
            Some(SelectionBox::from_corners(
                init.dimension.clone(),
                p1,
                init.max,
            ))
        }
        GizmoAnchor::Pos2 => {
            let mut p2 = init.max;
            p2[axis_idx] = clamp_coord(axis_idx, init.max[axis_idx].saturating_add(delta_blocks));
            Some(SelectionBox::from_corners(
                init.dimension.clone(),
                init.min,
                p2,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_space_picking_hits_pos2_x_arrow_and_snaps_blocks() {
        let sel = SelectionBox::from_corners("overworld", [0, 60, 0], [10, 70, 10]);
        let mut cam = SelectorCamera::new(sel.center(), 40.0);
        cam.yaw = 0.0;
        cam.pitch = 0.35;

        let origin = GizmoAnchor::Pos2.world_origin(&sel);
        let dist = (origin - cam.eye_position()).length();
        let mid_x = origin + Vec3::X * (dist * HANDLE_AXIS_RATIO * 0.6);
        let screen_pt = cam
            .project_to_screen(mid_x, 1280.0, 720.0)
            .expect("projected");

        let picked = pick_gizmo_handle_with_dist(screen_pt, 1280.0, 720.0, 1.0, &cam, &sel, false)
            .map(|(h, _)| h);
        assert_eq!(
            picked,
            Some(GizmoHandle {
                anchor: GizmoAnchor::Pos2,
                axis: GizmoAxis::X
            })
        );

        let ray_start = Ray {
            origin: origin + Vec3::new(0.0, 0.0, 20.0),
            dir: -Vec3::Z,
        };
        let drag = begin_drag(picked.unwrap(), ray_start, &sel).expect("begin");
        let ray_moved = Ray {
            origin: origin + Vec3::new(6.4, 0.0, 20.0),
            dir: -Vec3::Z,
        };
        let updated = update_drag(&drag, ray_moved).expect("update");
        assert_eq!(updated.max[0], 16);
        assert_eq!(updated.min[0], 0);
    }

    #[test]
    fn center_y_arrow_translates_whole_box_vertically() {
        let sel = SelectionBox::from_corners("overworld", [0, 60, 0], [10, 70, 10]);
        let center = GizmoAnchor::Center.world_origin(&sel);
        let handle = GizmoHandle {
            anchor: GizmoAnchor::Center,
            axis: GizmoAxis::Y,
        };
        let ray_start = Ray {
            origin: center + Vec3::new(0.0, 0.0, 30.0),
            dir: -Vec3::Z,
        };
        let drag = begin_drag(handle, ray_start, &sel).expect("begin");
        let ray_up = Ray {
            origin: center + Vec3::new(0.0, 12.2, 30.0),
            dir: -Vec3::Z,
        };
        let moved = update_drag(&drag, ray_up).expect("move");
        assert_eq!(moved.min, [0, 72, 0]);
        assert_eq!(moved.max, [10, 82, 10]);
        assert_eq!(moved.size(), sel.size());
    }

    #[test]
    fn anchor_gizmo_pick_and_snap_drag_works_for_axis_and_xz_plane() {
        let anchor = [10.0_f32, 64.0, 20.0];
        let mut cam = SelectorCamera::new(Vec3::from_array(anchor), 32.0);
        cam.yaw = 0.0;
        cam.pitch = 0.4;

        let origin = Vec3::from_array(anchor);
        let screen_center = cam
            .project_to_screen(origin, 1280.0, 720.0)
            .expect("projected center");
        let (picked_c, _) =
            pick_anchor_handle_with_dist(screen_center, 1280.0, 720.0, 1.0, &cam, origin, false)
                .expect("pick anchor center");
        assert_eq!(picked_c.axis, GizmoAxis::Center);

        // Axis Y drag with 0.5m snap
        let handle_y = AnchorHandle { axis: GizmoAxis::Y };
        let ray_start = Ray {
            origin: origin + Vec3::new(0.0, 0.0, 25.0),
            dir: -Vec3::Z,
        };
        let drag_y = begin_anchor_drag(handle_y, ray_start, anchor, false, 0.5).expect("begin y");
        let ray_up = Ray {
            origin: origin + Vec3::new(0.0, 2.38, 25.0),
            dir: -Vec3::Z,
        };
        let next_y = update_anchor_drag(&drag_y, ray_up).expect("update y");
        assert_eq!(next_y, [10.0, 66.5, 20.0]);

        // Free float (snap_step = 0.0)
        let drag_free =
            begin_anchor_drag(handle_y, ray_start, anchor, false, 0.0).expect("begin free");
        let next_free = update_anchor_drag(&drag_free, ray_up).expect("update free");
        assert!((next_free[1] - 66.38).abs() < 1e-4);
    }
}
