use crate::ctm::model::{coordinate_random, extract_block_name, CtmOrientationMode, CtmSymmetry};
use crate::ctm::tables::OVERLAY_17_LOOKUP;
use glam::IVec3;
use mtk_core::Direction;

/// Derives the Continuity 0..7 orientation index comparing resolved `(up, left)` tangents against
/// `face.canonical_face_tangents()`.
fn orientation_index(face: Direction, tangents: (Direction, Direction)) -> u8 {
    let (cu, cl) = face.canonical_face_tangents();
    let cd = cu.opposite();
    let cr = cl.opposite();
    let (u, l) = tangents;
    if (u, l) == (cu, cl) {
        0
    } else if (u, l) == (cl, cd) {
        1
    } else if (u, l) == (cd, cr) {
        2
    } else if (u, l) == (cr, cu) {
        3
    } else if (u, l) == (cu, cr) {
        4
    } else if (u, l) == (cl, cu) {
        5
    } else if (u, l) == (cd, cl) {
        6
    } else if (u, l) == (cr, cd) {
        7
    } else {
        0
    }
}

/// Solves an NxM `repeat` CTM pattern matching Continuity `RepeatSpriteProvider.java:35-120`:
/// supports `symmetry`, `orient`, and OptiFine/Continuity's `-x - 1` / `-z - 1` parity on
/// North, East, and Down faces.
pub(crate) fn solve_repeat_with_tangents(
    face: Direction,
    state: &str,
    tangents: (Direction, Direction),
    orientation_mode: CtmOrientationMode,
    symmetry: CtmSymmetry,
    world_pos: IVec3,
    width: u32,
    height: u32,
) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }

    let sym_face = symmetry.apply(face);
    let x = world_pos.x;
    let y = world_pos.y;
    let z = world_pos.z;

    let (mut sx, mut sy) = match sym_face {
        Direction::Down => (x, -z - 1),
        Direction::Up => (x, z),
        Direction::North => (-x - 1, -y),
        Direction::South => (x, -y),
        Direction::West => (z, -y),
        Direction::East => (-z - 1, -y),
    };

    if orientation_mode != CtmOrientationMode::None {
        let resolved = orientation_mode.resolve_tangents(face, state, tangents);
        match orientation_index(face, resolved) {
            1 => {
                let tmp = sx;
                sx = -sy - 1;
                sy = tmp;
            }
            2 => {
                sx = -sx - 1;
                sy = -sy - 1;
            }
            3 => {
                let tmp = sx;
                sx = sy;
                sy = -tmp - 1;
            }
            4 => {
                sx = -sx - 1;
            }
            5 => {
                std::mem::swap(&mut sx, &mut sy);
            }
            6 => {
                sy = -sy - 1;
            }
            7 => {
                let tmp = sx;
                sx = -sy - 1;
                sy = -tmp - 1;
            }
            _ => {}
        }
    }

    let u = sx.rem_euclid(width as i32) as u32;
    let v = sy.rem_euclid(height as i32) as u32;
    Some((v * width + u) as usize)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn solve_random<F, S>(
    state: &str,
    face: Direction,
    world_pos: IVec3,
    weights: &[f32],
    total_weight: f32,
    symmetry: CtmSymmetry,
    linked: bool,
    random_loops: u8,
    num_tiles: usize,
    get_block: &F,
) -> usize
where
    F: Fn(IVec3) -> Option<S>,
    S: AsRef<str>,
{
    if num_tiles == 0 {
        return 0;
    }

    let mut qy = world_pos.y;
    if linked {
        // Continuity `RandomSpriteProvider.java:44-54`: walk down at most 3 blocks while matching.
        let self_block = extract_block_name(state);
        for _ in 0..3 {
            let below = IVec3::new(world_pos.x, qy - 1, world_pos.z);
            if let Some(below_state) = get_block(below) {
                if extract_block_name(below_state.as_ref()) == self_block {
                    qy -= 1;
                    continue;
                }
            }
            break;
        }
    }

    let sym_face = symmetry.apply(face);
    let (rx, ry, rz) = match symmetry {
        CtmSymmetry::All => (0, 0, 0),
        CtmSymmetry::None | CtmSymmetry::Opposite => (
            sym_face.offset().x * 26,
            sym_face.offset().y * 26,
            sym_face.offset().z * 26,
        ),
    };

    let mut seed_x = world_pos.x.wrapping_add(rx);
    let mut seed_y = qy.wrapping_add(ry);
    let mut seed_z = world_pos.z.wrapping_add(rz);
    for _ in 0..random_loops {
        let mix = (seed_x.wrapping_mul(31) ^ seed_z.wrapping_mul(17) ^ seed_y).wrapping_mul(37);
        seed_x = seed_x.wrapping_add(mix);
        seed_y = seed_y.wrapping_add(mix >> 3);
        seed_z = seed_z.wrapping_add(mix >> 7);
    }

    let rand_val = coordinate_random(seed_x, seed_y, seed_z);
    if weights.is_empty() || total_weight <= 0.0 {
        return ((rand_val * (num_tiles as f32)) as usize).min(num_tiles - 1);
    }
    let target = rand_val * total_weight;
    let mut accum = 0.0f32;
    let mut chosen_idx = 0;
    for (i, &w) in weights.iter().enumerate().take(num_tiles) {
        accum += w;
        if target < accum {
            chosen_idx = i;
            break;
        }
    }
    chosen_idx
}

pub(crate) fn solve_overlay_with_tangents<F>(
    _face: Direction,
    tangents: (Direction, Direction),
    check_connect: &F,
) -> Option<usize>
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

    let tile_idx = OVERLAY_17_LOOKUP[bits as usize];
    if tile_idx >= 0 {
        Some(tile_idx as usize)
    } else {
        None
    }
}
