//! Zero-thickness planar element geometry helpers.
//!
//! During lossless model baking (`ModelBaker`), only genuinely zero-area degenerate faces
//! (0D points, 1D line segments, and edge faces orthogonal to a 2D plane's normal) are skipped.
//! Opposing front/back faces on zero-thickness planar elements (plants like `cross.json`, crops,
//! ladders, rails, decals) are preserved verbatim in `.mtkcache` so hardware-culled renderers
//! (WebGPU/WebGL/wgpu) render both sides natively, while DCC hosts (Blender) collapse them to
//! canonical single-sided faces at meshing time via `preferred_planar_keep_dir`.

use mtk_core::Direction;

/// Returns `true` if `orig_dir` has zero geometric area on an element spanning `from_pos..to_pos`
/// (a 0D point, 1D line segment, or degenerate edge face of a 2D zero-thickness plane).
///
/// Never skips opposing front/back faces of a 2D zero-thickness plane so baked models remain
/// lossless for backface-culled realtime renderers.
#[inline]
pub(crate) fn is_degenerate_zero_area_face(
    from_pos: [f32; 3],
    to_pos: [f32; 3],
    orig_dir: Direction,
) -> bool {
    let is_zero_x = (from_pos[0] - to_pos[0]).abs() < 1e-4;
    let is_zero_y = (from_pos[1] - to_pos[1]).abs() < 1e-4;
    let is_zero_z = (from_pos[2] - to_pos[2]).abs() < 1e-4;

    // A 0D point or 1D line segment has zero area on all 6 faces; skip every face.
    if (is_zero_x as u8) + (is_zero_y as u8) + (is_zero_z as u8) >= 2 {
        return true;
    }

    if is_zero_z {
        orig_dir != Direction::North && orig_dir != Direction::South
    } else if is_zero_x {
        orig_dir != Direction::West && orig_dir != Direction::East
    } else if is_zero_y {
        orig_dir != Direction::Down && orig_dir != Direction::Up
    } else {
        false
    }
}

/// Returns the canonical face direction to keep when collapsing a zero-thickness 2D planar element
/// into a single double-sided face for DCC renderers (Blender Cycles/EEVEE).
///
/// Chooses the outward/inward-facing normal matching Minecraft wall/floor/ceiling conventions
/// (`Up` for floor decals/rails/lily pads, `Down` for ceiling decals, inward for wall vines/ladders,
/// `North`/`West` for centered `cross.json` plants).
#[inline]
pub(crate) fn preferred_planar_keep_dir(from_pos: [f32; 3], to_pos: [f32; 3]) -> Option<Direction> {
    let is_zero_x = (from_pos[0] - to_pos[0]).abs() < 1e-4;
    let is_zero_y = (from_pos[1] - to_pos[1]).abs() < 1e-4;
    let is_zero_z = (from_pos[2] - to_pos[2]).abs() < 1e-4;

    if (is_zero_x as u8) + (is_zero_y as u8) + (is_zero_z as u8) != 1 {
        return None;
    }

    if is_zero_z {
        Some(if from_pos[2] > 8.0 + 1e-4 {
            Direction::North
        } else if from_pos[2] < 8.0 - 1e-4 {
            Direction::South
        } else {
            Direction::North
        })
    } else if is_zero_x {
        Some(if from_pos[0] > 8.0 + 1e-4 {
            Direction::West
        } else if from_pos[0] < 8.0 - 1e-4 {
            Direction::East
        } else {
            Direction::West
        })
    } else {
        Some(if from_pos[1] >= 15.0 - 1e-4 {
            Direction::Down
        } else {
            Direction::Up
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_degenerate_point_and_line_elements_skip_all_faces() {
        for dir in Direction::ALL {
            assert!(
                is_degenerate_zero_area_face([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], dir),
                "0D point should skip {dir:?}"
            );
            assert!(
                is_degenerate_zero_area_face([0.0, 0.0, 0.0], [16.0, 0.0, 0.0], dir),
                "1D line should skip {dir:?}"
            );
        }
    }

    #[test]
    fn test_zero_thickness_plane_preserves_both_opposing_faces() {
        assert!(!is_degenerate_zero_area_face(
            [0.8, 0.0, 8.0],
            [15.2, 16.0, 8.0],
            Direction::North
        ));
        assert!(!is_degenerate_zero_area_face(
            [0.8, 0.0, 8.0],
            [15.2, 16.0, 8.0],
            Direction::South
        ));
        assert!(is_degenerate_zero_area_face(
            [0.8, 0.0, 8.0],
            [15.2, 16.0, 8.0],
            Direction::East
        ));
    }

    #[test]
    fn test_preferred_planar_keep_dir_conventions() {
        assert_eq!(
            preferred_planar_keep_dir([0.8, 0.0, 8.0], [15.2, 16.0, 8.0]),
            Some(Direction::North)
        );
        assert_eq!(
            preferred_planar_keep_dir([0.0, 0.25, 0.0], [16.0, 0.25, 16.0]),
            Some(Direction::Up)
        );
        assert_eq!(
            preferred_planar_keep_dir([0.0, 15.8, 0.0], [16.0, 15.8, 16.0]),
            Some(Direction::Down)
        );
        assert_eq!(
            preferred_planar_keep_dir([0.0, 0.0, 15.2], [16.0, 16.0, 15.2]),
            Some(Direction::North)
        );
        assert_eq!(
            preferred_planar_keep_dir([0.0, 0.0, 0.8], [16.0, 16.0, 0.8]),
            Some(Direction::South)
        );
    }
}
