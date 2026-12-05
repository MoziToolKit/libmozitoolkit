mod directional;
mod overlay;
mod patterns;

use crate::ctm::tables::CTM_47_LOOKUP;
use glam::IVec3;
use mtk_core::Direction;

pub(crate) use directional::*;
pub(crate) use overlay::*;
pub(crate) use patterns::*;

/// Solves full 47-tile CTM pattern using explicit 2D face tangents `(up, left)`.
pub(crate) fn solve_full_ctm_with_tangents<F>(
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

    let mut bits = 0u8;
    if check_connect(up.offset() + left.offset()) {
        bits |= 1 << 7;
    }
    if check_connect(up.offset()) {
        bits |= 1 << 6;
    }
    if check_connect(up.offset() + right.offset()) {
        bits |= 1 << 5;
    }
    if check_connect(right.offset()) {
        bits |= 1 << 4;
    }
    if check_connect(down.offset() + right.offset()) {
        bits |= 1 << 3;
    }
    if check_connect(down.offset()) {
        bits |= 1 << 2;
    }
    if check_connect(down.offset() + left.offset()) {
        bits |= 1 << 1;
    }
    if check_connect(left.offset()) {
        bits |= 1;
    }

    CTM_47_LOOKUP[bits as usize] as usize
}

/// Solves 5-tile compact CTM (OptiFine `ctm_compact` & Chisel/CTM Mod `CTM`) per quadrant
/// using explicit 2D face tangents `(up, left)`.
///
/// Returns `[TL, TR, BL, BR]` tile indices in `0..=4`:
/// - `0`: isolated corner (both H and V borders)
/// - `1`: fully connected inner (no borders)
/// - `2`: vertical connection only (left/right borders)
/// - `3`: horizontal connection only (top/bottom borders)
/// - `4`: inner corner dot (H and V connected, diagonal not connected)
pub(crate) fn solve_compact_quadrants_with_tangents<F>(
    _face: Direction,
    tangents: (Direction, Direction),
    check_connect: &F,
) -> [usize; 4]
where
    F: Fn(IVec3) -> bool,
{
    let (up, left) = tangents;
    let down = up.opposite();
    let right = left.opposite();

    let u_off = up.offset();
    let d_off = down.offset();
    let l_off = left.offset();
    let r_off = right.offset();

    let up_c = check_connect(u_off);
    let down_c = check_connect(d_off);
    let left_c = check_connect(l_off);
    let right_c = check_connect(r_off);

    let pick = |h_conn: bool, v_conn: bool, diag_off: IVec3| -> usize {
        match (h_conn, v_conn) {
            (false, false) => 0,
            (false, true) => 2,
            (true, false) => 3,
            (true, true) => {
                if check_connect(diag_off) {
                    1
                } else {
                    4
                }
            }
        }
    };

    [
        pick(left_c, up_c, u_off + l_off),    // TL
        pick(right_c, up_c, u_off + r_off),   // TR
        pick(left_c, down_c, d_off + l_off),  // BL
        pick(right_c, down_c, d_off + r_off), // BR
    ]
}
