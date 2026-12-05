//! High-performance UV geometric algorithms: Shoelace area calculation,
//! bounds, collapse detection, and scaling.

use alloc::vec::Vec;
use glam::Vec2;

use crate::geometry::Aabb2d;

/// Calculate 2D signed area of a polygon loop in UV space ([f32; 2]) using the Shoelace formula.
#[inline]
pub(crate) fn calculate_uv_area_2d(uvs: &[[f32; 2]]) -> f32 {
    let n = uvs.len();
    if n < 3 {
        return 0.0;
    }
    let mut area = 0.0f32;
    for i in 0..n {
        let p1 = uvs[i];
        let p2 = uvs[(i + 1) % n];
        area += p1[0] * p2[1] - p2[0] * p1[1];
    }
    0.5 * area.abs()
}

/// Calculate 2D signed area of a polygon in UV space using the Shoelace formula.
#[inline]
pub fn calculate_uv_area(uvs: &[Vec2]) -> f32 {
    let n = uvs.len();
    if n < 3 {
        return 0.0;
    }
    let mut area = 0.0f32;
    for i in 0..n {
        let uv1 = uvs[i];
        let uv2 = uvs[(i + 1) % n];
        area += uv1.x * uv2.y - uv2.x * uv1.y;
    }
    0.5 * area.abs()
}

/// Calculate 2D axis-aligned bounding box (AABB) of UV loop coordinates.
#[inline]
pub fn get_uv_bounds(uvs: &[Vec2]) -> Aabb2d {
    if uvs.is_empty() {
        return Aabb2d::ZERO;
    }
    let mut min_u = uvs[0].x;
    let mut max_u = uvs[0].x;
    let mut min_v = uvs[0].y;
    let mut max_v = uvs[0].y;

    for uv in &uvs[1..] {
        min_u = min_u.min(uv.x);
        max_u = max_u.max(uv.x);
        min_v = min_v.min(uv.y);
        max_v = max_v.max(uv.y);
    }

    Aabb2d::new(Vec2::new(min_u, min_v), Vec2::new(max_u, max_v))
}

/// Calculate geometric center vector of UV coordinates.
#[inline]
pub fn get_uv_center(uvs: &[Vec2]) -> Vec2 {
    if uvs.is_empty() {
        return Vec2::ZERO;
    }
    let mut sum = Vec2::ZERO;
    for uv in uvs {
        sum += *uv;
    }
    sum / (uvs.len() as f32)
}

/// Check if face UVs ([f32; 2]) are collapsed to a point, line segment, or near zero 2D area.
#[inline]
pub(crate) fn is_uv_collapsed_2d(uvs: &[[f32; 2]], pixel_step: Option<[f32; 2]>) -> bool {
    if uvs.len() < 3 {
        return true;
    }
    let (area_thresh, dist_thresh) = if let Some([su, sv]) = pixel_step {
        (su * sv * 0.01, su.min(sv) * 0.02)
    } else {
        (1e-6, 1e-4)
    };

    if calculate_uv_area_2d(uvs) < area_thresh {
        return true;
    }

    let mut max_dist_sq = 0.0f32;
    for i in 0..uvs.len() {
        for j in (i + 1)..uvs.len() {
            let du = uvs[i][0] - uvs[j][0];
            let dv = uvs[i][1] - uvs[j][1];
            let d2 = du * du + dv * dv;
            if d2 > max_dist_sq {
                max_dist_sq = d2;
            }
        }
    }

    max_dist_sq < (dist_thresh * dist_thresh)
}

/// Check if face UVs are collapsed to a point, line segment, or near zero 2D area.
///
/// Adapts dynamically to the face's UV pixel resolution if `pixel_step` is provided.
#[inline]
pub fn is_uv_collapsed(
    uvs: &[Vec2],
    area_threshold: Option<f32>,
    dist_threshold: Option<f32>,
    pixel_step: Option<(f32, f32)>,
) -> bool {
    if uvs.len() < 3 {
        return true;
    }

    let (calc_area_threshold, calc_dist_threshold) = if let Some((step_u, step_v)) = pixel_step {
        (
            area_threshold.unwrap_or(step_u * step_v * 0.05),
            dist_threshold.unwrap_or(step_u.min(step_v) * 0.1),
        )
    } else {
        (
            area_threshold.unwrap_or(1e-6),
            dist_threshold.unwrap_or(1e-4),
        )
    };

    if calculate_uv_area(uvs) < calc_area_threshold {
        return true;
    }

    let mut max_dist_sq = 0.0f32;
    for i in 0..uvs.len() {
        for j in (i + 1)..uvs.len() {
            let dist_sq = (uvs[i] - uvs[j]).length_squared();
            if dist_sq > max_dist_sq {
                max_dist_sq = dist_sq;
            }
        }
    }

    max_dist_sq < (calc_dist_threshold * calc_dist_threshold)
}

/// Scale individual UV coordinates in place around their geometric center.
#[inline]
pub fn scale_uv(uvs: &[Vec2], scale_factor: f32) -> Vec<Vec2> {
    if uvs.is_empty() {
        return Vec::new();
    }
    let center = get_uv_center(uvs);
    uvs.iter()
        .map(|uv| center + (*uv - center) * scale_factor)
        .collect()
}

/// Batch in-place UV scaling around each face's geometric UV center.
///
/// `uvs` is a flat interleaved `[u0, v0, u1, v1, ...]` buffer indexed by
/// `(face_loop_starts[f] .. face_loop_starts[f] + face_loop_totals[f])`.
/// Returns the number of faces scaled.
pub fn scale_mesh_uvs_inplace(
    uvs: &mut [f32],
    face_loop_starts: &[u32],
    face_loop_totals: &[u32],
    scale_factor: f32,
) -> usize {
    let face_count = face_loop_starts.len().min(face_loop_totals.len());
    let total_loops = uvs.len() / 2;
    let mut scaled_faces = 0usize;

    for f in 0..face_count {
        let start = face_loop_starts[f] as usize;
        let count = face_loop_totals[f] as usize;
        if count == 0 || start.saturating_add(count) > total_loops {
            continue;
        }
        let mut sum_u = 0.0f32;
        let mut sum_v = 0.0f32;
        for i in start..(start + count) {
            sum_u += uvs[i * 2];
            sum_v += uvs[i * 2 + 1];
        }
        let inv_n = 1.0f32 / (count as f32);
        let cu = sum_u * inv_n;
        let cv = sum_v * inv_n;
        for i in start..(start + count) {
            uvs[i * 2] = cu + (uvs[i * 2] - cu) * scale_factor;
            uvs[i * 2 + 1] = cv + (uvs[i * 2 + 1] - cv) * scale_factor;
        }
        scaled_faces += 1;
    }

    scaled_faces
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn test_uv_area_quad() {
        let quad = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(0.0, 1.0),
        ];
        assert!((calculate_uv_area(&quad) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_uv_bounds_and_center() {
        let quad = vec![
            Vec2::new(0.2, 0.3),
            Vec2::new(0.8, 0.3),
            Vec2::new(0.8, 0.7),
            Vec2::new(0.2, 0.7),
        ];
        let bounds = get_uv_bounds(&quad);
        assert!((bounds.min.x - 0.2).abs() < 1e-6);
        assert!((bounds.max.x - 0.8).abs() < 1e-6);
        assert!((bounds.min.y - 0.3).abs() < 1e-6);
        assert!((bounds.max.y - 0.7).abs() < 1e-6);
        assert!((bounds.width() - 0.6).abs() < 1e-6);
        assert!((bounds.height() - 0.4).abs() < 1e-6);

        let center = get_uv_center(&quad);
        assert!((center.x - 0.5).abs() < 1e-6);
        assert!((center.y - 0.5).abs() < 1e-6);
    }

    #[test]
    fn test_uv_collapse_detection() {
        let collapsed_line = vec![
            Vec2::new(0.5, 0.5),
            Vec2::new(0.5, 0.5),
            Vec2::new(0.5, 0.5),
        ];
        assert!(is_uv_collapsed(&collapsed_line, None, None, None));

        let valid_quad = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(0.0, 1.0),
        ];
        assert!(!is_uv_collapsed(&valid_quad, None, None, None));
    }

    #[test]
    fn test_scale_uv() {
        let quad = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(0.0, 1.0),
        ];
        let scaled = scale_uv(&quad, 0.5);
        assert!((scaled[0].x - 0.25).abs() < 1e-6);
        assert!((scaled[0].y - 0.25).abs() < 1e-6);
        assert!((scaled[2].x - 0.75).abs() < 1e-6);
        assert!((scaled[2].y - 0.75).abs() < 1e-6);
    }

    #[test]
    fn test_uv_area_2d_and_collapse_2d() {
        let quad_uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert!((calculate_uv_area_2d(&quad_uvs) - 1.0).abs() < 1e-6);
        assert!(!is_uv_collapsed_2d(
            &quad_uvs,
            Some([1.0 / 16.0, 1.0 / 16.0])
        ));

        let collapsed_line = [[0.1, 0.2], [0.1, 0.2], [0.1, 0.2], [0.1, 0.2]];
        assert_eq!(calculate_uv_area_2d(&collapsed_line), 0.0);
        assert!(is_uv_collapsed_2d(
            &collapsed_line,
            Some([1.0 / 16.0, 1.0 / 16.0])
        ));
    }
}
