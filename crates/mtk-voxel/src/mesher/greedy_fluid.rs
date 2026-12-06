//! Lossless attribute-equivalence 2D/1D greedy meshing for flat fluid faces.
//!
//! Merges coplanar fluid faces (water & lava) within a 16×16×16 section:
//! - **Top (`Direction::Up`)**: Flat surfaces where all 4 corners share the same height
//!   (e.g. calm ocean / Nether lava sea at `8/9` or submerged ceilings at `1.0`) and have
//!   axis-aligned sprite UV windows (still or cardinal-aligned flowing).
//! - **Bottom (`Direction::Down`)**: Always flat at `wy` with still sprite UVs.
//! - **Sides (`North / South / West / East`)**: Equal top-edge corners (`h_left == h_right`);
//!   full-height walls (`h == 1.0`, waterfalls / lavafalls) merge in 2D (up to 16×16), while
//!   partial-height flat edges (`h < 1.0`, e.g. `8/9` against glass) merge horizontally in 1D.
//!
//! Sloped / diagonal-flowing fluid faces are automatically bypassed and emitted at 1×1.

use glam::{IVec3, Vec2, Vec3};
use mtk_core::{Direction, MeshData, UvLayout};

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::greedy::{
    compute_tiled_local_uvs, extract_rect_uv, f32_bits, quantize_color_u16, slice_uv_coords,
};
use crate::types::MesherConfig;
use mtk_voxel_storage::SECTION_SIZE;

const SLICE_CELLS: usize = SECTION_SIZE * SECTION_SIZE;
const TOTAL_PLANES: usize = 6 * SECTION_SIZE;

/// Bit-exact merge equivalence key for a single flat fluid face cell.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FluidGreedyKey {
    texture_idx: i32,
    chunk_id: i32,
    mat_slot: u16,
    tint_index: i16,
    height_bits: u32,
    uv_orient: u8,
    uv_rect_bits: [u32; 4],
    tint_data_bits: [u32; 4],
    tint_color_q: [u16; 4],
    vertex_color_q: [u16; 4],
    anim_timing_bits: [u32; 3],
    anim_frame_size_bits: [u32; 3],
}

#[derive(Clone, Copy)]
struct FluidGreedyCell {
    key: FluidGreedyKey,
    top_height: f32,
    uv_rect: [f32; 4],
    orig_uvs: [Vec2; 4],
    tint_data: [f32; 4],
    tint_color: [f32; 4],
    vertex_color: [f32; 4],
    anim_timing: [f32; 3],
    anim_frame_size: [f32; 3],
    block_pos: IVec3,
}

/// Returns the 4 local float corners in section space `[0..=16]` matching the exact winding
/// order of `emit_fluid_geometry` and `UNIT_CUBE_CORNERS[dir]`.
#[inline]
fn merged_fluid_corners(
    dir: Direction,
    slice: usize,
    u0: usize,
    v0: usize,
    w: usize,
    h: usize,
    top_height: f32,
) -> [[f32; 3]; 4] {
    let s = slice as f32;
    let uf0 = u0 as f32;
    let uf1 = (u0 + w) as f32;
    let vf0 = v0 as f32;
    let vf1 = (v0 + h) as f32;

    match dir {
        Direction::Up => {
            let y = s + top_height;
            [[uf0, y, vf0], [uf0, y, vf1], [uf1, y, vf1], [uf1, y, vf0]]
        }
        Direction::Down => [[uf0, s, vf1], [uf0, s, vf0], [uf1, s, vf0], [uf1, s, vf1]],
        Direction::North => {
            let y_top = if h == 1 { vf0 + top_height } else { vf1 };
            [
                [uf1, y_top, s],
                [uf1, vf0, s],
                [uf0, vf0, s],
                [uf0, y_top, s],
            ]
        }
        Direction::South => {
            let y_top = if h == 1 { vf0 + top_height } else { vf1 };
            let z = s + 1.0;
            [
                [uf0, y_top, z],
                [uf0, vf0, z],
                [uf1, vf0, z],
                [uf1, y_top, z],
            ]
        }
        Direction::West => {
            let y_top = if h == 1 { vf0 + top_height } else { vf1 };
            [
                [s, y_top, uf0],
                [s, vf0, uf0],
                [s, vf0, uf1],
                [s, y_top, uf1],
            ]
        }
        Direction::East => {
            let y_top = if h == 1 { vf0 + top_height } else { vf1 };
            let x = s + 1.0;
            [
                [x, y_top, uf1],
                [x, vf0, uf1],
                [x, vf0, uf0],
                [x, y_top, uf0],
            ]
        }
    }
}

/// Lazily allocated 6×16 slice accumulator for lossless fluid greedy meshing.
pub(crate) struct FluidGreedyAccumulator {
    planes: Vec<Option<Box<[Option<FluidGreedyCell>; SLICE_CELLS]>>>,
}

impl FluidGreedyAccumulator {
    pub fn new() -> Self {
        Self {
            planes: vec![None; TOTAL_PLANES],
        }
    }

    /// Attempts to enqueue a flat fluid face for greedy merging.
    /// Returns `false` if the UV window is not an axis-aligned rectangle (e.g. diagonal flow)
    /// and should be emitted immediately at 1×1.
    #[allow(clippy::too_many_arguments)]
    pub fn try_insert(
        &mut self,
        dir: Direction,
        lx: usize,
        ly: usize,
        lz: usize,
        block_pos: IVec3,
        top_height: f32,
        uvs: [[f32; 2]; 4],
        source_key: &str,
        chunk_id: i32,
        mat_slot: u16,
        tint_index: i16,
        tint_data: [f32; 4],
        tint_color: [f32; 4],
        vertex_color: [f32; 4],
        anim_timing: [f32; 3],
        anim_frame_size: [f32; 3],
        collector: &mut FaceAttributesCollector,
    ) -> bool {
        let canon_uvs = [
            Vec2::new(uvs[0][0], uvs[0][1]),
            Vec2::new(uvs[1][0], uvs[1][1]),
            Vec2::new(uvs[2][0], uvs[2][1]),
            Vec2::new(uvs[3][0], uvs[3][1]),
        ];
        let Some(rect_info) = extract_rect_uv(&canon_uvs) else {
            return false;
        };

        // Quantize height to 1e-4 to avoid floating-point noise splitting coplanar flat surfaces.
        let quantized_height = (top_height * 10_000.0).round() / 10_000.0;
        let texture_idx = collector.intern_texture(source_key);

        let key = FluidGreedyKey {
            texture_idx,
            chunk_id,
            mat_slot,
            tint_index,
            height_bits: f32_bits(quantized_height),
            uv_orient: rect_info.uv_orient,
            uv_rect_bits: [
                f32_bits(rect_info.uv_rect[0]),
                f32_bits(rect_info.uv_rect[1]),
                f32_bits(rect_info.uv_rect[2]),
                f32_bits(rect_info.uv_rect[3]),
            ],
            tint_data_bits: [
                f32_bits(tint_data[0]),
                f32_bits(tint_data[1]),
                f32_bits(tint_data[2]),
                f32_bits(tint_data[3]),
            ],
            tint_color_q: quantize_color_u16(tint_color),
            vertex_color_q: quantize_color_u16(vertex_color),
            anim_timing_bits: [
                f32_bits(anim_timing[0]),
                f32_bits(anim_timing[1]),
                f32_bits(anim_timing[2]),
            ],
            anim_frame_size_bits: [
                f32_bits(anim_frame_size[0]),
                f32_bits(anim_frame_size[1]),
                f32_bits(anim_frame_size[2]),
            ],
        };

        let (slice, u, v) = slice_uv_coords(dir, lx, ly, lz);
        let plane_idx = dir.to_index() * SECTION_SIZE + slice;
        let plane = self.planes[plane_idx].get_or_insert_with(|| Box::new([None; SLICE_CELLS]));
        plane[v * SECTION_SIZE + u] = Some(FluidGreedyCell {
            key,
            top_height,
            uv_rect: rect_info.uv_rect,
            orig_uvs: canon_uvs,
            tint_data,
            tint_color,
            vertex_color,
            anim_timing,
            anim_frame_size,
            block_pos,
        });
        true
    }

    /// Sweeps all populated 16×16 fluid slices, merges maximal rectangles of equivalent cells,
    /// and emits the resulting quads into `mesh` and `collector`.
    pub fn flush(
        mut self,
        mesh: &mut MeshData,
        collector: &mut FaceAttributesCollector,
        config: &MesherConfig,
        world_origin: Vec3,
    ) {
        mesh.uv_layout = UvLayout::PerLoop;

        for dir in Direction::ALL {
            let dir_idx = dir.to_index();
            let norm = config.transform_direction(dir.normal());
            let n = [norm.x, norm.y, norm.z];
            let is_side = !matches!(dir, Direction::Up | Direction::Down);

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

                        // Side faces with partial height (< 1.0) only merge horizontally so we
                        // never bridge across the vertical gap between `v0 + top_height` and `v0 + 1`.
                        let allow_v_expand = !is_side || (anchor.top_height - 1.0).abs() <= 1e-4;

                        let mut h = 1;
                        if allow_v_expand {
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
                        }

                        for dv in 0..h {
                            let row = (v0 + dv) * SECTION_SIZE;
                            for du in 0..w {
                                plane[row + (u0 + du)] = None;
                            }
                        }

                        emit_merged_fluid_quad(
                            mesh,
                            collector,
                            config,
                            world_origin,
                            dir,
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
fn emit_merged_fluid_quad(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    config: &MesherConfig,
    world_origin: Vec3,
    dir: Direction,
    normal: [f32; 3],
    slice: usize,
    u0: usize,
    v0: usize,
    w: usize,
    h: usize,
    anchor: &FluidGreedyCell,
) {
    let corners = merged_fluid_corners(dir, slice, u0, v0, w, h, anchor.top_height);
    let base_idx = mesh.positions.len() as u32;
    for c in corners {
        let world_pos = world_origin + Vec3::new(c[0], c[1], c[2]);
        let p = config.transform_position(world_pos);
        mesh.positions.push([p.x, p.y, p.z]);
        mesh.normals.push(normal);
    }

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

    mesh.quad_indices
        .get_or_insert_with(Vec::new)
        .extend_from_slice(&[base_idx, base_idx + 1, base_idx + 2, base_idx + 3]);

    mesh.indices.extend_from_slice(&[
        base_idx,
        base_idx + 1,
        base_idx + 2,
        base_idx,
        base_idx + 2,
        base_idx + 3,
    ]);

    mesh.face_materials.push(anchor.key.mat_slot);
    mesh.face_tint_indices.push(anchor.key.tint_index);
    mesh.colors
        .get_or_insert_with(Vec::new)
        .extend_from_slice(&[anchor.vertex_color; 4]);

    collector.ao_values.extend_from_slice(&[1.0, 1.0, 1.0, 1.0]);
    collector.push_face_interned(
        anchor.key.texture_idx,
        anchor.key.chunk_id,
        uv_transform,
        anchor.tint_data,
        [anchor.tint_color; 4],
        anchor.block_pos,
        anchor.anim_timing,
        anchor.anim_frame_size,
    );
}
