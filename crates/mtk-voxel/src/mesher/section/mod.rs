//! High-performance mesh generator for individual and batch chunk sections.

mod emit_cube;
mod emit_model;
mod neighbors;

use std::collections::HashMap;
use std::sync::Arc;

use glam::{IVec3, Vec3};
use mtk_core::{get_block_offset, MeshData, OffsetType};
use mtk_cull::FaceCuller;

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::greedy::GreedyPlaneAccumulator;
use crate::mesher::greedy_fluid::FluidGreedyAccumulator;
use crate::mesher::grid_pool::GridVertexPool;
use crate::mesher::palette_entry::{emit_fluid_at, ResolvedPaletteEntry};
use crate::mesher::shading::{
    resolve_palette_meshing_data_for_state, ModelSource, PaletteMeshingData,
};
use crate::padded::PaddedVoxelArray;
use crate::types::MesherConfig;
use mtk_voxel_storage::SECTION_SIZE;

use emit_cube::emit_unit_cube_block;
use emit_model::emit_model_block;
use neighbors::PaddedNeighborView;

pub(super) struct VoxelEmitParams<'a> {
    pub local_coords: [usize; 3],
    pub world_coords: [f32; 3],
    pub plant_offset: Vec3,
    pub state_str: &'a str,
    pub block_biome: Option<&'a str>,
}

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
        palette_cache: Option<&HashMap<&str, Arc<ResolvedPaletteEntry>>>,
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
        let world_origin = Vec3::new(world_offset_x, world_offset_y, world_offset_z);

        let mut grid_pool = if config.weld_mode != mtk_core::WeldMode::None {
            Some(GridVertexPool::new(config.weld_mode))
        } else {
            None
        };
        let mut greedy_acc = config
            .enable_greedy_meshing
            .then(GreedyPlaneAccumulator::new);
        let mut fluid_greedy_acc = config
            .enable_greedy_meshing
            .then(FluidGreedyAccumulator::new);
        let mut has_non_grid_geometry = false;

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
                    let entity_data = if has_block_entities {
                        entity_meshing_entries.get(&local_idx).map(Arc::as_ref)
                    } else {
                        None
                    };
                    let has_entity = entity_data.is_some();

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

                    if !entry.has_model && !has_entity && entry.is_placeholder {
                        continue;
                    }

                    let plant_offset = if entry.offset_type != OffsetType::None {
                        has_non_grid_geometry = true;
                        get_block_offset(entry.offset_type, block_pos.x, block_pos.y, block_pos.z)
                    } else {
                        Vec3::ZERO
                    };

                    let block_biome = if entry.ctm_active || entry.ctm_overlay_active {
                        padded.biome_name_at(lx, ly, lz)
                    } else {
                        None
                    };

                    let neighbors = PaddedNeighborView {
                        padded,
                        palette_entries: &palette_entries,
                        block_pos,
                        px,
                        py,
                        pz,
                    };
                    let params = VoxelEmitParams {
                        local_coords: [lx, ly, lz],
                        world_coords: [wx, wy, wz],
                        plant_offset,
                        state_str,
                        block_biome,
                    };

                    if has_entity || entry.has_model {
                        emit_model_block(
                            &mut mesh,
                            &mut collector,
                            greedy_acc.as_mut(),
                            &mut tri_ctx,
                            &mut has_non_grid_geometry,
                            culler,
                            config,
                            &neighbors,
                            entry,
                            entity_data,
                            &params,
                        );
                    } else {
                        emit_unit_cube_block(
                            &mut mesh,
                            &mut collector,
                            grid_pool.as_mut(),
                            greedy_acc.as_mut(),
                            &mut has_non_grid_geometry,
                            culler,
                            config,
                            &neighbors,
                            entry,
                            world_origin,
                            &params,
                        );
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
            crate::mesher::static_entity::emit_section_static_entities(
                &mut mesh,
                &mut collector,
                padded,
                &mut get_model_source,
                config,
            );
        }

        if !padded.block_entities.is_empty() {
            if crate::mesher::static_entity::emit_section_shelf_items(
                &mut mesh,
                &mut collector,
                padded,
                &mut get_model_source,
                config,
            ) {
                has_non_grid_geometry = true;
            }
            if crate::mesher::static_entity::emit_section_transformed_blocks(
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

/// RFC v3.2: Pre-resolves dynamic model data for any sparse block entities in `padded`.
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
        // Shelf host blocks use their normal resource-pack blockstate model; displayed items are
        // emitted additively by `emit_section_shelf_items`.
        if matches!(be, mtk_model::BlockEntityData::Shelf { .. }) {
            continue;
        }
        // TransformedBlocks containers (e.g. `yuushya:showblock`) define geometry solely via
        // transformed child layers; suppress host-cube fallback.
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
    use mtk_core::constants::voxel::PADDED_VOLUME;
    use mtk_voxel_storage::padded_index;

    #[test]
    fn empty_flagged_section_with_block_entity_still_emits_geometry() {
        let mut padded_voxels = vec![0u16; PADDED_VOLUME];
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
