use crate::ctm::model::extract_state_axis;
use glam::IVec3;
use mtk_core::Direction;

/// Continuity `HorizontalVerticalSpriteProvider.SECONDARY_SPRITE_INDEX_MAP`.
/// Bit values:
/// ```text
/// 32  16   8
///      *
///  1   2   4
/// ```
const HV_SECONDARY_MAP: [usize; 64] = [
    3, 3, 6, 3, 3, 3, 3, 3, 3, 3, 6, 3, 3, 3, 3, 3, 4, 4, 5, 4, 4, 4, 4, 4, 3, 3, 6, 3, 3, 3, 3, 3,
    3, 3, 6, 3, 3, 3, 3, 3, 3, 3, 6, 3, 3, 3, 3, 3, 3, 3, 6, 3, 3, 3, 3, 3, 3, 3, 6, 3, 3, 3, 3, 3,
];

/// Continuity `VerticalHorizontalSpriteProvider.SECONDARY_SPRITE_INDEX_MAP`.
/// Bit values:
/// ```text
/// 32      16
///  1   *   8
///  2       4
/// ```
const VH_SECONDARY_MAP: [usize; 64] = [
    3, 6, 3, 3, 3, 6, 3, 3, 4, 5, 4, 4, 3, 6, 3, 3, 3, 6, 3, 3, 3, 6, 3, 3, 3, 6, 3, 3, 3, 6, 3, 3,
    3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
];

pub(crate) fn solve_horizontal_with_tangents<F>(
    _face: Direction,
    tangents: (Direction, Direction),
    check_connect: &F,
) -> usize
where
    F: Fn(IVec3) -> bool,
{
    let (_up, left) = tangents;
    let right = left.opposite();
    let left_c = check_connect(left.offset());
    let right_c = check_connect(right.offset());

    match (left_c, right_c) {
        (true, true) => 1,
        (true, false) => 2,
        (false, true) => 0,
        (false, false) => 3,
    }
}

pub(crate) fn solve_vertical_with_tangents<F>(
    _face: Direction,
    tangents: (Direction, Direction),
    check_connect: &F,
) -> usize
where
    F: Fn(IVec3) -> bool,
{
    let (up, _left) = tangents;
    let down = up.opposite();
    let up_c = check_connect(up.offset());
    let down_c = check_connect(down.offset());

    match (up_c, down_c) {
        (true, true) => 1,
        (true, false) => 0,
        (false, true) => 2,
        (false, false) => 3,
    }
}

pub(crate) fn solve_horizontal_vertical_with_tangents<F>(
    _face: Direction,
    tangents: (Direction, Direction),
    check_connect: &F,
) -> usize
where
    F: Fn(IVec3) -> bool,
{
    let (up, left) = tangents;
    let down = up.opposite();
    let right = left.opposite();
    // Continuity directions order: [left, down, right, up]
    let dirs = [left, down, right, up];

    let left_c = check_connect(left.offset());
    let right_c = check_connect(right.offset());
    if left_c || right_c {
        return match (left_c, right_c) {
            (true, true) => 1,
            (true, false) => 2,
            (false, true) => 0,
            (false, false) => unreachable!(),
        };
    }

    let mut secondary = 0usize;
    for i in 0..2 {
        let primary_dir = dirs[i * 2 + 1];
        if check_connect(primary_dir.offset()) {
            secondary |= 1 << (i * 3 + 1);
            for j in 0..2 {
                let side_dir = dirs[((i + j) % 2) * 2];
                if check_connect(primary_dir.offset() + side_dir.offset()) {
                    secondary |= 1 << (i * 3 + j * 2);
                }
            }
        }
    }
    HV_SECONDARY_MAP[secondary]
}

pub(crate) fn solve_vertical_horizontal_with_tangents<F>(
    _face: Direction,
    tangents: (Direction, Direction),
    check_connect: &F,
) -> usize
where
    F: Fn(IVec3) -> bool,
{
    let (up, left) = tangents;
    let down = up.opposite();
    let right = left.opposite();
    let dirs = [left, down, right, up];

    let up_c = check_connect(up.offset());
    let down_c = check_connect(down.offset());
    if up_c || down_c {
        return match (up_c, down_c) {
            (true, true) => 1,
            (true, false) => 0,
            (false, true) => 2,
            (false, false) => unreachable!(),
        };
    }

    let mut secondary = 0usize;
    for i in 0..2 {
        let primary_dir = dirs[i * 2];
        if check_connect(primary_dir.offset()) {
            secondary |= 1 << (i * 3);
            for j in 0..2 {
                let side_dir = dirs[((i + j) % 2) * 2 + 1];
                if check_connect(primary_dir.offset() + side_dir.offset()) {
                    secondary |= 1 << ((i * 3 + j * 2 + 5) % 6);
                }
            }
        }
    }
    VH_SECONDARY_MAP[secondary]
}

/// Continuity `TopQuadProcessor`: uses block `axis=x|y|z` (default `y`), skips the two end faces
/// along that axis, and checks the positive-axis neighbor.
pub(crate) fn solve_top_with_tangents<F>(
    face: Direction,
    state: &str,
    _tangents: (Direction, Direction),
    check_connect: &F,
) -> bool
where
    F: Fn(IVec3) -> bool,
{
    let up = match extract_state_axis(state) {
        Some('x') => {
            if matches!(face, Direction::East | Direction::West) {
                return false;
            }
            Direction::East
        }
        Some('z') => {
            if matches!(face, Direction::North | Direction::South) {
                return false;
            }
            Direction::South
        }
        _ => {
            if matches!(face, Direction::Up | Direction::Down) {
                return false;
            }
            Direction::Up
        }
    };
    check_connect(up.offset())
}
