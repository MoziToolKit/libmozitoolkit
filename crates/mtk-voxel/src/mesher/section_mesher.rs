//! High-performance mesh generator for individual and batch chunk sections.

use glam::IVec3;
use mtk_core::Direction;
use mtk_core::{get_block_offset, OffsetType};
use mtk_core::{MeshData, UvLayout};
use mtk_cull::FaceCuller;
use std::collections::HashMap;
use std::sync::Arc;

use crate::mesher::ao::{calculate_face_ao, calculate_face_ao_float, is_face_cubic};
use crate::storage::{padded_index, PaddedVoxelArray, SECTION_SIZE};
use crate::types::MesherConfig;

use super::collector::FaceAttributesCollector;
use super::emitter::{
    emit_baked_face, emit_compact_subquads, emit_obj_quad_face, emit_obj_tri_faces,
    emit_unit_cube_face, unit_cube_face_vertices,
};
use super::grid_pool::UNIT_CUBE_CORNERS;
use super::palette_entry::{
    emit_fluid_at, quad_corner_offsets, select_variant_faces, ResolvedPaletteEntry,
};
use super::shading::{
    resolve_model_face_overlays, resolve_model_face_shading,
    resolve_palette_meshing_data_for_state, resolve_unit_cube_face_overlays,
    resolve_unit_cube_face_shading, sample_quad_corner_biome_tints, ModelSource,
    PaletteMeshingData, PreResolvedModelFace, ResolvedFaceOutput,
};

/// High-performance mesh generator for individual and batch chunk sections.
pub struct SectionMesher;

impl SectionMesher {
    /// Meshes a single `PaddedVoxelArray` into a complete `MeshData` buffer using a unified `ModelSource` lookup.
    pub fn mesh_section<'a, F>(
        padded: &PaddedVoxelArray,
        culler: &FaceCuller,
        get_model_source: F,
        config: &MesherConfig,
    ) -> MeshData
    where
        F: FnMut(&str) -> ModelSource<'a>,
    {
        Self::mesh_section_with_cache(padded, culler, get_model_source, config, None)
    }

    /// Meshes a single `PaddedVoxelArray` with an optional pre-resolved palette cache.
    pub(crate) fn mesh_section_with_cache<'a, F>(
        padded: &PaddedVoxelArray,
        culler: &FaceCuller,
        mut get_model_source: F,
        config: &MesherConfig,
        palette_cache: Option<&std::collections::HashMap<&str, Arc<ResolvedPaletteEntry>>>,
    ) -> MeshData
    where
        F: FnMut(&str) -> ModelSource<'a>,
    {
        if padded.is_empty && padded.block_entities.is_empty() && padded.static_entities.is_empty()
        {
            return MeshData::new();
        }

        let mut mesh = MeshData::with_quad_capacity(2048, 3072, 512, true);
        let mut collector = FaceAttributesCollector::with_capacity(512);
        let mut tri_ctx: Option<(MeshData, FaceAttributesCollector)> = None;

        let palette_entries: Vec<Arc<ResolvedPaletteEntry>> = padded
            .palette
            .iter()
            .map(|st| {
                if let Some(cache) = palette_cache {
                    if let Some(entry) = cache.get(st.as_str()) {
                        return Arc::clone(entry);
                    }
                }
                let source = get_model_source(st);
                Arc::new(ResolvedPaletteEntry::resolve(st, &source, culler, config))
            })
            .collect();

        let world_offset_x = (padded.coord.x * 16) as f32;
        let world_offset_y = (padded.coord.y * 16) as f32;
        let world_offset_z = (padded.coord.z * 16) as f32;
        let world_origin = glam::Vec3::new(world_offset_x, world_offset_y, world_offset_z);

        let mut grid_pool = if config.weld_mode != mtk_core::WeldMode::None {
            Some(super::grid_pool::GridVertexPool::new(config.weld_mode))
        } else {
            None
        };
        let mut greedy_acc = if config.enable_greedy_meshing {
            Some(super::greedy::GreedyPlaneAccumulator::new())
        } else {
            None
        };
        let mut fluid_greedy_acc = if config.enable_greedy_meshing {
            Some(super::greedy_fluid::FluidGreedyAccumulator::new())
        } else {
            None
        };
        let mut has_non_grid_geometry = false;

        let is_solid_opaque_fn = |px: usize, py: usize, pz: usize| -> bool {
            let idx = padded.get_padded_idx(px, py, pz) as usize;
            if idx < palette_entries.len() {
                let meta = &palette_entries[idx].meta;
                meta.is_full_cube && meta.is_opaque && !meta.is_air && !meta.is_fluid
            } else {
                false
            }
        };

        // RFC v3.2: Pre-resolve dynamic model data for any sparse block entities in this section
        let entity_meshing_entries = pre_resolve_block_entities(padded, config);

        let has_block_entities = !entity_meshing_entries.is_empty();

        for lx in 0..SECTION_SIZE {
            let px = lx + 1;
            let wx = world_offset_x + lx as f32;

            for ly in 0..SECTION_SIZE {
                let py = ly + 1;
                let wy = world_offset_y + ly as f32;

                for lz in 0..SECTION_SIZE {
                    let pz = lz + 1;
                    let wz = world_offset_z + lz as f32;

                    let pal_idx = padded.get_padded_idx(px, py, pz) as usize;
                    if pal_idx >= palette_entries.len() {
                        continue;
                    }

                    let entry = &palette_entries[pal_idx];
                    let meta = &entry.meta;
                    let local_idx = ((lx << 8) | (ly << 4) | lz) as u16;
                    let has_entity =
                        has_block_entities && entity_meshing_entries.contains_key(&local_idx);

                    if meta.is_air && !meta.is_waterlogged && !has_entity {
                        continue;
                    }

                    let state_str = &padded.palette[pal_idx];
                    if !entry.has_model
                        && !has_entity
                        && entry.is_placeholder
                        && !meta.is_waterlogged
                    {
                        continue;
                    }

                    let block_pos = IVec3::new(wx as i32, wy as i32, wz as i32);

                    // 1. Fluid Meshing (Water, Lava, or Waterlogged)
                    if config.mesh_fluids && (meta.is_fluid || meta.is_waterlogged) {
                        has_non_grid_geometry = true;
                        emit_fluid_at(
                            &mut mesh,
                            padded,
                            &palette_entries,
                            block_pos,
                            (px, py, pz),
                            (lx, ly, lz),
                            (wx, wy, wz),
                            state_str,
                            culler,
                            config,
                            &mut collector,
                            fluid_greedy_acc.as_mut(),
                        );

                        if meta.is_fluid && !meta.is_waterlogged {
                            continue;
                        }
                    }

                    let local_idx = ((lx << 8) | (ly << 4) | lz) as u16;
                    let entity_data = if has_block_entities {
                        entity_meshing_entries.get(&local_idx)
                    } else {
                        None
                    };

                    // Skip static solid geometry for invisible technical / placeholder blocks without explicit model or entity data
                    if !entry.has_model && entity_data.is_none() && entry.is_placeholder {
                        continue;
                    }

                    let offset_type = entry.offset_type;
                    let plant_offset = if offset_type != OffsetType::None {
                        has_non_grid_geometry = true;
                        get_block_offset(offset_type, block_pos.x, block_pos.y, block_pos.z)
                    } else {
                        glam::Vec3::ZERO
                    };

                    // 2. Solid Block / Baked Model Meshing
                    let is_emissive = entry.is_emissive;

                    let get_padded_neighbor_state = |target_pos: IVec3| -> Option<&str> {
                        let rel_x = target_pos.x - block_pos.x + px as i32;
                        let rel_y = target_pos.y - block_pos.y + py as i32;
                        let rel_z = target_pos.z - block_pos.z + pz as i32;
                        if (0..18).contains(&rel_x)
                            && (0..18).contains(&rel_y)
                            && (0..18).contains(&rel_z)
                        {
                            Some(padded.get_padded_state(
                                rel_x as usize,
                                rel_y as usize,
                                rel_z as usize,
                            ))
                        } else {
                            None
                        }
                    };
                    let get_padded_neighbor_tile =
                        |target_pos: IVec3,
                         face_dir: Direction|
                         -> Option<mtk_resource::ResourceLocation> {
                            let rel_x = target_pos.x - block_pos.x + px as i32;
                            let rel_y = target_pos.y - block_pos.y + py as i32;
                            let rel_z = target_pos.z - block_pos.z + pz as i32;
                            if !(0..18).contains(&rel_x)
                                || !(0..18).contains(&rel_y)
                                || !(0..18).contains(&rel_z)
                            {
                                return None;
                            }
                            let n_pid = padded.padded_voxels
                                [(rel_x as usize) * 324 + (rel_y as usize) * 18 + (rel_z as usize)]
                                as usize;
                            let n_entry = palette_entries.get(n_pid)?;
                            let d_idx = face_dir.to_index();
                            let tex_key: &str = match &*n_entry.meshing_data {
                                PaletteMeshingData::Model {
                                    culled_faces,
                                    unculled_faces,
                                    ..
                                } => culled_faces[d_idx]
                                    .first()
                                    .or_else(|| {
                                        unculled_faces.iter().find(|f| f.face.direction == face_dir)
                                    })
                                    .map(|f| f.face.texture.as_str())?,
                                PaletteMeshingData::VariantModel {
                                    variants,
                                    weights,
                                    total_weight,
                                } => {
                                    let (culled_faces, unculled_faces, _) = select_variant_faces(
                                        variants,
                                        weights,
                                        *total_weight,
                                        target_pos,
                                    );
                                    culled_faces[d_idx]
                                        .first()
                                        .or_else(|| {
                                            unculled_faces
                                                .iter()
                                                .find(|f| f.face.direction == face_dir)
                                        })
                                        .map(|f| f.face.texture.as_str())?
                                }
                                PaletteMeshingData::UnitCube { faces, .. } => {
                                    faces[d_idx].source_texture_key.as_str()
                                }
                                PaletteMeshingData::Empty => return None,
                            };
                            mtk_resource::ResourceLocation::parse(tex_key).ok()
                        };
                    let get_padded_neighbor_solid = |target_pos: IVec3| -> (bool, bool) {
                        let rel_x = target_pos.x - block_pos.x + px as i32;
                        let rel_y = target_pos.y - block_pos.y + py as i32;
                        let rel_z = target_pos.z - block_pos.z + pz as i32;
                        if !(0..18).contains(&rel_x)
                            || !(0..18).contains(&rel_y)
                            || !(0..18).contains(&rel_z)
                        {
                            return (false, false);
                        }
                        let n_pid = padded.padded_voxels
                            [(rel_x as usize) * 324 + (rel_y as usize) * 18 + (rel_z as usize)]
                            as usize;
                        if let Some(n_entry) = palette_entries.get(n_pid) {
                            let m = &n_entry.meta;
                            let is_full = m.is_full_cube && !m.is_air && !m.is_fluid;
                            let is_solid = is_full && m.is_opaque;
                            (is_full, is_solid)
                        } else {
                            (false, false)
                        }
                    };
                    let block_biome = if entry.ctm_active || entry.ctm_overlay_active {
                        padded.biome_name_at(lx, ly, lz)
                    } else {
                        None
                    };

                    if entity_data.is_some() || entry.has_model {
                        let (culled_faces, unculled_faces, obj_faces) = if let Some(emd) =
                            entity_data
                        {
                            match &**emd {
                                PaletteMeshingData::Model {
                                    ref culled_faces,
                                    ref unculled_faces,
                                    ref obj_faces,
                                } => (culled_faces, unculled_faces, obj_faces),
                                PaletteMeshingData::Empty => continue,
                                _ => unreachable!(),
                            }
                        } else {
                            match &*entry.meshing_data {
                                PaletteMeshingData::Model {
                                    ref culled_faces,
                                    ref unculled_faces,
                                    ref obj_faces,
                                } => (culled_faces, unculled_faces, obj_faces),
                                PaletteMeshingData::VariantModel {
                                    ref variants,
                                    ref weights,
                                    total_weight,
                                } => select_variant_faces(
                                    variants,
                                    weights,
                                    *total_weight,
                                    block_pos,
                                ),
                                PaletteMeshingData::UnitCube { .. } | PaletteMeshingData::Empty => {
                                    unreachable!()
                                }
                            }
                        };

                        let mut emit_model_face =
                            |mf: &PreResolvedModelFace, greedy_dir: Option<Direction>| {
                                let face = &mf.face;
                                let face_dir = face.direction;

                                // Calculate 4-corner AO for face.direction (matching Minecraft BlockModelLighter)
                                let face_cubic =
                                    is_face_cubic(face_dir, &face.vertices, meta.is_full_cube);
                                let ao_brightness = if config.enable_ao && !is_emissive {
                                    calculate_face_ao_float(face_dir, face_cubic, |dx, dy, dz| {
                                        let sx = px as i32 + dx;
                                        let sy = py as i32 + dy;
                                        let sz = pz as i32 + dz;
                                        if (0..18).contains(&sx)
                                            && (0..18).contains(&sy)
                                            && (0..18).contains(&sz)
                                        {
                                            is_solid_opaque_fn(
                                                sx as usize,
                                                sy as usize,
                                                sz as usize,
                                            )
                                        } else {
                                            false
                                        }
                                    })
                                } else {
                                    [1.0, 1.0, 1.0, 1.0]
                                };

                                let shading_out = resolve_model_face_shading(
                                    mf,
                                    state_str,
                                    block_pos,
                                    block_biome,
                                    config,
                                    entry.ctm_active,
                                    get_padded_neighbor_state,
                                    Some(&get_padded_neighbor_tile),
                                );

                                let corner_offsets = quad_corner_offsets(&face.vertices);

                                let mut resolved_overlay_tex: Option<String> = None;
                                match shading_out {
                                    ResolvedFaceOutput::Single(shading) => {
                                        if entry.ctm_overlay_active {
                                            resolved_overlay_tex =
                                                Some(shading.texture_key.to_string());
                                        }
                                        let (final_tint_data, corner_tint_colors) =
                                            sample_quad_corner_biome_tints(
                                                padded.biome_data.as_deref(),
                                                lx,
                                                ly,
                                                lz,
                                                &corner_offsets,
                                                shading.tint_data,
                                                shading.tint_color,
                                                config.colormaps.as_deref(),
                                                config.smooth_biome_blend,
                                            );

                                        let mut merged = false;
                                        if let (Some(g_dir), Some(acc)) =
                                            (greedy_dir, greedy_acc.as_mut())
                                        {
                                            if acc.try_insert_baked(
                                                g_dir,
                                                lx,
                                                ly,
                                                lz,
                                                block_pos,
                                                face,
                                                ao_brightness,
                                                &shading,
                                                final_tint_data,
                                                corner_tint_colors,
                                                &mut collector,
                                            ) {
                                                merged = true;
                                            }
                                        }

                                        if !merged {
                                            has_non_grid_geometry = true;
                                            emit_baked_face(
                                                &mut mesh,
                                                face,
                                                wx + plant_offset.x,
                                                wy + plant_offset.y,
                                                wz + plant_offset.z,
                                                ao_brightness,
                                                config,
                                                &mut collector,
                                                &shading,
                                                final_tint_data,
                                                corner_tint_colors,
                                                block_pos,
                                            );
                                        }
                                    }
                                    ResolvedFaceOutput::SubQuads(subquads) => {
                                        has_non_grid_geometry = true;
                                        let (final_tint_data, corner_tint_colors) =
                                            sample_quad_corner_biome_tints(
                                                padded.biome_data.as_deref(),
                                                lx,
                                                ly,
                                                lz,
                                                &corner_offsets,
                                                subquads[0].shading.tint_data,
                                                subquads[0].shading.tint_color,
                                                config.colormaps.as_deref(),
                                                config.smooth_biome_blend,
                                            );
                                        emit_compact_subquads(
                                            &mut mesh,
                                            face.vertices,
                                            face.normal,
                                            wx + plant_offset.x,
                                            wy + plant_offset.y,
                                            wz + plant_offset.z,
                                            ao_brightness,
                                            config,
                                            &mut collector,
                                            &subquads,
                                            final_tint_data,
                                            corner_tint_colors,
                                            block_pos,
                                            face.tint_index,
                                        );
                                    }
                                }

                                if entry.ctm_overlay_active {
                                    let overlays = resolve_model_face_overlays(
                                        mf,
                                        resolved_overlay_tex.as_deref(),
                                        state_str,
                                        block_pos,
                                        block_biome,
                                        config,
                                        true,
                                        get_padded_neighbor_state,
                                        Some(&get_padded_neighbor_tile),
                                        Some(&get_padded_neighbor_solid),
                                    );
                                    if !overlays.is_empty() {
                                        has_non_grid_geometry = true;
                                    }
                                    for (layer_idx, overlay_shading) in
                                        overlays.into_iter().enumerate()
                                    {
                                        let (ov_tint_data, ov_corner_tints) =
                                            sample_quad_corner_biome_tints(
                                                padded.biome_data.as_deref(),
                                                lx,
                                                ly,
                                                lz,
                                                &corner_offsets,
                                                overlay_shading.tint_data,
                                                overlay_shading.tint_color,
                                                config.colormaps.as_deref(),
                                                config.smooth_biome_blend,
                                            );
                                        let eps = 0.0005 * (layer_idx + 1) as f32;
                                        emit_baked_face(
                                            &mut mesh,
                                            face,
                                            wx + plant_offset.x + face.normal.x * eps,
                                            wy + plant_offset.y + face.normal.y * eps,
                                            wz + plant_offset.z + face.normal.z * eps,
                                            ao_brightness,
                                            config,
                                            &mut collector,
                                            &overlay_shading,
                                            ov_tint_data,
                                            ov_corner_tints,
                                            block_pos,
                                        );
                                    }
                                }
                            };

                        // 1. Process 6 cull directions (Directional Fast-Path)
                        let can_greedy_block =
                            entity_data.is_none() && plant_offset == glam::Vec3::ZERO;
                        for dir in Direction::ALL {
                            let faces = &culled_faces[dir.to_index()];
                            if faces.is_empty() {
                                continue;
                            }

                            let offset = dir.offset();
                            let npx = (px as i32 + offset.x) as usize;
                            let npy = (py as i32 + offset.y) as usize;
                            let npz = (pz as i32 + offset.z) as usize;

                            let npal_idx =
                                padded.padded_voxels[padded_index(npx, npy, npz)] as usize;
                            let n_meta = if npal_idx < palette_entries.len() {
                                Some(&*palette_entries[npal_idx].meta)
                            } else {
                                None
                            };
                            let neighbor_pos = block_pos + offset;

                            if !culler.should_render_face(
                                meta,
                                n_meta,
                                dir,
                                None,
                                Some(block_pos),
                                Some(neighbor_pos),
                            ) {
                                continue;
                            }

                            let greedy_dir = (can_greedy_block && faces.len() == 1).then_some(dir);
                            for mf in faces {
                                emit_model_face(mf, greedy_dir);
                            }
                        }

                        // 2. Process unculled / internal faces (zero neighbor lookup!)
                        for mf in unculled_faces {
                            emit_model_face(mf, None);
                        }

                        // 3. Process declarative Wavefront OBJ faces (quads -> quad buffer, tris/N-gons -> triangle buffer)
                        if !obj_faces.is_empty() {
                            has_non_grid_geometry = true;
                        }
                        for of in obj_faces {
                            let n_verts = of.face.vertices.len();
                            if n_verts < 3 {
                                continue;
                            }
                            let ao_brightness = if config.enable_ao && !is_emissive {
                                calculate_face_ao_float(of.face.direction, false, |dx, dy, dz| {
                                    let sx = px as i32 + dx;
                                    let sy = py as i32 + dy;
                                    let sz = pz as i32 + dz;
                                    if (0..18).contains(&sx)
                                        && (0..18).contains(&sy)
                                        && (0..18).contains(&sz)
                                    {
                                        is_solid_opaque_fn(sx as usize, sy as usize, sz as usize)
                                    } else {
                                        false
                                    }
                                })
                            } else {
                                [1.0, 1.0, 1.0, 1.0]
                            };

                            if n_verts == 4 {
                                let v4 = [
                                    of.face.vertices[0],
                                    of.face.vertices[1],
                                    of.face.vertices[2],
                                    of.face.vertices[3],
                                ];
                                let corner_offsets = quad_corner_offsets(&v4);
                                let (final_tint_data, corner_tint_colors) =
                                    sample_quad_corner_biome_tints(
                                        padded.biome_data.as_deref(),
                                        lx,
                                        ly,
                                        lz,
                                        &corner_offsets,
                                        of.pre.tint_data,
                                        of.pre.tint_color,
                                        config.colormaps.as_deref(),
                                        config.smooth_biome_blend,
                                    );
                                emit_obj_quad_face(
                                    &mut mesh,
                                    of,
                                    wx + plant_offset.x,
                                    wy + plant_offset.y,
                                    wz + plant_offset.z,
                                    ao_brightness,
                                    config,
                                    &mut collector,
                                    final_tint_data,
                                    corner_tint_colors,
                                    block_pos,
                                );
                            } else {
                                let v4 = [
                                    of.face.vertices[0],
                                    of.face.vertices[1],
                                    of.face.vertices[2],
                                    of.face.vertices[2],
                                ];
                                let corner_offsets = quad_corner_offsets(&v4);
                                let (final_tint_data, corner_tint_colors) =
                                    sample_quad_corner_biome_tints(
                                        padded.biome_data.as_deref(),
                                        lx,
                                        ly,
                                        lz,
                                        &corner_offsets,
                                        of.pre.tint_data,
                                        of.pre.tint_color,
                                        config.colormaps.as_deref(),
                                        config.smooth_biome_blend,
                                    );
                                let corner_tint_3 = [
                                    corner_tint_colors[0],
                                    corner_tint_colors[1],
                                    corner_tint_colors[2],
                                ];
                                let ao_mean = (ao_brightness[0]
                                    + ao_brightness[1]
                                    + ao_brightness[2]
                                    + ao_brightness[3])
                                    * 0.25;
                                let (tri_mesh, tri_collector) = tri_ctx.get_or_insert_with(|| {
                                    let mut m = MeshData::with_capacity(512, 512, 256);
                                    m.uv_layout = UvLayout::PerLoop;
                                    m.colors = Some(Vec::with_capacity(512));
                                    (m, FaceAttributesCollector::with_capacity(256))
                                });
                                emit_obj_tri_faces(
                                    tri_mesh,
                                    of,
                                    wx + plant_offset.x,
                                    wy + plant_offset.y,
                                    wz + plant_offset.z,
                                    ao_mean,
                                    config,
                                    tri_collector,
                                    final_tint_data,
                                    corner_tint_3,
                                    block_pos,
                                );
                            }
                        }
                    } else {
                        // Standard unit cube meshing
                        let cube_faces = match &*entry.meshing_data {
                            PaletteMeshingData::UnitCube { faces } => faces,
                            PaletteMeshingData::Empty => continue,
                            _ => unreachable!(),
                        };

                        for dir in Direction::ALL {
                            let offset = dir.offset();
                            let npx = (px as i32 + offset.x) as usize;
                            let npy = (py as i32 + offset.y) as usize;
                            let npz = (pz as i32 + offset.z) as usize;

                            let npal_idx =
                                padded.padded_voxels[padded_index(npx, npy, npz)] as usize;
                            let n_meta = if npal_idx < palette_entries.len() {
                                Some(&*palette_entries[npal_idx].meta)
                            } else {
                                None
                            };

                            let neighbor_pos = block_pos + offset;

                            // Check occlusion visibility
                            if !culler.should_render_face(
                                meta,
                                n_meta,
                                dir,
                                None,
                                Some(block_pos),
                                Some(neighbor_pos),
                            ) {
                                continue;
                            }

                            // Calculate 4-corner AO (UnitCube is always face_cubic = true)
                            let ao_brightness = if config.enable_ao && !is_emissive {
                                calculate_face_ao(dir, |dx, dy, dz| {
                                    let sx = (px as i32 + dx) as usize;
                                    let sy = (py as i32 + dy) as usize;
                                    let sz = (pz as i32 + dz) as usize;
                                    if sx < 18 && sy < 18 && sz < 18 {
                                        is_solid_opaque_fn(sx, sy, sz)
                                    } else {
                                        false
                                    }
                                })
                            } else {
                                [1.0, 1.0, 1.0, 1.0]
                            };

                            let pre_face = &cube_faces[dir.to_index()];
                            let shading_out = resolve_unit_cube_face_shading(
                                pre_face,
                                dir,
                                state_str,
                                block_pos,
                                block_biome,
                                config,
                                entry.ctm_active,
                                get_padded_neighbor_state,
                                Some(&get_padded_neighbor_tile),
                            );

                            let dir_idx = dir.to_index();
                            let corners = UNIT_CUBE_CORNERS[dir_idx];

                            let mut resolved_unit_overlay_tex: Option<String> = None;
                            match shading_out {
                                ResolvedFaceOutput::Single(shading) => {
                                    if entry.ctm_overlay_active {
                                        resolved_unit_overlay_tex =
                                            Some(shading.texture_key.to_string());
                                    }
                                    let (final_tint_data, corner_tint_colors) =
                                        sample_quad_corner_biome_tints(
                                            padded.biome_data.as_deref(),
                                            lx,
                                            ly,
                                            lz,
                                            &corners,
                                            shading.tint_data,
                                            shading.tint_color,
                                            config.colormaps.as_deref(),
                                            config.smooth_biome_blend,
                                        );

                                    let mut merged = false;
                                    if let Some(acc) = greedy_acc.as_mut() {
                                        if plant_offset == glam::Vec3::ZERO
                                            && acc.try_insert_unit_cube(
                                                dir,
                                                lx,
                                                ly,
                                                lz,
                                                block_pos,
                                                ao_brightness,
                                                &shading,
                                                final_tint_data,
                                                corner_tint_colors,
                                                &mut collector,
                                            )
                                        {
                                            merged = true;
                                        }
                                    }

                                    if !merged {
                                        let grid_ctx = grid_pool
                                            .as_mut()
                                            .map(|pool| (pool, [lx, ly, lz], world_origin));

                                        emit_unit_cube_face(
                                            &mut mesh,
                                            dir,
                                            wx + plant_offset.x,
                                            wy + plant_offset.y,
                                            wz + plant_offset.z,
                                            ao_brightness,
                                            config,
                                            &mut collector,
                                            &shading,
                                            final_tint_data,
                                            corner_tint_colors,
                                            block_pos,
                                            grid_ctx,
                                        );
                                    }
                                }
                                ResolvedFaceOutput::SubQuads(subquads) => {
                                    has_non_grid_geometry = true;
                                    let (final_tint_data, corner_tint_colors) =
                                        sample_quad_corner_biome_tints(
                                            padded.biome_data.as_deref(),
                                            lx,
                                            ly,
                                            lz,
                                            &corners,
                                            subquads[0].shading.tint_data,
                                            subquads[0].shading.tint_color,
                                            config.colormaps.as_deref(),
                                            config.smooth_biome_blend,
                                        );
                                    emit_compact_subquads(
                                        &mut mesh,
                                        unit_cube_face_vertices(dir),
                                        dir.normal(),
                                        wx + plant_offset.x,
                                        wy + plant_offset.y,
                                        wz + plant_offset.z,
                                        ao_brightness,
                                        config,
                                        &mut collector,
                                        &subquads,
                                        final_tint_data,
                                        corner_tint_colors,
                                        block_pos,
                                        -1,
                                    );
                                }
                            }

                            if entry.ctm_overlay_active {
                                let overlays = resolve_unit_cube_face_overlays(
                                    pre_face,
                                    resolved_unit_overlay_tex.as_deref(),
                                    dir,
                                    state_str,
                                    block_pos,
                                    block_biome,
                                    config,
                                    true,
                                    get_padded_neighbor_state,
                                    Some(&get_padded_neighbor_tile),
                                    Some(&get_padded_neighbor_solid),
                                );
                                if !overlays.is_empty() {
                                    has_non_grid_geometry = true;
                                    let n = dir.normal();
                                    for (layer_idx, overlay_shading) in
                                        overlays.into_iter().enumerate()
                                    {
                                        let (ov_tint_data, ov_corner_tints) =
                                            sample_quad_corner_biome_tints(
                                                padded.biome_data.as_deref(),
                                                lx,
                                                ly,
                                                lz,
                                                &corners,
                                                overlay_shading.tint_data,
                                                overlay_shading.tint_color,
                                                config.colormaps.as_deref(),
                                                config.smooth_biome_blend,
                                            );
                                        let eps = 0.0005 * (layer_idx + 1) as f32;
                                        emit_unit_cube_face(
                                            &mut mesh,
                                            dir,
                                            wx + plant_offset.x + n.x * eps,
                                            wy + plant_offset.y + n.y * eps,
                                            wz + plant_offset.z + n.z * eps,
                                            ao_brightness,
                                            config,
                                            &mut collector,
                                            &overlay_shading,
                                            ov_tint_data,
                                            ov_corner_tints,
                                            block_pos,
                                            None,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(acc) = greedy_acc {
            acc.flush(
                &mut mesh,
                &mut collector,
                config,
                world_origin,
                &mut grid_pool,
            );
        }
        if let Some(acc) = fluid_greedy_acc {
            acc.flush(&mut mesh, &mut collector, config, world_origin);
        }

        if !padded.static_entities.is_empty() {
            has_non_grid_geometry = true;
            super::static_entity::emit_section_static_entities(
                &mut mesh,
                &mut collector,
                padded,
                &mut get_model_source,
                config,
            );
        }

        if !padded.block_entities.is_empty() {
            if super::static_entity::emit_section_shelf_items(
                &mut mesh,
                &mut collector,
                padded,
                &mut get_model_source,
                config,
            ) {
                has_non_grid_geometry = true;
            }
            if super::static_entity::emit_section_transformed_blocks(
                &mut mesh,
                &mut collector,
                padded,
                &mut get_model_source,
                config,
            ) {
                has_non_grid_geometry = true;
            }
        }

        collector.attach_to_mesh(&mut mesh);
        if let Some((mut tri_mesh, tri_collector)) = tri_ctx {
            tri_collector.attach_to_mesh(&mut tri_mesh);
            mesh.append_mesh(&tri_mesh);
        }
        if config.weld_mode != mtk_core::WeldMode::None && has_non_grid_geometry {
            mesh.weld_vertices(1e-4, config.weld_mode);
        }
        mesh
    }
}

fn pre_resolve_block_entities(
    padded: &PaddedVoxelArray,
    config: &MesherConfig,
) -> HashMap<u16, Arc<PaletteMeshingData>> {
    let mut entity_meshing_entries = HashMap::new();
    if padded.block_entities.is_empty() {
        return entity_meshing_entries;
    }

    let mut resolved_cache: HashMap<(&str, &mtk_model::BlockEntityData), Arc<PaletteMeshingData>> =
        HashMap::new();

    for (&local_idx, be) in &padded.block_entities {
        // Shelf host blocks use their normal resource-pack blockstate model; their displayed
        // items are emitted additively by `emit_section_shelf_items`.
        if matches!(be, mtk_model::BlockEntityData::Shelf { .. }) {
            continue;
        }
        // TransformedBlocks containers (e.g. `yuushya:showblock`) are pure spatial hosts whose
        // geometry is completely defined by their transformed child layers; suppress host-cube
        // fallback so missing host-pack assets never draw an unwanted cube over the layers.
        if matches!(be, mtk_model::BlockEntityData::TransformedBlocks { .. }) {
            entity_meshing_entries.insert(local_idx, Arc::new(PaletteMeshingData::Empty));
            continue;
        }
        let lx = (local_idx >> 8) as usize;
        let ly = ((local_idx >> 4) & 15) as usize;
        let lz = (local_idx & 15) as usize;
        let px = lx + 1;
        let py = ly + 1;
        let pz = lz + 1;
        let pal_idx = padded.get_padded_idx(px, py, pz) as usize;
        if pal_idx < padded.palette.len() {
            let state_str = padded.palette[pal_idx].as_str();
            if let Some(cached) = resolved_cache.get(&(state_str, be)) {
                entity_meshing_entries.insert(local_idx, Arc::clone(cached));
                continue;
            }

            let baked = mtk_model::BuiltinModelRegistry::bake_block_entity(state_str, Some(be));
            if let Some(baked_model) = baked {
                let source = ModelSource::Single(&baked_model);
                let m_data = Arc::new(resolve_palette_meshing_data_for_state(
                    state_str, &source, config,
                ));
                resolved_cache.insert((state_str, be), Arc::clone(&m_data));
                entity_meshing_entries.insert(local_idx, m_data);
            }
        }
    }
    entity_meshing_entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::padded_index;
    use mtk_core::constants::voxel::PADDED_VOLUME;

    #[test]
    fn empty_flagged_section_with_block_entity_still_emits_geometry() {
        let mut padded_voxels = vec![0u16; PADDED_VOLUME];
        // Place a decorated pot at local (0, 0, 0) -> padded (1, 1, 1) while `is_empty` is set.
        padded_voxels[padded_index(1, 1, 1)] = 1;
        let mut block_entities = HashMap::new();
        block_entities.insert(
            0u16,
            mtk_model::BlockEntityData::new_decorated_pot([None, None, None, None]),
        );

        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec![
                "minecraft:air".to_string(),
                "minecraft:decorated_pot".to_string(),
            ],
            padded_voxels,
            is_empty: true,
            biome_data: None,
            biome_column_names: None,
            block_entities,
            static_entities: Vec::new(),
        };

        let culler = FaceCuller::default();
        let config = MesherConfig::default();
        let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
        assert!(
            !mesh.is_empty(),
            "section with block entities must not short-circuit even when is_empty is true"
        );
    }
}
