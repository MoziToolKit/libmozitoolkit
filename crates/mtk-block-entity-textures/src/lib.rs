//! # Runtime textures for block entities
//!
//! Production implementation of [`mtk_voxel::BlockEntityTextureProvider`]: scans block entities
//! (player skulls, composite banners), resolves skins through the memory/disk/network tiers,
//! bakes banner images, and registers the results into a dynamic atlas.
//!
//! This lives outside `mtk-voxel` on purpose: `ARCHITECTURE_2.0` forbids L0 from owning network
//! access, disk caches and texture baking. Hosts (`mtk-py`, the live-sync client) construct this
//! and inject it into a [`VoxelWorld`](mtk_voxel::VoxelWorld).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use glam::IVec3;

use mtk_core::{ProgressCallback, ProgressThrottler};
use mtk_model::skull::SkullKind;
use mtk_model::BlockEntityData;
use mtk_resource::skin::{
    candidate_skin_urls, clean_player_name, clean_uuid, derive_skin_key, is_valid_player_skin_png,
    SkinResolver,
};
use mtk_texture::{AtlasAddressMap, BannerBaker, DynamicAtlasManager};
use mtk_voxel::{
    BlockEntityTextureProvider, PendingSkinRequest, SkinResolvedCallback, TexturePrepareOutcome,
    TextureResolveMode, VoxelStorage,
};

/// Runtime block-entity and filled-map textures: separate dynamic atlases (64×64 entities
/// at `0xFFF0..=0xFFFF` and 128×128 filled maps at `0xFFE0..=0xFFEF`), skin resolver, and banner baker.
pub struct BlockEntityTextures {
    manager: DynamicAtlasManager,
    map_manager: DynamicAtlasManager,
    /// FNV-1a 64-bit hashes of the last blitted RGBA8 buffer per `map_id`, enabling
    /// in-place slot updates when a live-synced map's pixels change.
    map_hashes: HashMap<i32, u64>,
    skin_resolver: SkinResolver,
    banner_baker: BannerBaker,
    on_resolved: Option<SkinResolvedCallback>,
    allow_network: bool,
    /// Whether the current atlas allocation has been merged into the world's address map yet.
    /// Pinned banner slots exist from construction, so the first `prepare` must register them
    /// even when no new sprite was added.
    registered: bool,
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

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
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

/// One skull that needs a network fetch, grouped by its primary key.
struct UnresolvedSkull {
    primary: String,
    aliases: Vec<String>,
    skin_url: Option<String>,
    uuid: Option<String>,
    name: Option<String>,
    sec_coords: Vec<IVec3>,
}

fn local_to_world(sec_coord: IVec3, local_idx: u16) -> (i32, i32, i32) {
    (
        sec_coord.x * 16 + (((local_idx >> 8) & 15) as i32),
        sec_coord.y * 16 + (((local_idx >> 4) & 15) as i32),
        sec_coord.z * 16 + ((local_idx & 15) as i32),
    )
}

fn collect_skull_aliases(key: &str, name: Option<&str>, uuid: Option<&str>) -> Vec<String> {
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

fn is_in_static_atlas(atlas: &AtlasAddressMap, key: &str) -> bool {
    atlas
        .resolve_texture_key(key)
        .map(|loc| loc.chunk_id < mtk_core::constants::atlas::DEFAULT_DYNAMIC_MAPS_CHUNK_ID)
        .unwrap_or(false)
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
        let owned_coords;
        let coords: &[IVec3] = match sections {
            Some(coords) => coords,
            None => {
                owned_coords = storage.sections.keys().copied().collect::<Vec<_>>();
                &owned_coords
            }
        };

        let mut newly_added = false;
        let mut newly_added_slots: HashSet<(u16, u16)> = HashSet::new();
        let mut dirty_coords: Vec<IVec3> = Vec::new();
        let mut uncached: HashMap<String, UnresolvedSkull> = HashMap::new();

        for &sec_coord in coords {
            let Some(section) = storage.sections.get(&sec_coord) else {
                continue;
            };
            let section_entities = section
                .block_entities
                .iter()
                .flat_map(|(&local_idx, entity)| {
                    let pos = local_to_world(sec_coord, local_idx);
                    flatten_block_entity(entity).map(move |e| (pos, e))
                })
                .chain(section.static_entities.iter().filter_map(|se| {
                    se.embedded_block_entity()
                        .map(|entity| ((se.block_pos[0], se.block_pos[1], se.block_pos[2]), entity))
                }));

            for ((wx, wy, wz), entity) in section_entities {
                if storage.has_explicit_bounds && !storage.contains(wx, wy, wz) {
                    continue;
                }

                match entity {
                    BlockEntityData::Skull { kind, profile, .. } if *kind == SkullKind::Player => {
                        let (skin_url, uuid, name) = match profile {
                            Some(profile) => (
                                profile.skin_url.as_deref(),
                                profile.id.as_deref(),
                                profile.name.as_deref(),
                            ),
                            None => (None, None, None),
                        };
                        if skin_url.is_none() && uuid.is_none() && name.is_none() {
                            continue;
                        }

                        let key = derive_skin_key(skin_url, uuid, name);
                        let hash = self.skin_resolver.resolve_skin_hash(skin_url, uuid, name);
                        let primary = hash.clone().unwrap_or_else(|| key.clone());

                        if is_in_static_atlas(atlas, &primary) || is_in_static_atlas(atlas, &key) {
                            continue;
                        }

                        let aliases = collect_skull_aliases(&key, name, uuid);
                        let existing_target = if self.manager.contains_key(&primary) {
                            Some(primary.as_str())
                        } else {
                            aliases
                                .iter()
                                .map(String::as_str)
                                .find(|a| !a.is_empty() && self.manager.contains_key(a))
                        };

                        if let Some(target) = existing_target {
                            let target_owned = target.to_string();
                            let mut alias_added = false;
                            for alias in &aliases {
                                if !alias.is_empty() && !self.manager.contains_key(alias) {
                                    self.manager.add_alias(alias, &target_owned);
                                    alias_added = true;
                                }
                            }
                            if alias_added {
                                newly_added = true;
                                dirty_coords.push(sec_coord);
                            } else if self
                                .manager
                                .get_location(&target_owned)
                                .is_some_and(|loc| newly_added_slots.contains(&loc))
                            {
                                dirty_coords.push(sec_coord);
                            }
                            continue;
                        }

                        if let Some(png) =
                            self.skin_resolver.try_resolve_cached(skin_url, uuid, name)
                        {
                            let alias_refs: Vec<&str> =
                                aliases.iter().map(String::as_str).collect();
                            if self
                                .manager
                                .add_skin_png_with_aliases(&primary, &alias_refs, &png)
                                .is_ok()
                            {
                                newly_added = true;
                                if let Some(loc) = self.manager.get_location(&primary) {
                                    newly_added_slots.insert(loc);
                                }
                                dirty_coords.push(sec_coord);
                            }

                            if mode == TextureResolveMode::Cached {
                                // Keep the cached skin usable now, but refresh it if the remote
                                // texture changed since it was cached.
                                let callback = self.on_resolved.clone();
                                self.skin_resolver.check_and_queue_online_validation(
                                    uuid.map(str::to_string),
                                    name.map(str::to_string),
                                    move |finished, _png| {
                                        if let Some(callback) = &callback {
                                            callback.call(finished);
                                        }
                                    },
                                );
                            }
                        } else {
                            let entry = uncached.entry(primary.clone()).or_insert_with(|| {
                                UnresolvedSkull {
                                    primary,
                                    aliases: Vec::new(),
                                    skin_url: skin_url.map(str::to_string),
                                    uuid: uuid.map(str::to_string),
                                    name: name.map(str::to_string),
                                    sec_coords: Vec::new(),
                                }
                            });
                            for alias in aliases {
                                if !entry.aliases.contains(&alias) {
                                    entry.aliases.push(alias);
                                }
                            }
                            if !entry.sec_coords.contains(&sec_coord) {
                                entry.sec_coords.push(sec_coord);
                            }
                        }
                    }
                    BlockEntityData::Banner {
                        base_color,
                        patterns,
                    } => {
                        let key =
                            mtk_model::banner::banner_texture_identifier(base_color, patterns);
                        if is_in_static_atlas(atlas, &key) || self.manager.contains_key(&key) {
                            continue;
                        }
                        let pattern_pairs: Vec<(&str, &str)> = patterns
                            .iter()
                            .map(|p| (p.pattern.as_str(), p.color.as_str()))
                            .collect();
                        let baked = self.banner_baker.bake(base_color, &pattern_pairs);
                        let (chunk_id, slot) = self.manager.allocate_slot(&key);
                        if self
                            .manager
                            .blit_skin_rgba(
                                chunk_id,
                                slot,
                                &baked.pixels,
                                baked.width,
                                baked.height,
                            )
                            .is_ok()
                        {
                            newly_added = true;
                            dirty_coords.push(sec_coord);
                        }
                    }
                    _ => {}
                }
            }
        }

        // Reconcile any entries queued in `uncached` before a later section in the same pass
        // allocated a matching slot (section iteration order is arbitrary).
        uncached.retain(|_, item| {
            let target = if self.manager.contains_key(&item.primary) {
                Some(item.primary.clone())
            } else {
                item.aliases
                    .iter()
                    .find(|a| !a.is_empty() && self.manager.contains_key(a))
                    .cloned()
            };
            if let Some(target_key) = target {
                for alias in &item.aliases {
                    if !alias.is_empty() && !self.manager.contains_key(alias) {
                        self.manager.add_alias(alias, &target_key);
                        newly_added = true;
                    }
                }
                dirty_coords.extend(item.sec_coords.iter().copied());
                false
            } else {
                true
            }
        });

        if !uncached.is_empty() {
            match mode {
                TextureResolveMode::Blocking => {
                    let total = uncached.len();
                    let throttler =
                        ProgressThrottler::new("resolving_player_skins", total, progress)
                            .with_prefix("Resolving player head skins");
                    let items: Vec<UnresolvedSkull> = uncached.into_values().collect();
                    let resolver = self.skin_resolver.clone();

                    #[cfg(feature = "parallel")]
                    let fetched: Vec<(UnresolvedSkull, Option<Vec<u8>>)> = {
                        use rayon::prelude::*;
                        mtk_core::threading::install(|| {
                            items
                                .into_par_iter()
                                .map(|item| {
                                    let png = resolver.resolve_skin_png(
                                        item.skin_url.as_deref(),
                                        item.uuid.as_deref(),
                                        item.name.as_deref(),
                                    );
                                    throttler.inc();
                                    (item, png)
                                })
                                .collect()
                        })
                    };

                    #[cfg(not(feature = "parallel"))]
                    let fetched: Vec<(UnresolvedSkull, Option<Vec<u8>>)> = items
                        .into_iter()
                        .map(|item| {
                            let png = resolver.resolve_skin_png(
                                item.skin_url.as_deref(),
                                item.uuid.as_deref(),
                                item.name.as_deref(),
                            );
                            throttler.inc();
                            (item, png)
                        })
                        .collect();

                    for (item, maybe_png) in fetched {
                        let Some(png) = maybe_png else {
                            continue;
                        };
                        let alias_refs: Vec<&str> =
                            item.aliases.iter().map(String::as_str).collect();
                        if self
                            .manager
                            .add_skin_png_with_aliases(&item.primary, &alias_refs, &png)
                            .is_ok()
                        {
                            newly_added = true;
                            dirty_coords.extend(item.sec_coords);
                        }
                    }
                }
                TextureResolveMode::Cached => {
                    // Never stall the mesher: fetch in the background and let the host re-mesh
                    // when the callback fires.
                    for item in uncached.into_values() {
                        let callback = self.on_resolved.clone();
                        self.skin_resolver.queue_fetch_background(
                            item.skin_url,
                            item.uuid,
                            item.name,
                            move |finished, maybe_png| {
                                if maybe_png.is_some() {
                                    if let Some(callback) = &callback {
                                        callback.call(finished);
                                    }
                                }
                            },
                        );
                    }
                }
            }
        }

        // Register or in-place update decoded 128×128 filled maps into the dedicated map dynamic atlas (0xFFE0..=0xFFEF).
        for (&map_id, rgba8) in storage.filled_maps() {
            if rgba8.len() != 128 * 128 * 4 {
                continue;
            }
            let key = mtk_core::constants::atlas::dynamic_map_texture_key(map_id);
            let hash = fnv1a_64(rgba8);
            if self.map_hashes.get(&map_id) == Some(&hash) && self.map_manager.contains_key(&key) {
                continue;
            }
            let (chunk_id, slot_idx) = self
                .map_manager
                .get_location(&key)
                .unwrap_or_else(|| self.map_manager.allocate_slot(&key));
            if self
                .map_manager
                .blit_skin_rgba(chunk_id, slot_idx, rgba8, 128, 128)
                .is_ok()
            {
                self.map_hashes.insert(map_id, hash);
                newly_added = true;
                for &sec_coord in coords {
                    let Some(section) = storage.sections.get(&sec_coord) else {
                        continue;
                    };
                    let refs_map = section.static_entities.iter().any(|se| {
                        matches!(
                            &se.kind,
                            mtk_model::StaticEntityKind::ItemFrame {
                                item: Some(item), ..
                            } if item.map_id == Some(map_id)
                        )
                    });
                    if refs_map {
                        dirty_coords.push(sec_coord);
                    }
                }
            }
        }

        for coord in dirty_coords {
            storage.dirty_sections.insert(coord);
        }

        if newly_added {
            self.registered = false;
        }
        let atlas_changed = !self.registered;
        if atlas_changed {
            self.manager.register_to_address_map(atlas);
            self.map_manager.register_to_address_map(atlas);
            self.registered = true;
        }
        TexturePrepareOutcome {
            added: newly_added,
            atlas_changed,
        }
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
        let mut seen = HashSet::new();
        let mut requests = Vec::new();

        for (&sec_coord, section) in &storage.sections {
            let section_entities = section
                .block_entities
                .iter()
                .flat_map(|(&local_idx, entity)| {
                    let pos = local_to_world(sec_coord, local_idx);
                    flatten_block_entity(entity).map(move |e| (pos, e))
                })
                .chain(section.static_entities.iter().filter_map(|se| {
                    se.embedded_block_entity()
                        .map(|entity| ((se.block_pos[0], se.block_pos[1], se.block_pos[2]), entity))
                }));

            for ((wx, wy, wz), entity) in section_entities {
                if storage.has_explicit_bounds && !storage.contains(wx, wy, wz) {
                    continue;
                }
                let BlockEntityData::Skull {
                    kind,
                    profile: Some(profile),
                    ..
                } = entity
                else {
                    continue;
                };
                if *kind != SkullKind::Player {
                    continue;
                }
                let skin_url = profile.skin_url.as_deref();
                let uuid = profile.id.as_deref();
                let name = profile.name.as_deref();
                if skin_url.is_none() && uuid.is_none() && name.is_none() {
                    continue;
                }

                let key = derive_skin_key(skin_url, uuid, name);
                let hash = self.skin_resolver.resolve_skin_hash(skin_url, uuid, name);
                let primary = hash.unwrap_or_else(|| key.clone());

                if let Some(map) = atlas {
                    if is_in_static_atlas(map, &primary)
                        || is_in_static_atlas(map, &key)
                        || map.resolve_texture_key(&primary).is_some()
                        || map.resolve_texture_key(&key).is_some()
                    {
                        continue;
                    }
                }
                if self.manager.contains_key(&primary)
                    || self.manager.contains_key(&key)
                    || self
                        .skin_resolver
                        .try_resolve_cached(skin_url, uuid, name)
                        .is_some()
                {
                    continue;
                }
                if !seen.insert(key.clone()) {
                    continue;
                }

                let candidate_urls = candidate_skin_urls(skin_url, uuid, name);
                requests.push(PendingSkinRequest {
                    key,
                    skin_url: candidate_urls
                        .first()
                        .filter(|_| skin_url.is_some())
                        .cloned(),
                    uuid: uuid.map(str::to_string),
                    name: name.map(str::to_string),
                    candidate_urls,
                });
            }
        }

        requests
    }

    fn register_memory_skin(
        &mut self,
        storage: &mut VoxelStorage,
        key: &str,
        png: Vec<u8>,
    ) -> bool {
        if !is_valid_player_skin_png(&png) {
            return false;
        }
        self.skin_resolver.register_memory_skin(key, png);

        let normalized_req = clean_player_name(key);
        let normalized_uuid = clean_uuid(key);
        let mut dirty = Vec::new();
        for (&sec_coord, section) in &storage.sections {
            let matches_section = section
                .block_entities
                .values()
                .flat_map(flatten_block_entity)
                .chain(
                    section
                        .static_entities
                        .iter()
                        .filter_map(|se| se.embedded_block_entity()),
                )
                .any(|entity| {
                    let BlockEntityData::Skull {
                        kind,
                        profile: Some(profile),
                        ..
                    } = entity
                    else {
                        return false;
                    };
                    if *kind != SkullKind::Player {
                        return false;
                    }
                    let url = profile.skin_url.as_deref();
                    let uuid = profile.id.as_deref();
                    let name = profile.name.as_deref();
                    let derived = derive_skin_key(url, uuid, name);
                    derived == key
                        || name.is_some_and(|n| clean_player_name(n) == normalized_req)
                        || uuid.is_some_and(|u| clean_uuid(u) == normalized_uuid)
                });
            if matches_section {
                dirty.push(sec_coord);
            }
        }
        for coord in dirty {
            storage.dirty_sections.insert(coord);
        }
        true
    }

    fn invalidate_atlas_registration(&mut self) {
        self.registered = false;
    }
}

fn flatten_block_entity(entity: &BlockEntityData) -> impl Iterator<Item = &BlockEntityData> {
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
