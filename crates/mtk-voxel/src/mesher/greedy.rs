//! Attribute-equivalence 2D greedy meshing for axis-aligned cubic section faces.
//!
//! Merges adjacent coplanar 1×1 faces within a 16×16 section slice **only** when every
//! shading, UV-window, UV-orientation, biome-tint, animation, and AO attribute is identical
//! across all 4 corners. Biome transition bands (where corners differ) and concave AO corners
//! are automatically bypassed and emitted at 1×1 resolution without distortion.

use glam::{IVec3, Vec2, Vec3};
use mtk_core::{Direction, MeshData, UvLayout};
use mtk_model::BakedFace;

use crate::mesher::ao::should_flip_quad_diagonal;
use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::emitter::push_corner_colors;
use crate::mesher::grid_pool::{GridVertexPool, UNIT_CUBE_CORNERS};
use crate::mesher::shading::ResolvedFaceShading;
use crate::storage::SECTION_SIZE;
use crate::types::MesherConfig;

const SLICE_CELLS: usize = SECTION_SIZE * SECTION_SIZE;
const TOTAL_PLANES: usize = 6 * SECTION_SIZE;

#[inline]
pub(super) fn f32_bits(v: f32) -> u32 {
    if v == 0.0 {
        0
    } else {
        v.to_bits()
    }
}

#[inline]
fn colors_uniform(corners: &[[f32; 4]; 4]) -> bool {
    let c0 = corners[0];
    corners[1..].iter().all(|c| {
        (c[0] - c0[0]).abs() < 1e-4
            && (c[1] - c0[1]).abs() < 1e-4
            && (c[2] - c0[2]).abs() < 1e-4
            && (c[3] - c0[3]).abs() < 1e-4
    })
}

#[inline]
fn ao_uniform(ao: &[f32; 4]) -> bool {
    let a0 = ao[0];
    (ao[1] - a0).abs() < 1e-5 && (ao[2] - a0).abs() < 1e-5 && (ao[3] - a0).abs() < 1e-5
}

#[inline]
pub(super) fn quantize_color_u16(c: [f32; 4]) -> [u16; 4] {
    [
        (c[0].clamp(0.0, 1.0) * 65535.0).round() as u16,
        (c[1].clamp(0.0, 1.0) * 65535.0).round() as u16,
        (c[2].clamp(0.0, 1.0) * 65535.0).round() as u16,
        (c[3].clamp(0.0, 1.0) * 65535.0).round() as u16,
    ]
}

/// Bit-exact merge equivalence key for a single cubic face cell.
#[derive(Clone, Copy, PartialEq, Eq)]
struct GreedyMergeKey {
    texture_idx: i32,
    chunk_id: i32,
    mat_slot: u16,
    tint_index: i16,
    uv_orient: u8,
    uv_rect_bits: [u32; 4],
    uv_rot_bits: u32,
    tint_data_bits: [u32; 4],
    tint_color_q: [u16; 4],
    avg_color_q: [u16; 4],
    ao_bits: u32,
    anim_timing_bits: [u32; 3],
    anim_frame_size_bits: [u32; 3],
}

#[derive(Clone, Copy)]
struct GreedyCell {
    key: GreedyMergeKey,
    uv_rect: [f32; 4],
    orig_uvs: [Vec2; 4],
    tint_data: [f32; 4],
    tint_color: [f32; 4],
    average_color: [f32; 4],
    ao: f32,
    anim_timing: [f32; 3],
    anim_frame_size: [f32; 3],
    block_pos: IVec3,
}

/// Extracted full-rectangle sprite UV window and corner orientation.
pub(super) struct RectUvInfo {
    pub uv_rect: [f32; 4],
    pub uv_orient: u8,
}

/// Extracts `(u_min, v_min, u_size, v_size)` and corner orientation from 4 canonical-order UVs.
/// Returns `None` if the UVs do not form a non-degenerate axis-aligned rectangle.
pub(super) fn extract_rect_uv(canon_uvs: &[Vec2; 4]) -> Option<RectUvInfo> {
    let mut u_min = f32::INFINITY;
    let mut u_max = f32::NEG_INFINITY;
    let mut v_min = f32::INFINITY;
    let mut v_max = f32::NEG_INFINITY;
    for uv in canon_uvs {
        u_min = u_min.min(uv.x);
        u_max = u_max.max(uv.x);
        v_min = v_min.min(uv.y);
        v_max = v_max.max(uv.y);
    }
    let u_size = u_max - u_min;
    let v_size = v_max - v_min;
    if u_size < 1e-6 || v_size < 1e-6 {
        return None;
    }

    let mut local = [Vec2::ZERO; 4];
    let mut orient: u8 = 0;
    let mut seen_mask: u8 = 0;
    for k in 0..4 {
        let lu = (canon_uvs[k].x - u_min) / u_size;
        let lv = (canon_uvs[k].y - v_min) / v_size;
        let u_bit = if lu < 1e-3 {
            0u8
        } else if (lu - 1.0).abs() < 1e-3 {
            1u8
        } else {
            return None;
        };
        let v_bit = if lv < 1e-3 {
            0u8
        } else if (lv - 1.0).abs() < 1e-3 {
            1u8
        } else {
            return None;
        };
        let code = (u_bit << 1) | v_bit;
        seen_mask |= 1 << code;
        orient |= code << (k * 2);
        local[k] = Vec2::new(u_bit as f32, v_bit as f32);
    }
    if seen_mask != 0b1111 {
        return None;
    }

    // Verify rectangular edge consistency (no bowtie / twisted quad).
    let dv = local[1] - local[0];
    let du = local[2] - local[1];
    if (local[3] - local[0] - du).length_squared() > 1e-4
        || (local[2] - local[3] - dv).length_squared() > 1e-4
    {
        return None;
    }

    Some(RectUvInfo {
        uv_rect: [u_min, v_min, u_size, v_size],
        uv_orient: orient,
    })
}

/// Decodes 4 local `{0, 1}` corner coordinates from `uv_orient` and scales them to `w × h`.
#[inline]
pub(super) fn compute_tiled_local_uvs(uv_orient: u8, w: usize, h: usize) -> [[f32; 2]; 4] {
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

/// Maps local `(lx, ly, lz)` to `(slice, u, v)` for the given face direction.
#[inline]
pub(super) fn slice_uv_coords(
    dir: Direction,
    lx: usize,
    ly: usize,
    lz: usize,
) -> (usize, usize, usize) {
    match dir {
        Direction::East | Direction::West => (lx, lz, ly),
        Direction::Up | Direction::Down => (ly, lx, lz),
        Direction::South | Direction::North => (lz, lx, ly),
    }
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
fn match_baked_face_canonical_uvs(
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

/// Lazily allocated 6×16 slice accumulator for attribute-equivalence greedy meshing.
pub(crate) struct GreedyPlaneAccumulator {
    planes: Vec<Option<Box<[Option<GreedyCell>; SLICE_CELLS]>>>,
}

impl GreedyPlaneAccumulator {
    pub fn new() -> Self {
        Self {
            planes: vec![None; TOTAL_PLANES],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_insert_canonical(
        &mut self,
        dir: Direction,
        lx: usize,
        ly: usize,
        lz: usize,
        block_pos: IVec3,
        canon_uvs: [Vec2; 4],
        uv_rot: f32,
        tint_index: i16,
        ao_brightness: [f32; 4],
        shading: &ResolvedFaceShading<'_>,
        final_tint_data: [f32; 4],
        corner_tint_colors: [[f32; 4]; 4],
        collector: &mut FaceAttributesCollector,
    ) -> bool {
        if !ao_uniform(&ao_brightness) || !colors_uniform(&corner_tint_colors) {
            return false;
        }
        let Some(rect_info) = extract_rect_uv(&canon_uvs) else {
            return false;
        };

        let texture_idx = collector.intern_texture(&shading.texture_key);
        let key = GreedyMergeKey {
            texture_idx,
            chunk_id: shading.chunk_id,
            mat_slot: shading.mat_slot,
            tint_index,
            uv_orient: rect_info.uv_orient,
            uv_rect_bits: [
                f32_bits(rect_info.uv_rect[0]),
                f32_bits(rect_info.uv_rect[1]),
                f32_bits(rect_info.uv_rect[2]),
                f32_bits(rect_info.uv_rect[3]),
            ],
            uv_rot_bits: f32_bits(uv_rot),
            tint_data_bits: [
                f32_bits(final_tint_data[0]),
                f32_bits(final_tint_data[1]),
                f32_bits(final_tint_data[2]),
                f32_bits(final_tint_data[3]),
            ],
            tint_color_q: quantize_color_u16(corner_tint_colors[0]),
            avg_color_q: quantize_color_u16(shading.average_color),
            ao_bits: f32_bits(ao_brightness[0]),
            anim_timing_bits: [
                f32_bits(shading.anim_timing[0]),
                f32_bits(shading.anim_timing[1]),
                f32_bits(shading.anim_timing[2]),
            ],
            anim_frame_size_bits: [
                f32_bits(shading.anim_frame_size[0]),
                f32_bits(shading.anim_frame_size[1]),
                f32_bits(shading.anim_frame_size[2]),
            ],
        };

        let (slice, u, v) = slice_uv_coords(dir, lx, ly, lz);
        let plane_idx = dir.to_index() * SECTION_SIZE + slice;
        let plane = self.planes[plane_idx].get_or_insert_with(|| Box::new([None; SLICE_CELLS]));
        plane[v * SECTION_SIZE + u] = Some(GreedyCell {
            key,
            uv_rect: rect_info.uv_rect,
            orig_uvs: canon_uvs,
            tint_data: final_tint_data,
            tint_color: corner_tint_colors[0],
            average_color: shading.average_color,
            ao: ao_brightness[0],
            anim_timing: shading.anim_timing,
            anim_frame_size: shading.anim_frame_size,
            block_pos,
        });
        true
    }

    /// Attempts to enqueue a full cubic `BakedFace` for greedy merging.
    /// Returns `false` if the face cannot be merged and should be emitted immediately at 1×1.
    #[allow(clippy::too_many_arguments)]
    pub fn try_insert_baked(
        &mut self,
        dir: Direction,
        lx: usize,
        ly: usize,
        lz: usize,
        block_pos: IVec3,
        face: &BakedFace,
        ao_brightness: [f32; 4],
        shading: &ResolvedFaceShading<'_>,
        final_tint_data: [f32; 4],
        corner_tint_colors: [[f32; 4]; 4],
        collector: &mut FaceAttributesCollector,
    ) -> bool {
        let Some(canon_uvs) =
            match_baked_face_canonical_uvs(dir, face, shading.override_uvs.as_ref())
        else {
            return false;
        };
        self.try_insert_canonical(
            dir,
            lx,
            ly,
            lz,
            block_pos,
            canon_uvs,
            face.uv_rot,
            face.tint_index,
            ao_brightness,
            shading,
            final_tint_data,
            corner_tint_colors,
            collector,
        )
    }

    /// Attempts to enqueue a `UnitCube` face for greedy merging.
    #[allow(clippy::too_many_arguments)]
    pub fn try_insert_unit_cube(
        &mut self,
        dir: Direction,
        lx: usize,
        ly: usize,
        lz: usize,
        block_pos: IVec3,
        ao_brightness: [f32; 4],
        shading: &ResolvedFaceShading<'_>,
        final_tint_data: [f32; 4],
        corner_tint_colors: [[f32; 4]; 4],
        collector: &mut FaceAttributesCollector,
    ) -> bool {
        let canon_uvs = shading.override_uvs.unwrap_or([
            Vec2::new(0.0, 1.0),
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(1.0, 1.0),
        ]);
        self.try_insert_canonical(
            dir,
            lx,
            ly,
            lz,
            block_pos,
            canon_uvs,
            0.0,
            -1,
            ao_brightness,
            shading,
            final_tint_data,
            corner_tint_colors,
            collector,
        )
    }

    /// Sweeps all populated 16×16 slices, merges maximal rectangles of equivalent cells,
    /// and emits the resulting quads into `mesh` and `collector`.
    pub fn flush(
        mut self,
        mesh: &mut MeshData,
        collector: &mut FaceAttributesCollector,
        config: &MesherConfig,
        world_origin: Vec3,
        grid_pool: &mut Option<GridVertexPool>,
    ) {
        mesh.uv_layout = UvLayout::PerLoop;

        for dir in Direction::ALL {
            let dir_idx = dir.to_index();
            let norm = config.transform_direction(dir.normal());
            let n = [norm.x, norm.y, norm.z];

            for slice in 0..SECTION_SIZE {
                let Some(mut plane) = self.planes[dir_idx * SECTION_SIZE + slice].take() else {
                    continue;
                };

                for v0 in 0..SECTION_SIZE {
                    let mut u0 = 0;
                    while u0 < SECTION_SIZE {
                        let Some(anchor) = plane[v0 * SECTION_SIZE + u0] else {
                            u0 += 1;
                            continue;
                        };

                        // Expand width along +u
                        let mut w = 1;
                        while u0 + w < SECTION_SIZE {
                            match plane[v0 * SECTION_SIZE + (u0 + w)] {
                                Some(c) if c.key == anchor.key => w += 1,
                                _ => break,
                            }
                        }

                        // Expand height along +v
                        let mut h = 1;
                        'height: while v0 + h < SECTION_SIZE {
                            let row = (v0 + h) * SECTION_SIZE;
                            for du in 0..w {
                                match plane[row + (u0 + du)] {
                                    Some(c) if c.key == anchor.key => {}
                                    _ => break 'height,
                                }
                            }
                            h += 1;
                        }

                        // Consume merged rectangle
                        for dv in 0..h {
                            let row = (v0 + dv) * SECTION_SIZE;
                            for du in 0..w {
                                plane[row + (u0 + du)] = None;
                            }
                        }

                        emit_merged_quad(
                            mesh,
                            collector,
                            config,
                            world_origin,
                            grid_pool,
                            dir,
                            dir_idx,
                            n,
                            slice,
                            u0,
                            v0,
                            w,
                            h,
                            &anchor,
                        );

                        u0 += w;
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_merged_quad(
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
