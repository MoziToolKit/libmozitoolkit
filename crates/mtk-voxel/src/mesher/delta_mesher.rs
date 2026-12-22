use glam::IVec3;
use mtk_core::MeshData;
use mtk_cull::FaceCuller;

use crate::mesher::shading::ModelSource;
use crate::mesher::SectionMesher;
use crate::padded::PaddedVoxelArray;
use crate::types::MesherConfig;
use mtk_voxel_storage::VoxelStorage;

/// Incrementally rebuilds meshes only for dirty sections in a `VoxelStorage`.
pub struct DeltaMesher;

impl DeltaMesher {
    /// Re-meshes all currently dirty sections in `world` and clears their dirty state using a unified ModelSource lookup.
    pub fn rebuild_dirty_sections_with_source<'a, F>(
        world: &mut VoxelStorage,
        culler: &FaceCuller,
        mut model_provider: F,
        config: &MesherConfig,
    ) -> Vec<(IVec3, MeshData)>
    where
        F: FnMut(&str) -> ModelSource<'a>,
    {
        let dirty_coords: Vec<IVec3> = world.dirty_sections.iter().copied().collect();
        if dirty_coords.is_empty() {
            return Vec::new();
        }

        // One edit touches up to 8 sections that share almost every blockstate, so resolve the
        // palette once for the whole dirty set instead of once per section.
        let padded_sections: Vec<PaddedVoxelArray> = dirty_coords
            .iter()
            .map(|&coord| crate::padded::get_section_padded_array(world, coord))
            .collect();
        let palette_cache = super::batch::build_palette_cache_sequential(
            &padded_sections,
            &mut model_provider,
            culler,
            config,
        );

        let mut results = Vec::with_capacity(padded_sections.len());

        for (&coord, padded) in dirty_coords.iter().zip(&padded_sections) {
            if !padded.is_empty
                || !padded.block_entities.is_empty()
                || !padded.static_entities.is_empty()
            {
                let mesh = SectionMesher::mesh_section_with_cache(
                    padded,
                    culler,
                    &mut model_provider,
                    config,
                    Some(&palette_cache),
                );
                results.push((coord, mesh));
            } else {
                results.push((coord, MeshData::new()));
            }
        }

        world.clear_dirty_sections();
        results
    }

    /// Re-meshes all dirty sections, switching to parallel Rayon meshing when the dirty batch
    /// is large (e.g. incremental selection resize under a fixed origin anchor).
    pub(crate) fn rebuild_dirty_sections_adaptive<'a, F>(
        world: &mut VoxelStorage,
        culler: &FaceCuller,
        model_provider: F,
        config: &MesherConfig,
        num_threads: Option<usize>,
    ) -> Result<Vec<(IVec3, MeshData)>, mtk_voxel_storage::VoxelError>
    where
        F: Fn(&str) -> ModelSource<'a> + Sync + Send,
    {
        const PARALLEL_THRESHOLD: usize = 8;
        if world.dirty_sections.len() <= PARALLEL_THRESHOLD {
            return Ok(Self::rebuild_dirty_sections_with_source(
                world,
                culler,
                model_provider,
                config,
            ));
        }

        let dirty_coords: Vec<IVec3> = world.dirty_sections.iter().copied().collect();
        let mut non_empty_padded: Vec<PaddedVoxelArray> = Vec::with_capacity(dirty_coords.len());
        let mut results: Vec<(IVec3, MeshData)> = Vec::with_capacity(dirty_coords.len());

        for &coord in &dirty_coords {
            let padded = crate::padded::get_section_padded_array(world, coord);
            if !padded.is_empty
                || !padded.block_entities.is_empty()
                || !padded.static_entities.is_empty()
            {
                non_empty_padded.push(padded);
            } else {
                results.push((coord, MeshData::new()));
            }
        }

        if !non_empty_padded.is_empty() {
            let meshed = SectionMesher::mesh_sections_parallel_with_source_and_progress(
                &non_empty_padded,
                culler,
                model_provider,
                config,
                num_threads,
                None,
            )?;
            results.extend(meshed);
        }

        world.clear_dirty_sections();
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_delta_mesher_rebuild() {
        let mut world = VoxelStorage::new();
        world.set_bounds(0, 0, 0, 16, 16, 16);
        world.set_block(0, 0, 0, "minecraft:stone", None);

        let culler = FaceCuller::default();
        let config = MesherConfig::default();

        let meshes = DeltaMesher::rebuild_dirty_sections_with_source(
            &mut world,
            &culler,
            |_| ModelSource::None,
            &config,
        );
        // The edit sits on the shared corner of the 8 sections around it, and the mesher
        // samples all of them through the 18^3 padded array, so all 8 are rebuilt; only the
        // section that actually owns the block has geometry.
        assert_eq!(meshes.len(), 8);
        assert_eq!(
            meshes.iter().filter(|(_, mesh)| !mesh.is_empty()).count(),
            1
        );
        assert!(world.dirty_sections.is_empty());
    }
}
