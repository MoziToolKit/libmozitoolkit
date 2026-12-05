use glam::{Vec2, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::BakedFace;

use super::GreedyCell;
use crate::mesher::ao::should_flip_quad_diagonal;
use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::emitter::push_corner_colors;
use crate::mesher::grid_pool::{GridVertexPool, UNIT_CUBE_CORNERS};
use crate::types::MesherConfig;

/// Decodes 4 local `{0, 1}` corner coordinates from `uv_orient` and scales them to `w × h`.
#[inline]
pub(crate) fn compute_tiled_local_uvs(uv_orient: u8, w: usize, h: usize) -> [[f32; 2]; 4] {
    let mut local = [Vec2::ZERO; 4];
    for (k, slot) in local.iter_mut().enumerate() {
        let code = (uv_orient >> (k * 2)) & 0b11;
        *slot = Vec2::new(((code >> 1) & 1) as f32, (code & 1) as f32);
    }
    let dv = local[1] - local[0];
    let du = local[2] - local[1];
    let wf = w as f32;
    let hf = h as f32;

    let raw = [
        local[0],
        local[0] + dv * hf,
        local[0] + dv * hf + du * wf,
        local[0] + du * wf,
    ];
    let min_x = raw[0].x.min(raw[1].x).min(raw[2].x).min(raw[3].x);
    let min_y = raw[0].y.min(raw[1].y).min(raw[2].y).min(raw[3].y);

    [
        [raw[0].x - min_x, raw[0].y - min_y],
        [raw[1].x - min_x, raw[1].y - min_y],
        [raw[2].x - min_x, raw[2].y - min_y],
        [raw[3].x - min_x, raw[3].y - min_y],
    ]
}

/// Returns the 4 integer grid corners in `0..=16` matching `UNIT_CUBE_CORNERS[dir]` winding order.
#[inline]
fn merged_grid_corners(
    dir: Direction,
    slice: usize,
    u0: usize,
    v0: usize,
    w: usize,
    h: usize,
) -> [[usize; 3]; 4] {
    match dir {
        Direction::East => [
            [slice + 1, v0 + h, u0 + w],
            [slice + 1, v0, u0 + w],
            [slice + 1, v0, u0],
            [slice + 1, v0 + h, u0],
        ],
        Direction::West => [
            [slice, v0 + h, u0],
            [slice, v0, u0],
            [slice, v0, u0 + w],
            [slice, v0 + h, u0 + w],
        ],
        Direction::Up => [
            [u0, slice + 1, v0],
            [u0, slice + 1, v0 + h],
            [u0 + w, slice + 1, v0 + h],
            [u0 + w, slice + 1, v0],
        ],
        Direction::Down => [
            [u0, slice, v0 + h],
            [u0, slice, v0],
            [u0 + w, slice, v0],
            [u0 + w, slice, v0 + h],
        ],
        Direction::South => [
            [u0, v0 + h, slice + 1],
            [u0, v0, slice + 1],
            [u0 + w, v0, slice + 1],
            [u0 + w, v0 + h, slice + 1],
        ],
        Direction::North => [
            [u0 + w, v0 + h, slice],
            [u0 + w, v0, slice],
            [u0, v0, slice],
            [u0, v0 + h, slice],
        ],
    }
}

/// Matches a `BakedFace`'s 4 vertices to `UNIT_CUBE_CORNERS[dir]` and returns its UVs in canonical order.
pub(super) fn match_baked_face_canonical_uvs(
    dir: Direction,
    face: &BakedFace,
    override_uvs: Option<&[Vec2; 4]>,
) -> Option<[Vec2; 4]> {
    let corners = UNIT_CUBE_CORNERS[dir.to_index()];
    let mut matched = [Vec2::ZERO; 4];
    let mut used_mask: u8 = 0;

    for (k, c) in corners.iter().enumerate() {
        let target = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32);
        let mut found = None;
        for i in 0..4 {
            if (used_mask & (1 << i)) == 0 && (face.vertices[i] - target).length_squared() < 1e-6 {
                found = Some(i);
                break;
            }
        }
        let idx = found?;
        used_mask |= 1 << idx;
        matched[k] = if let Some(uvs) = override_uvs {
            uvs[idx]
        } else {
            Vec2::new(face.uvs[idx].x, 1.0 - face.uvs[idx].y)
        };
    }
    Some(matched)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_merged_quad(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    config: &MesherConfig,
    world_origin: Vec3,
    grid_pool: &mut Option<GridVertexPool>,
    dir: Direction,
    dir_idx: usize,
    normal: [f32; 3],
    slice: usize,
    u0: usize,
    v0: usize,
    w: usize,
    h: usize,
    anchor: &GreedyCell,
) {
    let corners = merged_grid_corners(dir, slice, u0, v0, w, h);
    let quad = if let Some(pool) = grid_pool.as_mut() {
        [
            pool.get_or_create(
                mesh,
                config,
                world_origin,
                corners[0][0],
                corners[0][1],
                corners[0][2],
                dir_idx,
                normal,
            ),
            pool.get_or_create(
                mesh,
                config,
                world_origin,
                corners[1][0],
                corners[1][1],
                corners[1][2],
                dir_idx,
                normal,
            ),
            pool.get_or_create(
                mesh,
                config,
                world_origin,
                corners[2][0],
                corners[2][1],
                corners[2][2],
                dir_idx,
                normal,
            ),
            pool.get_or_create(
                mesh,
                config,
                world_origin,
                corners[3][0],
                corners[3][1],
                corners[3][2],
                dir_idx,
                normal,
            ),
        ]
    } else {
        let base_idx = mesh.positions.len() as u32;
        for c in corners {
            let world_pos = world_origin + Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32);
            let p = config.transform_position(world_pos);
            mesh.positions.push([p.x, p.y, p.z]);
            mesh.normals.push(normal);
        }
        [base_idx, base_idx + 1, base_idx + 2, base_idx + 3]
    };

    let ao_quad = [anchor.ao; 4];
    collector.ao_values.extend_from_slice(&ao_quad);

    let uv_transform = if w == 1 && h == 1 {
        for uv in anchor.orig_uvs {
            mesh.uvs.push([uv.x, uv.y]);
        }
        [1.0, 1.0, 0.0, 0.0]
    } else {
        let tiled = compute_tiled_local_uvs(anchor.key.uv_orient, w, h);
        for uv in tiled {
            mesh.uvs.push(uv);
        }
        anchor.uv_rect
    };

    let corner_tints = [anchor.tint_color; 4];
    push_corner_colors(mesh, anchor.average_color, anchor.tint_data, &corner_tints);

    mesh.quad_indices
        .get_or_insert_with(Vec::new)
        .extend_from_slice(&quad);

    let [i0, i1, i2, i3] = quad;
    if should_flip_quad_diagonal(ao_quad) {
        mesh.indices.extend_from_slice(&[i0, i1, i2, i0, i2, i3]);
    } else {
        mesh.indices.extend_from_slice(&[i1, i2, i3, i0, i1, i3]);
    }

    mesh.face_materials.push(anchor.key.mat_slot);
    mesh.face_tint_indices.push(anchor.key.tint_index);

    collector.push_face_interned(
        anchor.key.texture_idx,
        anchor.key.chunk_id,
        uv_transform,
        anchor.tint_data,
        corner_tints,
        anchor.block_pos,
        anchor.anim_timing,
        anchor.anim_frame_size,
    );
}
