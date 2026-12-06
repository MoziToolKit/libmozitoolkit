//! # Unknown Block Detection & Diagnostics
//!
//! Provides zero-cost scanning of section palettes and point clouds to detect
//! missing/custom block identifiers that lack both model definitions and textures.

use mtk_core::Direction;
use mtk_ctm::extract_block_name;
use mtk_cull::is_non_mesh_placeholder_block;
use mtk_material::MaterialResolver;
use mtk_model::BakedModelDatabase;
use mtk_texture::AtlasAddressMap;
use mtk_voxel_storage::{BlockEntityData, SectionStorage, VoxelPointCloud, VoxelStorage};
use std::collections::{BTreeSet, HashMap, HashSet};

use crate::mesher::heuristic::get_unit_cube_texture_candidates;

/// Determines if a specific blockstate string represents an unknown/missing block
/// that lacks both model definitions and valid atlas textures.
pub fn is_blockstate_unknown(
    state_str: &str,
    model_db: Option<&BakedModelDatabase>,
    atlas: Option<&AtlasAddressMap>,
    custom_aliases: Option<&HashMap<String, Vec<String>>>,
) -> bool {
    if state_str.is_empty()
        || state_str == "minecraft:air"
        || is_non_mesh_placeholder_block(state_str)
    {
        return false;
    }

    // Fluids are handled dynamically by FluidMesher
    let clean = state_str.strip_prefix("minecraft:").unwrap_or(state_str);
    let base = clean.find('[').map_or(clean, |idx| &clean[..idx]);
    let lower = base.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "water" | "flowing_water" | "lava" | "flowing_lava"
    ) {
        return false;
    }

    // Dynamic built-in entity blocks (skulls, banners, decorated pots, copper golem statues) have built-in geometry renderers
    if mtk_model::skull::SkullKind::from_block_name(base).is_some()
        || mtk_model::banner::extract_banner_color_from_state(state_str).is_some()
        || lower == "decorated_pot"
        || lower == "copper_golem_statue"
        || lower.ends_with("_copper_golem_statue")
    {
        return false;
    }

    // 1. Check if model database resolves this state
    if let Some(db) = model_db {
        if db.get(state_str).is_some() || db.get(clean).is_some() || db.get(base).is_some() {
            return false;
        }
    }

    // 2. Check if atlas provides unit-cube texture candidates
    if let Some(map) = atlas {
        let clean_block = extract_block_name(state_str);
        let clean_sub = clean_block
            .strip_prefix("minecraft:")
            .unwrap_or(clean_block);
        let has_texture = Direction::ALL.iter().any(|&dir| {
            let candidates = get_unit_cube_texture_candidates(clean_sub, dir);
            candidates
                .iter()
                .any(|cand| MaterialResolver::resolve(cand, custom_aliases, map).is_some())
        });
        if has_texture {
            return false;
        }
    }

    // If both model and texture are missing, this is an unknown block
    true
}

/// Scans an iterator of unique blockstate strings and returns a sorted, deduplicated
/// list of unknown block identifiers.
pub fn scan_unknown_blockstates<'a, I>(
    states: I,
    model_db: Option<&BakedModelDatabase>,
    atlas: Option<&AtlasAddressMap>,
    custom_aliases: Option<&HashMap<String, Vec<String>>>,
) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut unknown_set = BTreeSet::new();
    for st in states {
        if is_blockstate_unknown(st, model_db, atlas, custom_aliases) {
            let clean = extract_block_name(st);
            unknown_set.insert(clean.to_string());
        }
    }
    unknown_set.into_iter().collect()
}

/// Scans the supplied chunk sections for unknown blockstates lacking both models and textures.
///
/// Cells carrying `BlockEntityData::TransformedBlocks` (whose host cube is suppressed by
/// `SectionMesher`) skip their host blockstate and instead scan each child `layer.block_state`.
pub fn scan_unknown_blocks_in_sections<'a, I>(
    sections: I,
    model_db: Option<&BakedModelDatabase>,
    atlas: Option<&AtlasAddressMap>,
    custom_aliases: Option<&HashMap<String, Vec<String>>>,
) -> Vec<String>
where
    I: IntoIterator<Item = &'a SectionStorage>,
{
    let mut unique_states: HashSet<&str> = HashSet::new();
    for sec in sections {
        let has_transformed = sec
            .block_entities
            .values()
            .any(|be| matches!(be, BlockEntityData::TransformedBlocks { .. }));
        if !has_transformed {
            unique_states.extend(sec.palette.iter().map(String::as_str));
            continue;
        }
        for be in sec.block_entities.values() {
            if let BlockEntityData::TransformedBlocks { layers } = be {
                for layer in layers {
                    unique_states.insert(layer.block_state.as_str());
                }
            }
        }
        for (idx, &pal_idx) in sec.voxels.iter().enumerate() {
            if pal_idx == 0 {
                continue;
            }
            if matches!(
                sec.block_entities.get(&(idx as u16)),
                Some(BlockEntityData::TransformedBlocks { .. })
            ) {
                continue;
            }
            if let Some(state) = sec.palette.get(pal_idx as usize) {
                unique_states.insert(state.as_str());
            }
        }
    }
    scan_unknown_blockstates(unique_states, model_db, atlas, custom_aliases)
}

/// Scans all chunk section palettes in `storage` for unknown blockstates lacking both models and textures.
pub fn scan_unknown_blocks_in_storage(
    storage: &VoxelStorage,
    model_db: Option<&BakedModelDatabase>,
    atlas: Option<&AtlasAddressMap>,
    custom_aliases: Option<&HashMap<String, Vec<String>>>,
) -> Vec<String> {
    scan_unknown_blocks_in_sections(storage.sections.values(), model_db, atlas, custom_aliases)
}

/// Scans `point_cloud`'s block palette for unknown blockstates lacking both models and textures.
pub fn scan_unknown_blocks_in_point_cloud(
    point_cloud: &VoxelPointCloud,
    model_db: Option<&BakedModelDatabase>,
    atlas: Option<&AtlasAddressMap>,
    custom_aliases: Option<&HashMap<String, Vec<String>>>,
) -> Vec<String> {
    if point_cloud.entity_palette.is_empty()
        || point_cloud.entity_indices.len() != point_cloud.state_indices.len()
    {
        let unique_states: HashSet<&str> = point_cloud
            .state_palette
            .iter()
            .map(String::as_str)
            .collect();
        return scan_unknown_blockstates(unique_states, model_db, atlas, custom_aliases);
    }

    let mut skip_host_for_entity = vec![false; point_cloud.entity_palette.len()];
    let mut child_states: Vec<String> = Vec::new();
    let mut any_special = false;

    for (idx, json) in point_cloud.entity_palette.iter().enumerate() {
        if mtk_model::StaticEntityData::from_visual_json(json).is_some() {
            skip_host_for_entity[idx] = true;
            any_special = true;
        } else if let Some(BlockEntityData::TransformedBlocks { layers }) =
            BlockEntityData::from_visual_json(json)
        {
            skip_host_for_entity[idx] = true;
            any_special = true;
            for layer in layers {
                child_states.push(layer.block_state);
            }
        }
    }

    if !any_special {
        let unique_states: HashSet<&str> = point_cloud
            .state_palette
            .iter()
            .map(String::as_str)
            .collect();
        return scan_unknown_blockstates(unique_states, model_db, atlas, custom_aliases);
    }

    let mut unique_states: HashSet<&str> = child_states.iter().map(String::as_str).collect();
    for (&s_idx, &e_idx) in point_cloud
        .state_indices
        .iter()
        .zip(point_cloud.entity_indices.iter())
    {
        if e_idx >= 0
            && skip_host_for_entity
                .get(e_idx as usize)
                .copied()
                .unwrap_or(false)
        {
            continue;
        }
        if s_idx >= 0 {
            if let Some(state) = point_cloud.state_palette.get(s_idx as usize) {
                unique_states.insert(state.as_str());
            }
        }
    }
    scan_unknown_blockstates(unique_states, model_db, atlas, custom_aliases)
}
