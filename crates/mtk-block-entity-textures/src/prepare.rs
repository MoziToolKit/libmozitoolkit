//! Block entity (skull, banner) and filled-map atlas preparation for [`BlockEntityTextures`].

use std::collections::{HashMap, HashSet};

use glam::IVec3;

use mtk_core::{ProgressCallback, ProgressThrottler};
use mtk_model::skull::SkullKind;
use mtk_model::BlockEntityData;
use mtk_texture::AtlasAddressMap;
use mtk_voxel::{TexturePrepareOutcome, TextureResolveMode};
use mtk_voxel_storage::VoxelStorage;

use crate::{
    collect_skull_aliases, flatten_block_entity, is_in_static_atlas, local_to_world,
    BlockEntityTextures,
};

/// One skull that needs a network fetch, grouped by its primary key.
struct UnresolvedSkull {
    primary: String,
    aliases: Vec<String>,
    skin_url: Option<String>,
    uuid: Option<String>,
    name: Option<String>,
    sec_coords: Vec<IVec3>,
}

impl BlockEntityTextures {
    pub(crate) fn prepare_textures(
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
                        let Some(profile) = profile else {
                            continue;
                        };
                        let inline_png = profile.inline_skin_png();
                        let skin_url = profile.skin_url.as_deref();
                        let uuid = profile.id.as_deref();
                        let name = profile.name.as_deref();
                        if inline_png.is_none()
                            && skin_url.is_none()
                            && uuid.is_none()
                            && name.is_none()
                        {
                            continue;
                        }

                        let key = profile.skin_key();
                        let hash = if inline_png.is_some() {
                            None
                        } else {
                            self.skin_resolver.resolve_skin_hash(skin_url, uuid, name)
                        };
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

                        // Pure local inline base64 PNG skins resolve immediately without touching
                        // disk caches or outbound network.
                        if let Some(png) = inline_png {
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

                            if mode == TextureResolveMode::Cached && self.allow_network {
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
                        } else if self.allow_network {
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
            if rgba8.len() != mtk_core::MAP_RGBA8_BYTE_LEN {
                continue;
            }
            let key = mtk_core::constants::atlas::dynamic_map_texture_key(map_id);
            let hash = xxhash_rust::xxh64::xxh64(rgba8, 0);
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
}
