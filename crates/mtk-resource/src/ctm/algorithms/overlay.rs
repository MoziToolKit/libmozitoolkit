use crate::ctm::model::{extract_block_name, ConnectLogic, CtmRule};
use crate::ctm::solver::{NeighborSolidLookup, NeighborTileLookup};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};
use glam::IVec3;
use mtk_core::Direction;

#[inline]
fn is_air_state(s: &str) -> bool {
    matches!(
        s,
        "" | "air"
            | "minecraft:air"
            | "minecraft:cave_air"
            | "minecraft:void_air"
            | "cave_air"
            | "void_air"
    )
}

#[inline]
fn canonical_block_name(state: &str) -> std::borrow::Cow<'_, str> {
    let name = extract_block_name(state);
    if name.contains(':') {
        std::borrow::Cow::Borrowed(name)
    } else {
        std::borrow::Cow::Owned(format!("{DEFAULT_NAMESPACE}:{name}"))
    }
}

/// Solves Continuity's 17-tile `method=overlay` (`StandardOverlayQuadProcessor.java:214-328`),
/// returning 0..=4 tile indices in `0..17` to emit as extra overlay quads on top of the base face.
///
/// Tile legend (matching OptiFine / Continuity):
/// - `0`: corner D+R, `1`: D, `2`: corner L+D, `3`: D+R, `4`: L+D, `5`: L+D+R, `6`: L+D+U,
/// - `7`: R, `8`: L+D+R+U, `9`: L, `10`: R+U, `11`: L+U, `12`: D+R+U, `13`: L+R+U,
/// - `14`: corner R+U, `15`: U, `16`: corner L+U.
#[allow(clippy::too_many_arguments)]
pub(crate) fn solve_standard_overlay_tiles<F, S>(
    rule: &CtmRule,
    state: &str,
    face: Direction,
    tangents: (Direction, Direction),
    world_pos: IVec3,
    base_tile: Option<&ResourceLocation>,
    get_block: &F,
    get_neighbor_tile: Option<NeighborTileLookup<'_>>,
    get_neighbor_solid: Option<NeighborSolidLookup<'_>>,
) -> Vec<usize>
where
    F: Fn(IVec3) -> Option<S>,
    S: AsRef<str>,
{
    let (up, left) = tangents;
    let down = up.opposite();
    let right = left.opposite();
    // Continuity `directions` = [left, down, right, up] -> bits [1, 2, 4, 8]
    let dirs = [left, down, right, up];
    let face_off = face.offset();
    let self_block = canonical_block_name(state);

    let is_unoccluded_front = |n_pos: IVec3| -> bool {
        let front_pos = n_pos + face_off;
        if let Some(solid_fn) = get_neighbor_solid {
            !solid_fn(front_pos).1
        } else {
            match get_block(front_pos) {
                None => true,
                Some(front) => is_air_state(front.as_ref()),
            }
        }
    };

    let applies_overlay = |n_pos: IVec3, n_state: &str| -> bool {
        if is_air_state(n_state) {
            return false;
        }
        // Continuity `StandardOverlayQuadProcessor.java:101`: only full-block neighbors apply overlays.
        if let Some(solid_fn) = get_neighbor_solid {
            if !solid_fn(n_pos).0 {
                return false;
            }
        }
        // Continuity `StandardOverlayQuadProcessor.java:104-114`: AND-combine `connectBlocks`,
        // `connectTiles`, and `!connectionPredicate.shouldConnect`.
        if !rule.connect_blocks.is_empty()
            && !rule.connect_blocks.iter().any(|m| m.matches(n_state))
        {
            return false;
        }
        if !rule.connect_tiles.is_empty() {
            let Some(tile_fn) = get_neighbor_tile else {
                return false;
            };
            if !tile_fn(n_pos, face).is_some_and(|nt| rule.connect_tiles.contains(&nt)) {
                return false;
            }
        }
        let n_block = canonical_block_name(n_state);
        match &rule.connect_logic {
            ConnectLogic::SameBlock => n_block != self_block,
            ConnectLogic::SameState => state != n_state,
            ConnectLogic::SameTile => {
                if let (Some(tile_fn), Some(bt)) = (get_neighbor_tile, base_tile) {
                    tile_fn(n_pos, face).as_ref() != Some(bt)
                } else {
                    n_block != self_block
                }
            }
            ConnectLogic::BlockNames(names) => {
                n_block != self_block && names.iter().any(|b| b == n_block.as_ref())
            }
            ConnectLogic::Textures(allowed) => {
                n_block != self_block
                    && get_neighbor_tile
                        .and_then(|tile_fn| tile_fn(n_pos, face))
                        .is_some_and(|nt| allowed.contains(&nt))
            }
            ConnectLogic::Predicate(pred) => {
                let front_opt = get_block(n_pos + face_off);
                n_block != self_block
                    && !pred.evaluate(state, n_state, front_opt.as_ref().map(|s| s.as_ref()))
            }
        }
    };

    let has_same_overlay = |n_pos: IVec3, n_state_opt: Option<&str>| -> bool {
        let Some(n_state) = n_state_opt else {
            return false;
        };
        if !rule.match_blocks.is_empty() && !rule.match_blocks.iter().any(|m| m.matches(n_state)) {
            return false;
        }
        if !rule.match_tiles.is_empty() {
            if let Some(tile_fn) = get_neighbor_tile {
                if !tile_fn(n_pos, face).is_some_and(|t| rule.match_tiles.contains(&t)) {
                    return false;
                }
            }
        }
        true
    };

    let applies_corner = |d0: Direction, d1: Direction| -> bool {
        let c_pos = world_pos + d0.offset() + d1.offset();
        if !is_unoccluded_front(c_pos) {
            return false;
        }
        get_block(c_pos).is_some_and(|s| applies_overlay(c_pos, s.as_ref()))
    };

    let mut applications = 0u8;
    let mut neighbor_states: [Option<String>; 4] = [None, None, None, None];
    let mut neighbor_positions = [IVec3::ZERO; 4];

    for (i, &d) in dirs.iter().enumerate() {
        let n_pos = world_pos + d.offset();
        neighbor_positions[i] = n_pos;
        if is_unoccluded_front(n_pos) {
            if let Some(ns) = get_block(n_pos) {
                let ns_str = ns.as_ref();
                if applies_overlay(n_pos, ns_str) {
                    applications |= 1 << i;
                }
                neighbor_states[i] = Some(ns_str.to_string());
            }
        }
    }

    let mut out = Vec::with_capacity(4);
    let from_two_adj = |out: &mut Vec<usize>,
                        i0: usize,
                        i1: usize,
                        d0: Direction,
                        d1: Direction,
                        s: usize,
                        c: usize| {
        out.push(s);
        if (has_same_overlay(neighbor_positions[i0], neighbor_states[i0].as_deref())
            || has_same_overlay(neighbor_positions[i1], neighbor_states[i1].as_deref()))
            && applies_corner(d0, d1)
        {
            out.push(c);
        }
    };
    let from_one = |out: &mut Vec<usize>,
                    i0: usize,
                    i1: usize,
                    i2: usize,
                    d0: Direction,
                    d1: Direction,
                    d2: Direction,
                    s: usize,
                    c01: usize,
                    c12: usize| {
        let s1 = has_same_overlay(neighbor_positions[i1], neighbor_states[i1].as_deref());
        let check01 =
            s1 || has_same_overlay(neighbor_positions[i0], neighbor_states[i0].as_deref());
        let check12 =
            s1 || has_same_overlay(neighbor_positions[i2], neighbor_states[i2].as_deref());
        out.push(s);
        if check01 && applies_corner(d0, d1) {
            out.push(c01);
        }
        if check12 && applies_corner(d1, d2) {
            out.push(c12);
        }
    };

    match applications {
        0b1111 => out.push(8),
        0b0111 => out.push(5),
        0b1011 => out.push(6),
        0b1101 => out.push(13),
        0b1110 => out.push(12),
        0b0101 => {
            out.push(9);
            out.push(7);
        }
        0b1010 => {
            out.push(1);
            out.push(15);
        }
        0b0011 => from_two_adj(&mut out, 2, 3, dirs[2], dirs[3], 4, 14),
        0b0110 => from_two_adj(&mut out, 3, 0, dirs[3], dirs[0], 3, 16),
        0b1100 => from_two_adj(&mut out, 0, 1, dirs[0], dirs[1], 10, 2),
        0b1001 => from_two_adj(&mut out, 1, 2, dirs[1], dirs[2], 11, 0),
        0b0001 => from_one(&mut out, 1, 2, 3, dirs[1], dirs[2], dirs[3], 9, 0, 14),
        0b0010 => from_one(&mut out, 2, 3, 0, dirs[2], dirs[3], dirs[0], 1, 14, 16),
        0b0100 => from_one(&mut out, 3, 0, 1, dirs[3], dirs[0], dirs[1], 7, 16, 2),
        0b1000 => from_one(&mut out, 0, 1, 2, dirs[0], dirs[1], dirs[2], 15, 2, 0),
        0b0000 => {
            let s0 = has_same_overlay(neighbor_positions[0], neighbor_states[0].as_deref());
            let s1 = has_same_overlay(neighbor_positions[1], neighbor_states[1].as_deref());
            let s2 = has_same_overlay(neighbor_positions[2], neighbor_states[2].as_deref());
            let s3 = has_same_overlay(neighbor_positions[3], neighbor_states[3].as_deref());
            if (s0 || s1) && applies_corner(dirs[0], dirs[1]) {
                out.push(2);
            }
            if (s1 || s2) && applies_corner(dirs[1], dirs[2]) {
                out.push(0);
            }
            if (s2 || s3) && applies_corner(dirs[2], dirs[3]) {
                out.push(14);
            }
            if (s3 || s0) && applies_corner(dirs[3], dirs[0]) {
                out.push(16);
            }
        }
        _ => {}
    }

    out
}
