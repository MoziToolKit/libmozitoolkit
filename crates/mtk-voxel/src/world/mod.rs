//! # Voxel World Scene and Pipeline
//!
//! Provides the authoritative high-level `VoxelWorld` container integrating
//! sparse voxel storage, ambient occlusion, face culling, prebaked models,
//! multi-threaded Section meshing, incremental dirty remeshing, Section mesh
//! caching, world mesh assembly with vertex welding, and used material chunk
//! tracking.
//!
//! Fully host-agnostic and decoupled from WebSocket network synchronization.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::IVec3;
use mtk_core::MeshData;
use mtk_cull::FaceCuller;
use mtk_model::BakedModelDatabase;

use crate::types::MesherConfig;
use mtk_voxel_storage::{
    ingest_from_source, VoxelError, VoxelPointCloud, VoxelSource, VoxelStorage,
};

mod assembly;
mod block_entity_textures;
mod debug;
mod rebuild;
mod region;
mod stream;
mod sync;

pub use block_entity_textures::{
    BlockEntityTextureProvider, PendingSkinRequest, SkinResolvedCallback, TexturePrepareOutcome,
    TextureResolveMode,
};
pub use region::RegionCloudEditReport;
pub use stream::{
    evict_chunk_from_storage, RegionChunkEvictor, RegionStreamControl, RegionStreamItem,
    RegionStreamTask,
};

/// Unified 3D Voxel World scene managing storage, multi-source ingestion,
/// Section mesh caching, incremental remeshing, and unified geometry assembly.
pub struct VoxelWorld {
    /// In-memory 3D Voxel storage (sections, palettes, biomes, bounds).
    pub storage: VoxelStorage,
    /// Active mesher configuration (AO, fluids, Z-up, origin centering, etc.).
    pub config: MesherConfig,
    /// Face Culling rules and state machine.
    pub culler: FaceCuller,
    /// Prebaked Minecraft blockstate model database for custom models.
    pub model_db: Option<Arc<BakedModelDatabase>>,
    /// Custom thread count for Rayon parallel meshing (None for global pool).
    pub num_threads: Option<usize>,
    /// Cache of section meshes: `(sx, sy, sz) -> Arc<MeshData>`.
    ///
    /// Stored behind `Arc` so progressive `RegionStreamTask` snapshots share section buffers
    /// without cloning geometry bytes.
    pub(crate) section_mesh_cache: HashMap<IVec3, Arc<MeshData>>,
    /// Section coordinates known to have produced non-empty geometry during the most recent
    /// meshing pass (including rolling baseline passes that do not retain `section_mesh_cache`).
    pub(crate) known_non_empty_sections: HashSet<IVec3>,
    /// Assembled unified world mesh buffer.
    pub(crate) world_mesh: Option<MeshData>,
    /// Execution profile of the most recent rebuild operation.
    pub last_profile: Option<mtk_core::ExecutionProfile>,
    /// Unique Atlas Chunk IDs actually present on the active world mesh geometry.
    pub(crate) used_chunk_ids: Vec<u32>,
    /// Host-supplied runtime textures for block entities (player skulls, banners).
    ///
    /// `None` means "this world has no runtime textures": skulls and banners render without their
    /// dynamic sprites. `mtk-voxel` never constructs an implementation itself — see
    /// [`BlockEntityTextureProvider`].
    pub(crate) block_textures: Option<Box<dyn BlockEntityTextureProvider>>,
}

impl VoxelWorld {
    /// Installs (or removes) this world's runtime block-entity texture provider.
    ///
    /// Hosts own the provider; the world only borrows its results.
    pub fn set_block_entity_textures(
        &mut self,
        textures: Option<Box<dyn BlockEntityTextureProvider>>,
    ) {
        self.block_textures = textures;
        self.clear_cache();
    }

    /// Resolves block-entity textures and merges the provider's sprites into the atlas map.
    ///
    /// Returns `true` when new sprites were added. `sections = None` scans every section.
    pub fn prepare_block_entity_textures(
        &mut self,
        sections: Option<&[IVec3]>,
        mode: TextureResolveMode,
        progress: Option<mtk_core::ProgressCallback>,
    ) -> bool {
        let Some(textures) = self.block_textures.as_mut() else {
            return false;
        };
        let existing = self.config.atlas_address_map.as_deref().cloned();
        let mut atlas = existing.clone().unwrap_or_default();
        let outcome = textures.prepare(&mut self.storage, &mut atlas, sections, mode, progress);

        // Publishing rule mirrors the pre-provider behaviour: a world that already has an atlas
        // map gets the provider's sprites (including the pinned banner slots) merged in, while a
        // world without an atlas map only gains a map when a real dynamic sprite appeared —
        // otherwise `atlas_address_map: None` would silently become a dynamic-only map.
        if outcome.atlas_changed && (existing.is_some() || outcome.added) {
            self.config.atlas_address_map = Some(Arc::new(atlas));
        }
        outcome.added
    }

    /// Creates a new `VoxelWorld` with empty storage.
    pub fn new(
        config: Option<MesherConfig>,
        culler: Option<FaceCuller>,
        model_db: Option<Arc<BakedModelDatabase>>,
    ) -> Self {
        Self {
            storage: VoxelStorage::new(),
            config: config.unwrap_or_default(),
            culler: culler.unwrap_or_default(),
            model_db,
            num_threads: None,
            section_mesh_cache: HashMap::new(),
            known_non_empty_sections: HashSet::new(),
            world_mesh: None,
            used_chunk_ids: Vec::new(),
            last_profile: None,
            block_textures: None,
        }
    }

    /// Creates a `VoxelWorld` taking ownership of an existing `VoxelStorage`.
    pub fn from_storage(
        storage: VoxelStorage,
        config: Option<MesherConfig>,
        culler: Option<FaceCuller>,
        model_db: Option<Arc<BakedModelDatabase>>,
    ) -> Self {
        Self {
            storage,
            config: config.unwrap_or_default(),
            culler: culler.unwrap_or_default(),
            model_db,
            num_threads: None,
            section_mesh_cache: HashMap::new(),
            known_non_empty_sections: HashSet::new(),
            world_mesh: None,
            used_chunk_ids: Vec::new(),
            last_profile: None,
            block_textures: None,
        }
    }

    /// Returns the configured worker thread count.
    pub fn num_threads(&self) -> Option<usize> {
        self.num_threads
    }

    /// Updates or replaces the prebaked model database.
    pub fn set_model_db(&mut self, model_db: Option<Arc<BakedModelDatabase>>) {
        self.model_db = model_db;
    }

    /// Sets or replaces the procedural banner baker for multi-layer composite banners.
    ///
    /// Forwarded to the active [`BlockEntityTextureProvider`]; without one there is nothing to
    /// bake banners into, so the call is a no-op.
    pub fn set_banner_baker(&mut self, banner_baker: mtk_texture::BannerBaker) {
        if let Some(textures) = self.block_textures.as_mut() {
            textures.set_banner_baker(banner_baker);
        }
    }

    /// Updates mesher configuration.
    pub fn set_config(&mut self, config: MesherConfig) {
        self.config = config;
        if let Some(textures) = self.block_textures.as_mut() {
            textures.invalidate_atlas_registration();
        }
    }

    /// Returns `true` if all geometry- and shading-affecting meshing options match `other` (and
    /// optionally CTM enabled state), meaning incremental dirty-region rebuilds can safely reuse
    /// cached sections.
    pub fn matches_meshing_config(&self, other: &MesherConfig, enable_ctm: Option<bool>) -> bool {
        if !self.config.meshing_options_equal(other) {
            return false;
        }
        if let Some(expected_ctm) = enable_ctm {
            if self.config.ctm_solver.is_some() != expected_ctm {
                return false;
            }
        }
        true
    }

    /// Returns the configured origin anchor.
    #[inline]
    pub fn origin_anchor(&self) -> mtk_voxel_storage::OriginAnchor {
        self.config.origin_anchor
    }

    /// Resolves the active origin anchor in Minecraft world coordinates `[x, y, z]`.
    pub fn resolved_origin_anchor(&self) -> [f32; 3] {
        match self.config.origin_anchor {
            mtk_voxel_storage::OriginAnchor::FixedWorld(pos) => pos,
            mtk_voxel_storage::OriginAnchor::BoundsBottomCenter => {
                let bounds = self.config.selection_bounds.or_else(|| {
                    let (min_x, min_y, min_z, sz_x, sz_y, sz_z) = self.storage.get_bounds();
                    (sz_x > 0 && sz_y > 0 && sz_z > 0)
                        .then_some(([min_x, min_y, min_z], [sz_x, sz_y, sz_z]))
                });
                self.config.origin_anchor.resolve(bounds)
            }
        }
    }

    /// Updates the world's origin anchor. Invalidates section caches only when the resolved
    /// world coordinate changes. Returns `true` if the resolved anchor coordinate changed.
    pub fn set_origin_anchor(&mut self, anchor: mtk_voxel_storage::OriginAnchor) -> bool {
        let old_resolved = self.resolved_origin_anchor();
        self.config.origin_anchor = anchor;
        if matches!(anchor, mtk_voxel_storage::OriginAnchor::BoundsBottomCenter) {
            let (min_x, min_y, min_z, sz_x, sz_y, sz_z) = self.storage.get_bounds();
            self.config.selection_bounds = (sz_x > 0 && sz_y > 0 && sz_z > 0)
                .then_some(([min_x, min_y, min_z], [sz_x, sz_y, sz_z]));
        }
        let new_resolved = self.resolved_origin_anchor();
        if old_resolved != new_resolved {
            self.section_mesh_cache.clear();
            self.known_non_empty_sections.clear();
            self.world_mesh = None;
            self.used_chunk_ids.clear();
            self.storage.mark_all_sections_dirty();
            true
        } else {
            false
        }
    }

    /// Sets the active 3D selection bounding box.
    ///
    /// When the resolved origin anchor shifts (e.g. `OriginAnchor::BoundsBottomCenter` moves on
    /// resize), clears `section_mesh_cache` to re-center all sections. When the anchor stays fixed
    /// (e.g. `OriginAnchor::FixedWorld`), preserves cached meshes for unchanged interior sections
    /// and marks pruned/boundary sections dirty for incremental updates.
    pub fn set_bounds(
        &mut self,
        min_x: i32,
        min_y: i32,
        min_z: i32,
        size_x: i32,
        size_y: i32,
        size_z: i32,
    ) -> bool {
        let old_resolved = self.resolved_origin_anchor();
        let bounds_changed = self
            .storage
            .set_bounds(min_x, min_y, min_z, size_x, size_y, size_z);
        let new_bounds = (size_x > 0 && size_y > 0 && size_z > 0)
            .then_some(([min_x, min_y, min_z], [size_x, size_y, size_z]));
        self.config.selection_bounds = new_bounds;
        let new_resolved = self.resolved_origin_anchor();

        if old_resolved != new_resolved {
            self.section_mesh_cache.clear();
            self.known_non_empty_sections.clear();
            self.world_mesh = None;
            self.used_chunk_ids.clear();
            self.storage.mark_all_sections_dirty();
        } else if bounds_changed {
            // Fixed-anchor fast path: retain cached section meshes for unchanged interior
            // sections. Mark any pruned previously-cached/known sections dirty so incremental
            // rebuilders (`rebuild_dirty*` / `rebuild_dirty_regions`) evict them cleanly and
            // report emptied regions to the host.
            let pruned_coords: Vec<IVec3> = self
                .section_mesh_cache
                .keys()
                .chain(self.known_non_empty_sections.iter())
                .copied()
                .filter(|coord| !self.storage.sections.contains_key(coord))
                .collect();
            for coord in pruned_coords {
                self.storage.dirty_sections.insert(coord);
            }
            self.world_mesh = None;
            self.used_chunk_ids.clear();
        }
        bounds_changed
    }

    /// Returns the active or calculated bounding box: `(min_x, min_y, min_z, size_x, size_y, size_z)`.
    pub fn get_bounds(&self) -> (i32, i32, i32, i32, i32, i32) {
        self.storage.get_bounds()
    }

    /// Gets the blockstate identifier string at world coordinate `(x, y, z)`.
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> &str {
        self.storage.get_block(x, y, z)
    }

    /// Sets the blockstate at world coordinate `(x, y, z)` and marks affected sections dirty.
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, state: &str, biome: Option<&str>) -> bool {
        self.storage.set_block(x, y, z, state, biome)
    }

    /// Ingests a single 16x16x16 chunk section snapshot.
    pub fn set_section_snapshot(
        &mut self,
        sec_x: i32,
        sec_y: i32,
        sec_z: i32,
        start_x: i32,
        start_y: i32,
        start_z: i32,
        size_x: i32,
        size_y: i32,
        size_z: i32,
        palette: &[String],
        grid_indices: &[u16],
        biome_palette: Option<&[String]>,
        biome_indices: Option<&[u16]>,
    ) {
        self.storage.set_section_snapshot(
            sec_x,
            sec_y,
            sec_z,
            start_x,
            start_y,
            start_z,
            size_x,
            size_y,
            size_z,
            palette,
            grid_indices,
            biome_palette,
            biome_indices,
        );
    }

    /// Applies a batch of block delta modifications.
    pub fn apply_delta_update(
        &mut self,
        min_x: i32,
        min_y: i32,
        min_z: i32,
        changes: &[(i32, i32, i32, &str)],
    ) -> Vec<(i32, i32, i32, String, String)> {
        self.storage
            .apply_delta_update(min_x, min_y, min_z, changes)
    }

    /// Ingests chunk sections from an abstract `VoxelSource` provider (Anvil save,
    /// Litematica schematic, structure NBT, or procedural generator).
    pub fn ingest_from_source<S: VoxelSource + ?Sized>(
        &mut self,
        source: &mut S,
        sections: Option<&[IVec3]>,
    ) -> Result<usize, VoxelError> {
        ingest_from_source(source, &mut self.storage, sections)
    }

    /// Exports manifest metadata (bounds, generation, known empty sections) as JSON.
    #[cfg(feature = "serde")]
    pub fn export_manifest_metadata(&self) -> serde_json::Value {
        self.storage.export_manifest_metadata()
    }

    /// Imports manifest metadata from JSON to restore persistent scene state.
    #[cfg(feature = "serde")]
    pub fn import_manifest_metadata(&mut self, data: &serde_json::Value) -> bool {
        let ok = self.storage.import_manifest_metadata(data);
        if ok {
            self.sync_selection_bounds();
        }
        ok
    }

    /// Synchronizes selection bounds with storage and invalidates cached meshes only if the
    /// resolved origin anchor actually moves.
    fn sync_selection_bounds(&mut self) {
        let (min_x, min_y, min_z, sz_x, sz_y, sz_z) = self.storage.get_bounds();
        if sz_x > 0 && sz_y > 0 && sz_z > 0 {
            let new_bounds = Some(([min_x, min_y, min_z], [sz_x, sz_y, sz_z]));
            if self.config.selection_bounds != new_bounds {
                let old_resolved = self.config.resolved_anchor();
                self.config.selection_bounds = new_bounds;
                let new_resolved = self.config.resolved_anchor();
                if old_resolved != new_resolved {
                    self.section_mesh_cache.clear();
                    self.known_non_empty_sections.clear();
                    self.world_mesh = None;
                    self.used_chunk_ids.clear();
                    self.storage.mark_all_sections_dirty();
                }
            }
        }
    }

    /// Returns a reference to the assembled unified world mesh, if available.
    pub fn get_world_mesh(&self) -> Option<&MeshData> {
        self.world_mesh.as_ref()
    }

    /// Takes ownership of the cached unified world mesh without cloning it.
    pub fn take_world_mesh(&mut self) -> Option<MeshData> {
        self.world_mesh.take()
    }

    /// Returns a reference to the cached section meshes.
    pub fn get_section_cache(&self) -> &HashMap<IVec3, Arc<MeshData>> {
        &self.section_mesh_cache
    }

    /// Returns `true` when this world already tracks geometry state from a prior meshing pass
    /// (either via `section_mesh_cache` or rolling `known_non_empty_sections`).
    pub fn has_known_mesh_state(&self) -> bool {
        !self.known_non_empty_sections.is_empty() || !self.section_mesh_cache.is_empty()
    }

    /// Marks every currently non-empty storage section as known to have host-side geometry and
    /// clears dirty flags. Used by Live Sync 0ms reconnect (`VerifiedSkipRebuild`) so subsequent
    /// fixed-anchor selection resizes can immediately take the incremental region rebuild path.
    pub fn mark_storage_sections_known(&mut self) {
        self.known_non_empty_sections.clear();
        self.known_non_empty_sections
            .extend(self.storage.get_all_non_empty_sections());
        self.storage.clear_dirty_sections();
    }

    /// Returns the exact slice of Atlas Chunk IDs actually referenced by the current world mesh.
    pub fn used_chunk_ids(&self) -> &[u32] {
        &self.used_chunk_ids
    }

    /// Extracts an unculled point cloud representation of the current world geometry.
    pub fn to_point_cloud(&self) -> VoxelPointCloud {
        self.storage.to_point_cloud(&self.config.to_transform())
    }

    /// Reconstructs world storage from a point cloud and clears cached meshes.
    pub fn load_from_point_cloud(&mut self, point_cloud: &VoxelPointCloud) {
        self.storage.load_from_point_cloud(point_cloud);
        self.section_mesh_cache.clear();
        self.known_non_empty_sections.clear();
        self.world_mesh = None;
        self.used_chunk_ids.clear();
        self.sync_selection_bounds();
    }

    /// Replaces the underlying `VoxelStorage` in-place without cloning its sections,
    /// resetting cached meshes and synchronizing selection bounds.
    pub fn replace_storage(&mut self, storage: VoxelStorage) {
        self.storage = storage;
        self.section_mesh_cache.clear();
        self.known_non_empty_sections.clear();
        self.world_mesh = None;
        self.used_chunk_ids.clear();
        self.sync_selection_bounds();
    }

    /// Drops cached section and world meshes to reclaim memory without marking `storage` dirty.
    pub fn clear_section_mesh_cache(&mut self) {
        self.section_mesh_cache.clear();
        self.known_non_empty_sections.clear();
        self.world_mesh = None;
        self.used_chunk_ids.clear();
    }

    /// Clears the cached section meshes and unified world mesh, and marks all storage sections dirty.
    ///
    /// Used when assets (Atlas, Models, Biomes) or mesher configurations change dynamically,
    /// ensuring subsequent remeshing rebuilds all chunk sections with the updated definitions.
    pub fn clear_cache(&mut self) {
        self.section_mesh_cache.clear();
        self.known_non_empty_sections.clear();
        self.world_mesh = None;
        self.used_chunk_ids.clear();
        self.storage.mark_all_sections_dirty();
    }

    /// Hot-reloads asset databases (model DB, atlas address map, biome resolver)
    /// and purges all cached section meshes so that future meshing immediately reflects new assets.
    pub fn hot_reload_assets(
        &mut self,
        model_db: Option<Arc<BakedModelDatabase>>,
        atlas_map: Option<Arc<mtk_texture::AtlasAddressMap>>,
        biome_resolver: Option<Arc<mtk_material::BiomeResolver>>,
    ) {
        self.model_db = model_db;
        self.config.atlas_address_map = atlas_map;
        self.config.biome_resolver = biome_resolver;
        if let Some(textures) = self.block_textures.as_mut() {
            textures.invalidate_atlas_registration();
        }
        self.clear_cache();
    }

    /// Clears all sections, cache, and world mesh.
    pub fn clear(&mut self) {
        self.storage.clear();
        self.section_mesh_cache.clear();
        self.known_non_empty_sections.clear();
        self.world_mesh = None;
        self.used_chunk_ids.clear();
    }

    /// Gets the block entity at world coordinate (x, y, z), if any.
    pub fn get_block_entity(&self, x: i32, y: i32, z: i32) -> Option<&mtk_model::BlockEntityData> {
        self.storage.get_block_entity(x, y, z)
    }

    /// Sets or removes the block entity at world coordinate (x, y, z).
    pub fn set_block_entity(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        data: Option<mtk_model::BlockEntityData>,
    ) {
        self.storage.set_block_entity(x, y, z, data);
    }
}

impl Default for VoxelWorld {
    fn default() -> Self {
        Self::new(None, None, None)
    }
}

#[cfg(test)]
mod region_tests;
