//! Pending skin request discovery and host-injected memory skin registration.

use std::collections::HashSet;

use mtk_model::skull::SkullKind;
use mtk_model::BlockEntityData;
use mtk_resource::skin::{
    candidate_skin_urls, clean_player_name, clean_uuid, derive_skin_key, is_valid_player_skin_png,
};
use mtk_texture::AtlasAddressMap;
use mtk_voxel::PendingSkinRequest;
use mtk_voxel_storage::VoxelStorage;

use crate::{flatten_block_entity, is_in_static_atlas, local_to_world, BlockEntityTextures};

impl BlockEntityTextures {
    pub(crate) fn collect_pending_skin_requests(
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
                if profile.inline_skin_png().is_some() {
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

    pub(crate) fn register_memory_skin_for_storage(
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
}
