//! # World Rebuilding and Section Meshing Orchestration
//!
//! Handles full parallel rebuilding (`rebuild_all_with_progress`) and incremental
//! delta rebuilding (`rebuild_dirty`, `rebuild_dirty_in_place`).

use glam::IVec3;
use mtk_core::MeshData;
use mtk_core::{ProgressCallback, ProgressReport};
use mtk_model::{BakedModelDatabase, ModelBaker};

use crate::mesher::{DeltaMesher, SectionMesher};
use mtk_voxel_storage::VoxelError;

use super::VoxelWorld;

impl VoxelWorld {
    /// Resolves the model source (variant group or single model) for a blockstate.
    #[inline]
    pub fn model_source_for_state<'a>(
        db: Option<&'a BakedModelDatabase>,
        state: &str,
    ) -> crate::mesher::ModelSource<'a> {
        if let Some(db) = db {
            if state.contains(":item/") {
                if let Some(model) = db.get_item(state) {
                    return crate::mesher::ModelSource::Single(model);
                }
            }
            if let Some(group) = db.get_variant_group(state) {
                return crate::mesher::ModelSource::Variant(group);
            }
            if let Some(model) = db.get(state) {
                return crate::mesher::ModelSource::Single(model);
            }
        }
        if mtk_model::banner::extract_banner_color_from_state(state).is_some() {
            let mut baker = ModelBaker::new();
            if let Ok(baked) = baker.bake_blockstate_with_entity(state, None, None, |_| None) {
                return crate::mesher::ModelSource::OwnedSingle(std::sync::Arc::new(baked));
            }
        }
        crate::mesher::ModelSource::None
    }

    /// Re-meshes all non-empty sections in parallel and updates the section cache.
    pub fn rebuild_all(&mut self) -> Result<&MeshData, VoxelError> {
        self.rebuild_all_with_progress(None)
    }

    /// Re-meshes all non-empty sections in parallel into `section_mesh_cache` without assembling
    /// a unified world mesh.
    ///
    /// Intended for region-partitioned and streaming hosts that assemble regions individually via
    /// `assemble_region()`. Clears any stale unified `world_mesh` to avoid holding duplicate RAM.
    pub fn rebuild_sections_only(
        &mut self,
        progress: Option<ProgressCallback>,
    ) -> Result<usize, VoxelError> {
        let mut profiler = mtk_core::ExecutionProfiler::start();
        let total = self.rebuild_sections_cache(progress, &mut profiler)?;
        self.world_mesh = None;
        self.used_chunk_ids.clear();
        self.storage.clear_dirty_sections();
        self.last_profile = Some(profiler.finish());
        Ok(total)
    }

    /// Re-meshes all non-empty sections in parallel with progress reporting and updates the section cache.
    pub fn rebuild_all_with_progress(
        &mut self,
        progress: Option<ProgressCallback>,
    ) -> Result<&MeshData, VoxelError> {
        let mut profiler = mtk_core::ExecutionProfiler::start();
        let total = self.rebuild_sections_cache(progress, &mut profiler)?;
        if total == 0 {
            self.world_mesh = Some(MeshData::new());
            self.used_chunk_ids.clear();
            self.last_profile = Some(profiler.finish());
            return self.world_mesh.as_ref().ok_or_else(|| {
                VoxelError::MalformedSnapshot("World mesh is uninitialized".to_string())
            });
        }

        if let Some(cb) = progress {
            cb(ProgressReport::new(
                "assembling_world_mesh",
                total,
                total,
                format!("Assembled world mesh from {} chunks", total),
            ));
        }

        profiler.measure("assemble", "mesh", |p| {
            self.assemble_world_mesh(Some(p));
        });
        self.storage.clear_dirty_sections();

        self.last_profile = Some(profiler.finish());
        self.world_mesh.as_ref().ok_or_else(|| {
            VoxelError::MalformedSnapshot("World mesh assembly produced no mesh".to_string())
        })
    }

    /// Shared parallel section-meshing pass that populates `self.section_mesh_cache`.
    /// Returns the number of non-empty storage sections processed.
    pub(crate) fn rebuild_sections_cache(
        &mut self,
        progress: Option<ProgressCallback>,
        profiler: &mut mtk_core::ExecutionProfiler,
    ) -> Result<usize, VoxelError> {
        profiler.measure("prep", "mesh", |_| {
            self.sync_selection_bounds();
            self.ensure_dynamic_entities_resolved();
        });

        let non_empty = self.storage.get_all_non_empty_sections();
        if non_empty.is_empty() {
            self.section_mesh_cache.clear();
            self.known_non_empty_sections.clear();
            if let Some(cb) = progress {
                cb(ProgressReport::new(
                    "meshing_sections",
                    0,
                    0,
                    "No sections to mesh",
                ));
            }
            return Ok(0);
        }

        #[cfg(feature = "parallel")]
        let padded_sections: Vec<_> = profiler
            .measure_with_count("extract_padded", "mesh", non_empty.len(), |_| {
                use rayon::prelude::*;
                mtk_core::threading::execute_parallel(self.num_threads, || {
                    non_empty
                        .par_iter()
                        .map(|&coord| crate::padded::get_section_padded_array(&self.storage, coord))
                        .collect()
                })
            })
            .map_err(VoxelError::ThreadPoolError)?;

        #[cfg(not(feature = "parallel"))]
        let padded_sections: Vec<_> =
            profiler.measure_with_count("extract_padded", "mesh", non_empty.len(), |_| {
                non_empty
                    .iter()
                    .map(|&coord| crate::padded::get_section_padded_array(&self.storage, coord))
                    .collect()
            });

        let db_opt = self.model_db.as_deref();
        let model_lookup = |state: &str| Self::model_source_for_state(db_opt, state);

        let results =
            profiler.measure_with_count("parallel_meshing", "mesh", non_empty.len(), |_| {
                SectionMesher::mesh_sections_parallel_with_source_and_progress(
                    &padded_sections,
                    &self.culler,
                    model_lookup,
                    &self.config,
                    self.num_threads,
                    progress,
                )
            })?;

        profiler.measure("cache_insertion", "mesh", |_| {
            self.section_mesh_cache.clear();
            self.known_non_empty_sections.clear();
            for (coord, mesh) in results {
                if !mesh.is_empty() {
                    self.known_non_empty_sections.insert(coord);
                    self.section_mesh_cache
                        .insert(coord, std::sync::Arc::new(mesh));
                }
            }
        });

        Ok(non_empty.len())
    }

    /// Incrementally rebuilds only the modified/dirty sections directly in-place into the
    /// section cache without allocating or cloning redundant return buffers.
    ///
    /// Updates the unified assembled world mesh and returns the count of rebuilt sections.
    pub fn rebuild_dirty_in_place(&mut self) -> Result<usize, VoxelError> {
        if self.storage.dirty_sections.is_empty() {
            return Ok(0);
        }

        let mut profiler = mtk_core::ExecutionProfiler::start();

        profiler.measure("prep", "mesh", |_| {
            self.sync_selection_bounds();
            let dirty: Vec<glam::IVec3> = self.storage.dirty_sections.iter().copied().collect();
            self.ensure_dynamic_entities_resolved_for_sections(&dirty);
        });

        let db_opt = self.model_db.as_deref();
        let model_lookup = |state: &str| Self::model_source_for_state(db_opt, state);

        let dirty_count = self.storage.dirty_sections.len();
        let rebuilt =
            profiler.measure_with_count("rebuild_dirty_sections", "mesh", dirty_count, |_| {
                DeltaMesher::rebuild_dirty_sections_adaptive(
                    &mut self.storage,
                    &self.culler,
                    model_lookup,
                    &self.config,
                    self.num_threads,
                )
            })?;

        let rebuilt_count = rebuilt.len();
        profiler.measure("cache_insertion", "mesh", |_| {
            for (coord, mesh) in rebuilt {
                if mesh.is_empty() {
                    self.known_non_empty_sections.remove(&coord);
                    self.section_mesh_cache.remove(&coord);
                } else {
                    self.known_non_empty_sections.insert(coord);
                    self.section_mesh_cache
                        .insert(coord, std::sync::Arc::new(mesh));
                }
            }
        });

        profiler.measure("assemble", "mesh", |p| {
            self.assemble_world_mesh(Some(p));
        });

        self.last_profile = Some(profiler.finish());

        Ok(rebuilt_count)
    }

    /// Incrementally rebuilds only the modified/dirty sections and updates the section cache.
    /// Returns the list of updated `(section_coord, MeshData)`.
    pub fn rebuild_dirty(&mut self) -> Result<Vec<(IVec3, MeshData)>, VoxelError> {
        if self.storage.dirty_sections.is_empty() {
            return Ok(Vec::new());
        }

        let mut profiler = mtk_core::ExecutionProfiler::start();

        profiler.measure("prep", "mesh", |_| {
            self.sync_selection_bounds();
            let dirty: Vec<glam::IVec3> = self.storage.dirty_sections.iter().copied().collect();
            self.ensure_dynamic_entities_resolved_for_sections(&dirty);
        });

        let db_opt = self.model_db.as_deref();
        let model_lookup = |state: &str| Self::model_source_for_state(db_opt, state);

        let dirty_count = self.storage.dirty_sections.len();
        let rebuilt =
            profiler.measure_with_count("rebuild_dirty_sections", "mesh", dirty_count, |_| {
                DeltaMesher::rebuild_dirty_sections_adaptive(
                    &mut self.storage,
                    &self.culler,
                    model_lookup,
                    &self.config,
                    self.num_threads,
                )
            })?;

        profiler.measure("cache_insertion", "mesh", |_| {
            for (coord, mesh) in &rebuilt {
                if mesh.is_empty() {
                    self.known_non_empty_sections.remove(coord);
                    self.section_mesh_cache.remove(coord);
                } else {
                    self.known_non_empty_sections.insert(*coord);
                    self.section_mesh_cache
                        .insert(*coord, std::sync::Arc::new(mesh.clone()));
                }
            }
        });

        profiler.measure("assemble", "mesh", |p| {
            self.assemble_world_mesh(Some(p));
        });

        self.last_profile = Some(profiler.finish());

        Ok(rebuilt)
    }
}
