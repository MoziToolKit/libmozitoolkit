// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! # Runtime textures for block entities
//!
//! Production implementation of [`mtk_voxel::BlockEntityTextureProvider`]: scans block entities
//! (player skulls, composite banners) and filled maps, resolves skins through the memory/disk/network
//! tiers, bakes banner images, and registers the results into dedicated dynamic atlases.
//!
//! This lives outside `mtk-voxel` on purpose: `ARCHITECTURE_2.0` forbids L0 from owning network
//! access, disk caches and texture baking. Hosts (`mtk-py`, the live-sync client) construct this
//! and inject it into a [`VoxelWorld`](mtk_voxel::VoxelWorld).

mod prepare;
mod skins;

use std::collections::HashMap;
use std::path::PathBuf;

use glam::IVec3;

use mtk_core::ProgressCallback;
use mtk_model::BlockEntityData;
use mtk_resource::skin::{clean_player_name, clean_uuid, SkinResolver};
use mtk_texture::{AtlasAddressMap, BannerBaker, DynamicAtlasManager};
use mtk_voxel::{
    BlockEntityTextureProvider, PendingSkinRequest, SkinResolvedCallback, TexturePrepareOutcome,
    TextureResolveMode,
};
use mtk_voxel_storage::VoxelStorage;

/// Runtime block-entity and filled-map textures: separate dynamic atlases (64×64 entities
/// at `0xFFF0..=0xFFFF` and 128×128 filled maps at `0xFFE0..=0xFFEF`), skin resolver, and banner baker.
pub struct BlockEntityTextures {
    pub(crate) manager: DynamicAtlasManager,
    pub(crate) map_manager: DynamicAtlasManager,
    /// xxHash64 fingerprints of the last blitted RGBA8 buffer per `map_id`, enabling
    /// in-place slot updates when a live-synced map's pixels change.
    pub(crate) map_hashes: HashMap<i32, u64>,
    pub(crate) skin_resolver: SkinResolver,
    pub(crate) banner_baker: BannerBaker,
    pub(crate) on_resolved: Option<SkinResolvedCallback>,
    allow_network: bool,
    /// Whether the current atlas allocation has been merged into the world's address map yet.
    /// Pinned banner slots exist from construction, so the first `prepare` must register them
    /// even when no new sprite was added.
    pub(crate) registered: bool,
}

impl Default for BlockEntityTextures {
    fn default() -> Self {
        let mut manager = DynamicAtlasManager::default();
        let baker = BannerBaker::default();
        let _ = manager.prewarm_vanilla_banners(Some(baker.base_cloth()));
        Self {
            manager,
            map_manager: DynamicAtlasManager::new_maps(),
            map_hashes: HashMap::new(),
            skin_resolver: SkinResolver::default(),
            banner_baker: baker,
            on_resolved: None,
            allow_network: true,
            registered: false,
        }
    }
}

impl BlockEntityTextures {
    /// Number of allocated dynamic slots (pinned banner slots included).
    pub fn allocated_count(&self) -> usize {
        self.manager.allocated_count()
    }

    /// Number of instantiated dynamic chunks.
    pub fn chunk_count(&self) -> usize {
        self.manager.chunk_count()
    }

    /// Resolves `(chunk_id, slot)` for a key or alias, when allocated.
    pub fn get_location(&self, key: &str) -> Option<(u16, u16)> {
        self.manager.get_location(key)
    }

    /// Registers an in-memory skin by its hash (tests, offline imports).
    pub fn register_memory_skin(&self, hash: &str, png: Vec<u8>) {
        self.skin_resolver.register_memory_skin(hash, png);
    }

    /// Sets the on-disk cache directory for downloaded player skins.
    pub fn set_skin_cache_dir(&mut self, cache_dir: Option<PathBuf>) {
        self.skin_resolver = SkinResolver::new(cache_dir).with_allow_network(self.allow_network);
    }

    /// Enables or disables outbound network requests for player head skins.
    pub fn set_allow_network(&mut self, allow_network: bool) {
        self.allow_network = allow_network;
        self.skin_resolver.set_allow_network(allow_network);
    }

    /// Installs the procedural banner baker used for composite banners.
    pub fn set_banner_baker(&mut self, baker: BannerBaker) {
        let _ = self
            .manager
            .prewarm_vanilla_banners(Some(baker.base_cloth()));
        self.banner_baker = baker;
        self.registered = false;
    }

    /// Registers a callback fired when a background skin download completes.
    pub fn set_skin_resolved_callback(&mut self, callback: SkinResolvedCallback) {
        self.on_resolved = Some(callback);
    }
}

pub(crate) fn local_to_world(sec_coord: IVec3, local_idx: u16) -> (i32, i32, i32) {
    (
        sec_coord.x * 16 + (((local_idx >> 8) & 15) as i32),
        sec_coord.y * 16 + (((local_idx >> 4) & 15) as i32),
        sec_coord.z * 16 + ((local_idx & 15) as i32),
    )
}

pub(crate) fn collect_skull_aliases(
    key: &str,
    name: Option<&str>,
    uuid: Option<&str>,
) -> Vec<String> {
    let mut aliases = vec![key.to_string()];
    if let Some(name) = name {
        let clean = clean_player_name(name);
        if !clean.is_empty() {
            aliases.push(format!("player_{clean}"));
            aliases.push(clean);
        }
    }
    if let Some(uuid) = uuid {
        let clean = clean_uuid(uuid);
        if !clean.is_empty() {
            aliases.push(format!("uuid_{clean}"));
            aliases.push(clean);
        }
    }
    aliases
}

pub(crate) fn is_in_static_atlas(atlas: &AtlasAddressMap, key: &str) -> bool {
    atlas
        .resolve_texture_key(key)
        .map(|loc| loc.chunk_id < mtk_core::constants::atlas::DEFAULT_DYNAMIC_MAPS_CHUNK_ID)
        .unwrap_or(false)
}

pub(crate) fn flatten_block_entity(
    entity: &BlockEntityData,
) -> impl Iterator<Item = &BlockEntityData> {
    let slots: [Option<&BlockEntityData>; 3] = match entity {
        BlockEntityData::Shelf { items, .. } => [
            items[0].as_ref().and_then(|f| f.block_entity.as_ref()),
            items[1].as_ref().and_then(|f| f.block_entity.as_ref()),
            items[2].as_ref().and_then(|f| f.block_entity.as_ref()),
        ],
        other => [Some(other), None, None],
    };
    slots.into_iter().flatten()
}

impl BlockEntityTextureProvider for BlockEntityTextures {
    fn prepare(
        &mut self,
        storage: &mut VoxelStorage,
        atlas: &mut AtlasAddressMap,
        sections: Option<&[IVec3]>,
        mode: TextureResolveMode,
        progress: Option<ProgressCallback>,
    ) -> TexturePrepareOutcome {
        self.prepare_textures(storage, atlas, sections, mode, progress)
    }

    fn atlases(&self) -> Vec<(u16, &[u8])> {
        let mut out = self.manager.all_chunk_buffers();
        out.extend(self.map_manager.all_chunk_buffers());
        out
    }

    fn slots(&self) -> HashMap<String, (u16, u16)> {
        let mut out = self.manager.all_slot_locations();
        out.extend(self.map_manager.all_slot_locations());
        out
    }

    fn set_skin_cache_dir(&mut self, cache_dir: Option<PathBuf>) {
        BlockEntityTextures::set_skin_cache_dir(self, cache_dir);
    }

    fn set_allow_network(&mut self, allow_network: bool) {
        BlockEntityTextures::set_allow_network(self, allow_network);
    }

    fn set_banner_baker(&mut self, baker: BannerBaker) {
        BlockEntityTextures::set_banner_baker(self, baker);
    }

    fn set_skin_resolved_callback(&mut self, callback: SkinResolvedCallback) {
        BlockEntityTextures::set_skin_resolved_callback(self, callback);
    }

    fn pending_skin_requests(
        &self,
        storage: &VoxelStorage,
        atlas: Option<&AtlasAddressMap>,
    ) -> Vec<PendingSkinRequest> {
        self.collect_pending_skin_requests(storage, atlas)
    }

    fn register_memory_skin(
        &mut self,
        storage: &mut VoxelStorage,
        key: &str,
        png: Vec<u8>,
    ) -> bool {
        self.register_memory_skin_for_storage(storage, key, png)
    }

    fn invalidate_atlas_registration(&mut self) {
        self.registered = false;
    }
}
