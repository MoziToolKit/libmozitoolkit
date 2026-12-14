//! Distant Horizons / Horizon-inspired fast 6-face simplified cube greedy mesher
//! for LOD 1 (`1x1x1` blocks) and LOD 2 (`2x2x2` downsampled macro-voxels).
//!
//! Key performance properties:
//! - Zero `SectionStorage::clone()` and zero `BakedModel` geometry traversal.
//! - Uses `.mtkcache` prebaked `average_color` + biome tints via [`LodPaletteResolver`].
//! - Emits `+Y` top faces as a contiguous index prefix (`*_top_index_count`) so Top-Down Ortho
//!   draws ONLY top faces with zero wasted vertex shader invocations on side/bottom geometry.
//! - Preserves full 3D underground/Nether geometry so GPU Y-Clip ceiling cut works identically
//!   across LOD 0, LOD 1, and LOD 2.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::IVec3;
use mtk_core::constants::voxel::block_index;
use mtk_voxel_storage::SectionStorage;
use rustc_hash::FxHashMap;

use crate::lod_palette::{BiomeLodColors, LodBlockInfo, LodBlockKind, LodPaletteResolver};

/// Distance-driven tile Level of Detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LodLevel {
    /// Full `BakedModelDatabase` models + Albedo/Overlay atlas textures + AO.
    Near = 0,
    /// `1x1x1` 6-face simplified cubes with `.mtkcache` `average_color`, 2D greedy-meshed.
    Mid = 1,
    /// `2x2x2` downsampled 6-face cubes with `.mtkcache` `average_color`, 2D greedy-meshed.
    Far = 2,
    /// `4x4x4` downsampled macro-voxels with `.mtkcache` `average_color` for massive viewport horizons.
    UltraFar = 3,
}

/// Compact 20-byte vertex for textureless flat-color LOD rendering (3.6x smaller than `VoxelVertex`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct LodVertex {
    pub position: [f32; 3],
    /// Face direction index: `0=+X, 1=-X, 2=+Y, 3=-Y, 4=+Z, 5=-Z`.
    pub normal_dir: u32,
    /// Packed sRGB `RGBA8` (`0xAABBGGRR`), decoded to linear in WGSL.
    pub color_rgba: u32,
}

impl LodVertex {
    const ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Uint32,
        2 => Uint32,
    ];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRS,
        }
    }
}

/// CPU-side meshed LOD tile buffers ready for single-call GPU upload.
#[derive(Debug, Default)]
pub struct LodMeshData {
    pub opaque_vertices: Vec<LodVertex>,
    pub opaque_indices: Vec<u32>,
    /// Number of leading indices in `opaque_indices` belonging to `+Y` top-facing quads.
    pub opaque_top_index_count: u32,
    pub translucent_vertices: Vec<LodVertex>,
    pub translucent_indices: Vec<u32>,
    /// Number of leading indices in `translucent_indices` belonging to `+Y` top-facing quads.
    pub translucent_top_index_count: u32,
}

/// Direction encoding matching `lod.wgsl`.
const DIR_POS_X: u32 = 0;
const DIR_NEG_X: u32 = 1;
const DIR_POS_Y: u32 = 2;
const DIR_NEG_Y: u32 = 3;
const DIR_POS_Z: u32 = 4;
const DIR_NEG_Z: u32 = 5;

#[derive(Clone, Copy, Default)]
struct Cell {
    kind: u8, // LodBlockKind as u8
    top_col: u32,
    side_col: u32,
    bot_col: u32,
}

impl Cell {
    #[inline]
    fn is_air(self) -> bool {
        self.kind == LodBlockKind::Air as u8
    }

    #[inline]
    fn is_translucent(self) -> bool {
        self.kind == LodBlockKind::Translucent as u8
    }

    #[inline]
    fn face_color(self, dir: u32) -> u32 {
        match dir {
            DIR_POS_Y => self.top_col,
            DIR_NEG_Y => self.bot_col,
            _ => self.side_col,
        }
    }
}

/// Meshes all sections in `target_coords` into a single [`LodMeshData`] at `lod` (`Mid` or `Far`).
///
/// `section_lookup` must contain `target_coords` plus any loaded 1-section neighbors (zero copy).
pub fn mesh_tile_lod(
    target_coords: &[IVec3],
    section_lookup: &FxHashMap<IVec3, Arc<SectionStorage>>,
    resolver: &LodPaletteResolver,
    lod: LodLevel,
) -> LodMeshData {
    let mut out = LodMeshData::default();
    if target_coords.is_empty() {
        return out;
    }

    match lod {
        LodLevel::UltraFar => {
            mesh_tile_lod_grid::<4>(&mut out, target_coords, section_lookup, resolver, 4.0);
        }
        LodLevel::Far => {
            mesh_tile_lod_grid::<8>(&mut out, target_coords, section_lookup, resolver, 2.0);
        }
        LodLevel::Mid | LodLevel::Near => {
            mesh_tile_lod_grid::<16>(&mut out, target_coords, section_lookup, resolver, 1.0);
        }
    }
    out
}

/// Builds a single-slice `+Y` horizontal cross-section cap at world height `clip_y` for the
/// `2x2` chunk tile `(tx, tz)` using prebaked `.mtkcache` `average_color` + biome tints.
///
/// Placed `0.004` blocks below `(clip_y + 1).0` so GPU depth testing automatically preserves
/// already-exposed textured `+Y` surfaces at `clip_y` while solidly sealing every cut-open
/// underground block (stone, deepslate, ores, walls, lava) across all LOD tiers.
pub fn mesh_tile_clip_cap(
    tx: i32,
    tz: i32,
    clip_y: i32,
    tile_chunks: &[Option<Arc<Vec<Arc<SectionStorage>>>>; 4],
    resolver: &LodPaletteResolver,
) -> LodMeshData {
    let mut out = LodMeshData::default();
    let sec_y = clip_y.div_euclid(16);
    let ly = clip_y.rem_euclid(16) as usize;
    let above_y = clip_y + 1;
    let above_sec_y = above_y.div_euclid(16);
    let above_ly = above_y.rem_euclid(16) as usize;

    let base_cx = tx * 2;
    let base_cz = tz * 2;
    // With `slice = 0, scale = 1.0`, `emit_lod_quad(DIR_POS_Y)` places faces at `origin[1] + 1.0`.
    let cap_origin_y = (clip_y as f32) - 0.004;

    let mut mask_opaque = [0u32; 256];
    let mut mask_trans = [0u32; 256];
    let default_b = BiomeLodColors::default();

    for dz in 0..2 {
        for dx in 0..2 {
            let slot = (dz * 2 + dx) as usize;
            let Some(secs) = tile_chunks[slot].as_deref() else {
                continue;
            };
            let Some(sec) = secs.iter().find(|s| s.coord.y == sec_y) else {
                continue;
            };
            if sec.non_air_count == 0 {
                continue;
            }

            let pal_info: Vec<LodBlockInfo> = sec
                .palette
                .iter()
                .map(|s| resolver.resolve_block(s))
                .collect();
            let has_any_trans = pal_info
                .iter()
                .any(|info| info.kind == LodBlockKind::Translucent);

            // Only fetch the neighbor section above if translucent blocks exist (to avoid double-blending exposed water).
            let above_sec = if has_any_trans {
                if above_sec_y == sec_y {
                    Some(sec.as_ref())
                } else {
                    secs.iter()
                        .find(|s| s.coord.y == above_sec_y)
                        .map(Arc::as_ref)
                }
            } else {
                None
            };
            let above_pal_kinds: Vec<u8> = if let Some(asec) = above_sec {
                if above_sec_y == sec_y {
                    pal_info.iter().map(|i| i.kind as u8).collect()
                } else {
                    asec.palette
                        .iter()
                        .map(|s| resolver.resolve_block(s).kind as u8)
                        .collect()
                }
            } else {
                Vec::new()
            };

            let (uniform_biome, biome_lut): (Option<BiomeLodColors>, Vec<BiomeLodColors>) =
                match sec.biomes.as_ref() {
                    Some(sb) if sb.palette.len() == 1 => {
                        (Some(resolver.resolve_biome(&sb.palette[0])), Vec::new())
                    }
                    Some(sb) if !sb.palette.is_empty() => (
                        None,
                        sb.palette
                            .iter()
                            .map(|b| resolver.resolve_biome(b))
                            .collect(),
                    ),
                    _ => (Some(default_b), Vec::new()),
                };

            let prebaked_top: Option<Vec<u32>> = uniform_biome.map(|bcols| {
                pal_info
                    .iter()
                    .map(|&info| {
                        if info.is_air() {
                            0
                        } else {
                            info.packed_color_for_face(0, &bcols)
                        }
                    })
                    .collect()
            });

            mask_opaque.fill(0);
            mask_trans.fill(0);
            let mut has_o = false;
            let mut has_t = false;
            let sb = sec.biomes.as_ref();

            for lz in 0..16 {
                for lx in 0..16 {
                    let p = sec.voxels[block_index(lx, ly, lz)] as usize;
                    if p == 0 || p >= pal_info.len() {
                        continue;
                    }
                    let info = pal_info[p];
                    if info.is_air() {
                        continue;
                    }

                    let col = if let Some(ref cols) = prebaked_top {
                        cols[p]
                    } else {
                        let bcols = sample_section_biome(sb, &biome_lut, &default_b, lx, ly, lz);
                        info.packed_color_for_face(0, bcols)
                    };

                    if info.kind == LodBlockKind::Translucent {
                        // Only cap translucent blocks whose +Y face was occluded from above.
                        let above_kind = above_sec
                            .map(|asec| {
                                let ap = asec.voxels[block_index(lx, above_ly, lz)] as usize;
                                above_pal_kinds.get(ap).copied().unwrap_or(0)
                            })
                            .unwrap_or(0);
                        if !should_emit_face(info.kind as u8, above_kind) {
                            mask_trans[lz * 16 + lx] = col;
                            has_t = true;
                        }
                    } else {
                        mask_opaque[lz * 16 + lx] = col;
                        has_o = true;
                    }
                }
            }

            let origin = [
                ((base_cx + dx) * 16) as f32,
                cap_origin_y,
                ((base_cz + dz) * 16) as f32,
            ];
            if has_o {
                greedy_emit_slice::<16>(
                    &mut mask_opaque,
                    DIR_POS_Y,
                    0,
                    origin,
                    1.0,
                    &mut out.opaque_vertices,
                    &mut out.opaque_indices,
                );
            }
            if has_t {
                greedy_emit_slice::<16>(
                    &mut mask_trans,
                    DIR_POS_Y,
                    0,
                    origin,
                    1.0,
                    &mut out.translucent_vertices,
                    &mut out.translucent_indices,
                );
            }
        }
    }

    out.opaque_top_index_count = out.opaque_indices.len() as u32;
    out.translucent_top_index_count = out.translucent_indices.len() as u32;
    out
}

/// Generic `N x N x N` (`N = 16` for LOD 1, `N = 8` for LOD 2) 6-face greedy mesher.
///
/// Emits `+Y` faces first across all sections, records `*_top_index_count`, then emits the
/// remaining 5 directions (`-Y`, `+X`, `-X`, `+Z`, `-Z`) so Top-Down Ortho skips them completely.
fn mesh_tile_lod_grid<const N: usize>(
    out: &mut LodMeshData,
    target_coords: &[IVec3],
    section_lookup: &FxHashMap<IVec3, Arc<SectionStorage>>,
    resolver: &LodPaletteResolver,
    scale: f32,
) {
    // Build compact resolved grids for each non-empty target section once.
    let mut grids: Vec<(IVec3, Vec<Cell>)> = Vec::with_capacity(target_coords.len());
    let mut neighbor_solid: FxHashMap<IVec3, Vec<u8>> = FxHashMap::default();

    for &coord in target_coords {
        let Some(sec) = section_lookup.get(&coord) else {
            continue;
        };
        if sec.non_air_count == 0 {
            continue;
        }
        let grid = build_section_grid::<N>(sec, resolver);
        grids.push((coord, grid));
    }
    if grids.is_empty() {
        return;
    }

    // Build fast index map from coord -> grids index for target sections.
    let mut grid_index: FxHashMap<IVec3, usize> = FxHashMap::default();
    for (idx, (coord, _)) in grids.iter().enumerate() {
        grid_index.insert(*coord, idx);
    }

    // Helper closure to fetch neighbor kind grid (either already in `grids` or lazily classified).
    let mut get_neighbor_kind = |nc: IVec3, lx: usize, ly: usize, lz: usize| -> u8 {
        if let Some(&idx) = grid_index.get(&nc) {
            return grids[idx].1[cell_idx::<N>(lx, ly, lz)].kind;
        }
        let kinds = neighbor_solid.entry(nc).or_insert_with(|| {
            if let Some(sec) = section_lookup.get(&nc) {
                build_section_kinds::<N>(sec, resolver)
            } else {
                Vec::new()
            }
        });
        if kinds.is_empty() {
            0
        } else {
            kinds[cell_idx::<N>(lx, ly, lz)]
        }
    };

    // Pass A: `+Y` top faces FIRST so they form a contiguous index prefix for Top-Down Ortho!
    let mut mask_opaque = vec![0u32; N * N];
    let mut mask_trans = vec![0u32; N * N];

    for (idx, &(coord, _)) in grids.iter().enumerate() {
        let origin = [
            (coord.x * 16) as f32,
            (coord.y * 16) as f32,
            (coord.z * 16) as f32,
        ];
        let above_coord = coord + IVec3::Y;

        for y in 0..N {
            mask_opaque.fill(0);
            mask_trans.fill(0);
            let mut has_o = false;
            let mut has_t = false;

            for z in 0..N {
                for x in 0..N {
                    let cell = grids[idx].1[cell_idx::<N>(x, y, z)];
                    if cell.is_air() {
                        continue;
                    }
                    let n_kind = if y + 1 < N {
                        grids[idx].1[cell_idx::<N>(x, y + 1, z)].kind
                    } else {
                        get_neighbor_kind(above_coord, x, 0, z)
                    };
                    if should_emit_face(cell.kind, n_kind) {
                        let col = cell.face_color(DIR_POS_Y);
                        if cell.is_translucent() {
                            mask_trans[z * N + x] = col;
                            has_t = true;
                        } else {
                            mask_opaque[z * N + x] = col;
                            has_o = true;
                        }
                    }
                }
            }

            if has_o {
                greedy_emit_slice::<N>(
                    &mut mask_opaque,
                    DIR_POS_Y,
                    y,
                    origin,
                    scale,
                    &mut out.opaque_vertices,
                    &mut out.opaque_indices,
                );
            }
            if has_t {
                greedy_emit_slice::<N>(
                    &mut mask_trans,
                    DIR_POS_Y,
                    y,
                    origin,
                    scale,
                    &mut out.translucent_vertices,
                    &mut out.translucent_indices,
                );
            }
        }
    }

    out.opaque_top_index_count = out.opaque_indices.len() as u32;
    out.translucent_top_index_count = out.translucent_indices.len() as u32;

    // Pass B: Remaining 5 directions (`-Y`, `+X`, `-X`, `+Z`, `-Z`) for 3D perspective views.
    for (idx, &(coord, _)) in grids.iter().enumerate() {
        let origin = [
            (coord.x * 16) as f32,
            (coord.y * 16) as f32,
            (coord.z * 16) as f32,
        ];

        for &dir in &[DIR_NEG_Y, DIR_POS_X, DIR_NEG_X, DIR_POS_Z, DIR_NEG_Z] {
            let n_offset = dir_ivec(dir);
            let n_coord = coord + n_offset;

            for slice in 0..N {
                mask_opaque.fill(0);
                mask_trans.fill(0);
                let mut has_o = false;
                let mut has_t = false;

                for v in 0..N {
                    for u in 0..N {
                        let (x, y, z) = slice_uv_to_xyz(dir, slice, u, v);
                        let cell = grids[idx].1[cell_idx::<N>(x, y, z)];
                        if cell.is_air() {
                            continue;
                        }
                        let nx = x as i32 + n_offset.x;
                        let ny = y as i32 + n_offset.y;
                        let nz = z as i32 + n_offset.z;
                        let n_kind = if (0..N as i32).contains(&nx)
                            && (0..N as i32).contains(&ny)
                            && (0..N as i32).contains(&nz)
                        {
                            grids[idx].1[cell_idx::<N>(nx as usize, ny as usize, nz as usize)].kind
                        } else {
                            let wx = nx.rem_euclid(N as i32) as usize;
                            let wy = ny.rem_euclid(N as i32) as usize;
                            let wz = nz.rem_euclid(N as i32) as usize;
                            get_neighbor_kind(n_coord, wx, wy, wz)
                        };

                        if should_emit_face(cell.kind, n_kind) {
                            let col = cell.face_color(dir);
                            if cell.is_translucent() {
                                mask_trans[v * N + u] = col;
                                has_t = true;
                            } else {
                                mask_opaque[v * N + u] = col;
                                has_o = true;
                            }
                        }
                    }
                }

                if has_o {
                    greedy_emit_slice::<N>(
                        &mut mask_opaque,
                        dir,
                        slice,
                        origin,
                        scale,
                        &mut out.opaque_vertices,
                        &mut out.opaque_indices,
                    );
                }
                if has_t {
                    greedy_emit_slice::<N>(
                        &mut mask_trans,
                        dir,
                        slice,
                        origin,
                        scale,
                        &mut out.translucent_vertices,
                        &mut out.translucent_indices,
                    );
                }
            }
        }
    }
}

#[inline]
fn should_emit_face(self_kind: u8, neighbor_kind: u8) -> bool {
    if self_kind == LodBlockKind::Air as u8 {
        return false;
    }
    if neighbor_kind == LodBlockKind::Opaque as u8 {
        return false;
    }
    if self_kind == LodBlockKind::Translucent as u8
        && neighbor_kind == LodBlockKind::Translucent as u8
    {
        return false;
    }
    true
}

#[inline]
fn cell_idx<const N: usize>(x: usize, y: usize, z: usize) -> usize {
    (y * N + z) * N + x
}

#[inline]
fn dir_ivec(dir: u32) -> IVec3 {
    match dir {
        DIR_POS_X => IVec3::X,
        DIR_NEG_X => IVec3::NEG_X,
        DIR_POS_Y => IVec3::Y,
        DIR_NEG_Y => IVec3::NEG_Y,
        DIR_POS_Z => IVec3::Z,
        _ => IVec3::NEG_Z,
    }
}

#[inline]
fn slice_uv_to_xyz(dir: u32, slice: usize, u: usize, v: usize) -> (usize, usize, usize) {
    match dir {
        DIR_POS_Y | DIR_NEG_Y => (u, slice, v),
        DIR_POS_X | DIR_NEG_X => (slice, v, u),
        _ => (u, v, slice),
    }
}

/// Builds a resolved `N x N x N` cell grid for one `16x16x16` section.
fn build_section_grid<const N: usize>(
    sec: &SectionStorage,
    resolver: &LodPaletteResolver,
) -> Vec<Cell> {
    let pal_info: Vec<LodBlockInfo> = sec
        .palette
        .iter()
        .map(|s| resolver.resolve_block(s))
        .collect();

    // Resolve section biome palette once (typically 1-4 biomes per section).
    let (uniform_biome, biome_lut): (Option<BiomeLodColors>, Vec<BiomeLodColors>) =
        match sec.biomes.as_ref() {
            Some(sb) if sb.palette.len() == 1 => {
                (Some(resolver.resolve_biome(&sb.palette[0])), Vec::new())
            }
            Some(sb) if !sb.palette.is_empty() => (
                None,
                sb.palette
                    .iter()
                    .map(|b| resolver.resolve_biome(b))
                    .collect(),
            ),
            _ => (Some(BiomeLodColors::default()), Vec::new()),
        };

    // Fast path: single-biome section pre-bakes palette directly to Cell!
    let prebaked_cells: Option<Vec<Cell>> = uniform_biome.map(|bcols| {
        pal_info
            .iter()
            .map(|&info| make_cell(info, &bcols))
            .collect()
    });

    let mut grid = vec![Cell::default(); N * N * N];
    let step = 16 / N;

    if step == 1 {
        // LOD 1: direct 1:1 16x16x16 fill.
        if let Some(ref cells) = prebaked_cells {
            for lx in 0..16 {
                for ly in 0..16 {
                    for lz in 0..16 {
                        let p = sec.voxels[block_index(lx, ly, lz)] as usize;
                        if p != 0 && p < cells.len() {
                            grid[cell_idx::<N>(lx, ly, lz)] = cells[p];
                        }
                    }
                }
            }
        } else {
            let sb = sec.biomes.as_ref();
            let default_b = BiomeLodColors::default();
            for lx in 0..16 {
                for ly in 0..16 {
                    for lz in 0..16 {
                        let p = sec.voxels[block_index(lx, ly, lz)] as usize;
                        if p == 0 || p >= pal_info.len() {
                            continue;
                        }
                        let info = pal_info[p];
                        if info.is_air() {
                            continue;
                        }
                        let bcols = sample_section_biome(sb, &biome_lut, &default_b, lx, ly, lz);
                        grid[cell_idx::<N>(lx, ly, lz)] = make_cell(info, bcols);
                    }
                }
            }
        }
    } else {
        // LOD 2: 2x2x2 downsampling; prioritize upper Y & opaque > cutout > translucent
        // so grass surfaces and rooftops stay crisp instead of turning into underground dirt.
        let sb = sec.biomes.as_ref();
        let default_b = BiomeLodColors::default();

        for gy in 0..N {
            let y0 = gy * step;
            for gz in 0..N {
                let z0 = gz * step;
                for gx in 0..N {
                    let x0 = gx * step;
                    let mut best: Option<(u8, Cell)> = None;

                    // Scan top sub-layer first so grass tops win over dirt below them.
                    for dy in (0..step).rev() {
                        let ly = y0 + dy;
                        for dz in 0..step {
                            let lz = z0 + dz;
                            for dx in 0..step {
                                let lx = x0 + dx;
                                let p = sec.voxels[block_index(lx, ly, lz)] as usize;
                                if p == 0 || p >= pal_info.len() {
                                    continue;
                                }
                                let info = pal_info[p];
                                if info.is_air() {
                                    continue;
                                }
                                let prio = match info.kind {
                                    LodBlockKind::Opaque => 3 + (dy as u8 * 4),
                                    LodBlockKind::Cutout => 2 + (dy as u8 * 4),
                                    LodBlockKind::Translucent => 1 + (dy as u8 * 4),
                                    LodBlockKind::Air => 0,
                                };
                                if best.is_none_or(|(bp, _)| prio > bp) {
                                    let cell = if let Some(ref cells) = prebaked_cells {
                                        cells[p]
                                    } else {
                                        let bcols = sample_section_biome(
                                            sb, &biome_lut, &default_b, lx, ly, lz,
                                        );
                                        make_cell(info, bcols)
                                    };
                                    best = Some((prio, cell));
                                }
                            }
                        }
                    }

                    if let Some((_, cell)) = best {
                        grid[cell_idx::<N>(gx, gy, gz)] = cell;
                    }
                }
            }
        }
    }

    grid
}

/// Fast kind-only extraction for neighbor section boundary culling (skips biome & color math).
fn build_section_kinds<const N: usize>(
    sec: &SectionStorage,
    resolver: &LodPaletteResolver,
) -> Vec<u8> {
    if sec.non_air_count == 0 {
        return Vec::new();
    }
    let pal_kind: Vec<u8> = sec
        .palette
        .iter()
        .map(|s| resolver.resolve_block(s).kind as u8)
        .collect();
    let mut kinds = vec![0u8; N * N * N];
    let step = 16 / N;

    if step == 1 {
        for lx in 0..16 {
            for ly in 0..16 {
                for lz in 0..16 {
                    let p = sec.voxels[block_index(lx, ly, lz)] as usize;
                    if p != 0 && p < pal_kind.len() {
                        kinds[cell_idx::<N>(lx, ly, lz)] = pal_kind[p];
                    }
                }
            }
        }
    } else {
        for gy in 0..N {
            let y0 = gy * step;
            for gz in 0..N {
                let z0 = gz * step;
                for gx in 0..N {
                    let x0 = gx * step;
                    // Must mirror `build_section_grid`'s exact priority (upper `dy` first,
                    // then `Opaque > Cutout > Translucent`) so neighbor chunk boundary culling
                    // matches the rendered macro-voxel kind 1:1.
                    let mut best_prio = 0u8;
                    let mut best_kind = 0u8;
                    for dy in (0..step).rev() {
                        let ly = y0 + dy;
                        for dz in 0..step {
                            let lz = z0 + dz;
                            for dx in 0..step {
                                let p = sec.voxels[block_index(x0 + dx, ly, lz)] as usize;
                                if p != 0 && p < pal_kind.len() {
                                    let k = pal_kind[p];
                                    let prio = if k == LodBlockKind::Opaque as u8 {
                                        3 + (dy as u8 * 4)
                                    } else if k == LodBlockKind::Cutout as u8 {
                                        2 + (dy as u8 * 4)
                                    } else if k == LodBlockKind::Translucent as u8 {
                                        1 + (dy as u8 * 4)
                                    } else {
                                        0
                                    };
                                    if prio > best_prio {
                                        best_prio = prio;
                                        best_kind = k;
                                    }
                                }
                            }
                        }
                    }
                    kinds[cell_idx::<N>(gx, gy, gz)] = best_kind;
                }
            }
        }
    }

    kinds
}

#[inline]
fn make_cell(info: LodBlockInfo, bcols: &BiomeLodColors) -> Cell {
    if info.is_air() {
        return Cell::default();
    }
    Cell {
        kind: info.kind as u8,
        top_col: info.packed_color_for_face(0, bcols),
        side_col: info.packed_color_for_face(1, bcols),
        bot_col: info.packed_color_for_face(2, bcols),
    }
}

#[inline]
fn sample_section_biome<'a>(
    sb: Option<&mtk_voxel_storage::SectionBiomes>,
    lut: &'a [BiomeLodColors],
    fallback: &'a BiomeLodColors,
    lx: usize,
    ly: usize,
    lz: usize,
) -> &'a BiomeLodColors {
    let Some(sb) = sb else {
        return fallback;
    };
    if lut.is_empty() {
        return fallback;
    }
    if sb.indices.is_empty() {
        return &lut[0];
    }
    let idx = (((ly >> 2) & 3) << 4) | (((lz >> 2) & 3) << 2) | ((lx >> 2) & 3);
    let pal_idx = sb.indices.get(idx).copied().unwrap_or(0) as usize;
    lut.get(pal_idx).unwrap_or(&lut[0])
}

/// 2D greedy rectangle merge on an `N x N` slice mask, emitting CCW outward-facing quads.
fn greedy_emit_slice<const N: usize>(
    mask: &mut [u32],
    dir: u32,
    slice: usize,
    origin: [f32; 3],
    scale: f32,
    verts: &mut Vec<LodVertex>,
    indices: &mut Vec<u32>,
) {
    for v in 0..N {
        let mut u = 0;
        while u < N {
            let col = mask[v * N + u];
            if col == 0 {
                u += 1;
                continue;
            }
            let mut w = 1;
            while u + w < N && mask[v * N + (u + w)] == col {
                w += 1;
            }
            let mut h = 1;
            'grow_h: while v + h < N {
                let row = (v + h) * N;
                for du in 0..w {
                    if mask[row + u + du] != col {
                        break 'grow_h;
                    }
                }
                h += 1;
            }

            // Clear merged rectangle from mask.
            for dv in 0..h {
                let row = (v + dv) * N;
                for du in 0..w {
                    mask[row + u + du] = 0;
                }
            }

            emit_lod_quad(dir, slice, u, v, w, h, origin, scale, col, verts, indices);
            u += w;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_lod_quad(
    dir: u32,
    slice: usize,
    u: usize,
    v: usize,
    w: usize,
    h: usize,
    origin: [f32; 3],
    scale: f32,
    color_rgba: u32,
    verts: &mut Vec<LodVertex>,
    indices: &mut Vec<u32>,
) {
    let ox = origin[0];
    let oy = origin[1];
    let oz = origin[2];

    let s0 = slice as f32 * scale;
    let s1 = (slice + 1) as f32 * scale;
    let u0 = u as f32 * scale;
    let u1 = (u + w) as f32 * scale;
    let v0 = v as f32 * scale;
    let v1 = (v + h) as f32 * scale;

    // Outward-facing CCW vertex order in right-handed Minecraft space (+X East, +Y Up, +Z South).
    let corners: [[f32; 3]; 4] = match dir {
        DIR_POS_Y => [
            [ox + u0, oy + s1, oz + v0],
            [ox + u0, oy + s1, oz + v1],
            [ox + u1, oy + s1, oz + v1],
            [ox + u1, oy + s1, oz + v0],
        ],
        DIR_NEG_Y => [
            [ox + u0, oy + s0, oz + v0],
            [ox + u1, oy + s0, oz + v0],
            [ox + u1, oy + s0, oz + v1],
            [ox + u0, oy + s0, oz + v1],
        ],
        DIR_POS_X => [
            [ox + s1, oy + v0, oz + u0],
            [ox + s1, oy + v1, oz + u0],
            [ox + s1, oy + v1, oz + u1],
            [ox + s1, oy + v0, oz + u1],
        ],
        DIR_NEG_X => [
            [ox + s0, oy + v0, oz + u1],
            [ox + s0, oy + v1, oz + u1],
            [ox + s0, oy + v1, oz + u0],
            [ox + s0, oy + v0, oz + u0],
        ],
        DIR_POS_Z => [
            [ox + u0, oy + v0, oz + s1],
            [ox + u1, oy + v0, oz + s1],
            [ox + u1, oy + v1, oz + s1],
            [ox + u0, oy + v1, oz + s1],
        ],
        _ => [
            [ox + u1, oy + v0, oz + s0],
            [ox + u0, oy + v0, oz + s0],
            [ox + u0, oy + v1, oz + s0],
            [ox + u1, oy + v1, oz + s0],
        ],
    };

    let base = verts.len() as u32;
    for pos in corners {
        verts.push(LodVertex {
            position: pos,
            normal_dir: dir,
            color_rgba,
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greedy_lod_merges_flat_platform_into_six_quads() {
        let mut sec = SectionStorage::new(IVec3::ZERO);
        sec.palette.push("minecraft:stone".to_string());
        for lx in 0..16 {
            for lz in 0..16 {
                sec.voxels[block_index(lx, 0, lz)] = 1;
            }
        }
        sec.non_air_count = 256;

        let mut map = FxHashMap::default();
        map.insert(IVec3::ZERO, Arc::new(sec));
        let resolver = LodPaletteResolver::new(None, None, None, None);

        let mesh = mesh_tile_lod(&[IVec3::ZERO], &map, &resolver, LodLevel::Mid);
        // A 16x1x16 solid stone slab collapses into exactly 6 greedy quads (1 per face direction)!
        assert_eq!(mesh.opaque_top_index_count, 6);
        assert_eq!(mesh.opaque_indices.len(), 36);
        assert!(mesh.translucent_indices.is_empty());

        // LOD 2 (2x2x2) and LOD 3 (4x4x4) also collapse into 6 greedy quads.
        let mesh_far = mesh_tile_lod(&[IVec3::ZERO], &map, &resolver, LodLevel::Far);
        assert_eq!(mesh_far.opaque_top_index_count, 6);
        assert_eq!(mesh_far.opaque_indices.len(), 36);

        let mesh_ultra = mesh_tile_lod(&[IVec3::ZERO], &map, &resolver, LodLevel::UltraFar);
        assert_eq!(mesh_ultra.opaque_top_index_count, 6);
        assert_eq!(mesh_ultra.opaque_indices.len(), 36);
    }

    #[test]
    fn clip_cap_seals_cut_solid_stone_layer_with_single_greedy_quad() {
        let mut sec = SectionStorage::new(IVec3::ZERO);
        sec.palette.push("minecraft:stone".to_string());
        sec.voxels.fill(1);
        sec.non_air_count = 4096;

        let chunks: [Option<Arc<Vec<Arc<SectionStorage>>>>; 4] =
            [Some(Arc::new(vec![Arc::new(sec)])), None, None, None];
        let resolver = LodPaletteResolver::new(None, None, None, None);

        let cap = mesh_tile_clip_cap(0, 0, 7, &chunks, &resolver);
        assert_eq!(cap.opaque_indices.len(), 6);
        assert_eq!(cap.opaque_top_index_count, 6);
        assert!((cap.opaque_vertices[0].position[1] - 7.996).abs() < 1e-4);
        assert!(cap.translucent_indices.is_empty());
    }
}
