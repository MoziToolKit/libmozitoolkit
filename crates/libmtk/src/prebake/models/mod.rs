//! Multi-threaded block model baking for asset precompilation.

mod item_bake;

use std::collections::{BTreeMap, HashMap};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use item_bake::bake_all_item_models;
use mtk_core::{ProgressCallback, ProgressReport, ProgressThrottler};
use mtk_material::MaterialResolver;
use mtk_model::{BakedModelDatabase, BlockModelJson, BlockStateDefinition, ModelBaker};
use mtk_resource::{ResourceLocation, ResourcePackStack};
use mtk_texture::AtlasAddressMap;

use crate::prebake::preload::{preload_model_and_obj_assets, PreloadedModelAssets};
use crate::MtkError;

#[inline]
pub(super) fn is_dynamic_entity_texture(tex: &str) -> bool {
    tex.starts_with("minecraft:banner/")
        || tex.starts_with("banner/")
        || tex.starts_with("minecraft:skin/")
        || tex.starts_with("skin/")
        || tex.starts_with("minecraft:player/")
        || tex.starts_with("player/")
}

/// Resolves an item face texture into static atlas UV coordinates, falling back to the
/// canonical `mozi:fallback` sprite so unmapped item faces never emit raw `[0, 1]` UVs
/// spanning an entire atlas sheet.
#[inline]
pub(super) fn resolve_item_atlas_uv(
    tex: &str,
    atlas: &AtlasAddressMap,
) -> Option<([f32; 4], u16, u32)> {
    let resolved = if tex.starts_with("minecraft:banner/") || tex.starts_with("banner/") {
        MaterialResolver::resolve("minecraft:entity/banner/banner_base", None, atlas)
    } else if tex.starts_with("minecraft:skin/")
        || tex.starts_with("skin/")
        || tex.starts_with("minecraft:player/")
        || tex.starts_with("player/")
    {
        MaterialResolver::resolve("minecraft:entity/player/wide/steve", None, atlas)
    } else {
        MaterialResolver::resolve(tex, None, atlas)
    };
    resolved
        .map(|(_, sp)| (sp.frame_0_uv_bounds, sp.chunk_id, sp.texture_id))
        .or_else(|| {
            atlas
                .lookup_fallback()
                .map(|sp| (sp.frame_0_uv_bounds, sp.chunk_id, sp.texture_id))
        })
}

/// Output of prebaking all blockstates and item models, alongside sparse inherited extra JSON
/// metadata (`model_id -> { key: value }`) for unrecognized / mod-specific fields.
pub(crate) struct PrebakedModels {
    pub database: BakedModelDatabase,
    pub extra_meta: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

/// Prebakes all blockstates discovered across all active resource packs in the stack with physical progress reporting.
pub(crate) fn prebake_all_models_with_progress(
    stack: &ResourcePackStack,
    atlas_map: Option<&AtlasAddressMap>,
    progress_callback: Option<ProgressCallback>,
) -> Result<BakedModelDatabase, MtkError> {
    let preloaded = preload_model_and_obj_assets(stack)?;
    prebake_all_models_with_preloaded(stack, preloaded, atlas_map, progress_callback)
        .map(|out| out.database)
}

/// Prebakes all blockstates and item models reusing an already-scanned `PreloadedModelAssets`.
pub(crate) fn prebake_all_models_with_preloaded(
    stack: &ResourcePackStack,
    preloaded: PreloadedModelAssets,
    atlas_map: Option<&AtlasAddressMap>,
    progress_callback: Option<ProgressCallback>,
) -> Result<PrebakedModels, MtkError> {
    let blockstate_locs = stack.list_all_blockstate_locations();

    if let Some(cb) = progress_callback {
        cb(ProgressReport::new(
            "prebake_models",
            0,
            blockstate_locs.len().max(1),
            "Indexing model definitions...",
        ));
    }

    // 1. Reuse preloaded model JSONs and OBJ/MTL asset store
    let model_cache = preloaded.model_cache;
    let mut item_model_locs = preloaded.item_model_locs;
    let item_definitions = preloaded.item_definitions;
    let mut discovery_failures = preloaded.discovery_failures;
    let obj_assets = preloaded.obj_assets;

    // `get_model` feeds `resolve_hierarchy`, whose callback cannot return an error, so a read
    // failure is parked here and surfaced once the parallel phases finish.
    let read_error: std::sync::Mutex<Option<mtk_resource::ResourceError>> =
        std::sync::Mutex::new(None);

    // Helper closure to look up models with unified candidate paths
    let get_model = |model_id: &str| -> Option<BlockModelJson> {
        if let Some(m) = model_cache.get(model_id) {
            return Some(m.clone());
        }
        for path in ResourceLocation::model_candidate_asset_paths(model_id) {
            if let Some(loc) = ResourceLocation::from_asset_path(&path, "models", "json") {
                if let Some(m) = model_cache.get(&loc.as_string()) {
                    return Some(m.clone());
                }
            }
            match stack.open_asset_raw(&path) {
                Ok(None) => {}
                Ok(Some(bytes)) => {
                    if let Ok(m) = BlockModelJson::from_json_slice(&bytes) {
                        return Some(m);
                    }
                }
                Err(err) => {
                    if let Ok(mut slot) = read_error.lock() {
                        slot.get_or_insert(err);
                    }
                    return None;
                }
            }
        }
        None
    };

    // 2. Pre-resolve all discovered model JSON definitions into an immutable shared map
    type ResolveOutcome =
        Result<(String, std::sync::Arc<mtk_model::ResolvedBlockModel>), (String, &'static str)>;

    let resolve_one = |id: &String, model: &BlockModelJson| -> ResolveOutcome {
        model
            .resolve_hierarchy(id, |parent_id| get_model(parent_id))
            .map(|resolved| (id.clone(), std::sync::Arc::new(resolved)))
            .map_err(|error| {
                // Templates reference variables their children define, so resolving them
                // standalone always fails; only a genuinely broken hierarchy is worth reporting.
                let reason = if matches!(error, mtk_model::ModelError::CircularParentHierarchy(_)) {
                    "circular_parent_hierarchy"
                } else {
                    "unresolved_template"
                };
                (id.clone(), reason)
            })
    };

    #[cfg(feature = "parallel")]
    let resolve_results: Vec<ResolveOutcome> = mtk_core::threading::install(|| {
        model_cache
            .par_iter()
            .map(|(id, model)| resolve_one(id, model))
            .collect()
    });

    #[cfg(not(feature = "parallel"))]
    let resolve_results: Vec<ResolveOutcome> = model_cache
        .iter()
        .map(|(id, model)| resolve_one(id, model))
        .collect();

    let mut resolved_map: HashMap<String, std::sync::Arc<mtk_model::ResolvedBlockModel>> =
        HashMap::with_capacity(resolve_results.len());
    for outcome in resolve_results {
        match outcome {
            Ok(pair) => {
                resolved_map.insert(pair.0, pair.1);
            }
            // Only a circular hierarchy is a real defect; template resolution failures are
            // expected (see `resolve_one`). A blockstate that cannot bake is reported below.
            Err((id, "circular_parent_hierarchy")) if id.contains(':') => {
                discovery_failures.push((id, "circular_parent_hierarchy"))
            }
            Err(_) => {}
        }
    }

    if let Some(err) = read_error
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
    {
        return Err(err.into());
    }

    let shared_resolved = std::sync::Arc::new(resolved_map);

    // 3. Pre-load BlockStateDefinitions for all discovered locations, falling back to lower packs
    //    if an upper (e.g. version-incompatible) pack ships malformed JSON.
    let load_valid_blockstate = |loc: &ResourceLocation,
                                 start_idx: usize|
     -> Result<Option<(usize, BlockStateDefinition)>, MtkError> {
        let path = loc.to_asset_path("blockstates", "json");
        let mut cursor = start_idx;
        while let Some((pack_idx, bytes)) = stack.open_asset_from_index(&path, cursor)? {
            cursor = pack_idx + 1;
            if bytes.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            if let Ok(def) = BlockStateDefinition::from_json_slice(&bytes) {
                return Ok(Some((pack_idx, def)));
            }
        }
        Ok(None)
    };

    let mut blockstate_defs: Vec<(
        ResourceLocation,
        BlockStateDefinition,
        Option<BlockStateDefinition>,
    )> = Vec::new();
    for loc in &blockstate_locs {
        match load_valid_blockstate(loc, 0)? {
            Some((pack_idx, def)) => {
                // Keep the next lower pack's definition (if any) as a per-state fallback when an
                // upper pack's blockstate references incompatible or missing models.
                let fallback_def =
                    load_valid_blockstate(loc, pack_idx + 1)?.map(|(_, lower)| lower);
                blockstate_defs.push((loc.clone(), def, fallback_def));
            }
            None => discovery_failures.push((loc.as_string(), "invalid_blockstate_json")),
        }
    }

    let total_defs = blockstate_defs.len();
    let throttler = ProgressThrottler::new("prebake_models", total_defs.max(1), progress_callback)
        .with_prefix("Baking block models");

    let bake_blockstate_entry = |(loc, def, fallback_def): &(
        ResourceLocation,
        BlockStateDefinition,
        Option<BlockStateDefinition>,
    )|
     -> (
        Vec<(String, mtk_model::BakedVariantGroup)>,
        Vec<(String, &'static str)>,
    ) {
        let states = def.enumerate_all_states(&loc.as_string());
        let mut local_baker =
            ModelBaker::with_shared_resolved(std::sync::Arc::clone(&shared_resolved))
                .with_obj_assets(std::sync::Arc::clone(&obj_assets));
        let mut remap_cache: HashMap<String, Option<([f32; 4], u16, u32)>> = HashMap::new();
        let mut pairs = Vec::new();
        let mut failures: Vec<(String, &'static str)> = Vec::new();
        for state_str in states {
            let parsed_state = mtk_model::BlockState::parse(&state_str).ok();
            let upper_missing_model = parsed_state.as_ref().is_some_and(|bs| {
                mtk_model::BlockStateResolver::resolve_variants(def, bs)
                    .iter()
                    .flat_map(|(matches, _)| matches.iter())
                    .any(|m| {
                        let canonical = mtk_resource::ResourceLocation::parse(&m.model_id)
                            .map(|loc| loc.as_string())
                            .unwrap_or_else(|_| m.model_id.clone());
                        !shared_resolved.contains_key(&canonical)
                            && !shared_resolved.contains_key(&m.model_id)
                            && get_model(&m.model_id).is_none()
                    })
            });
            let baked: Option<mtk_model::BakedVariantGroup> = if upper_missing_model {
                fallback_def.as_ref().and_then(|lower| {
                    local_baker
                        .bake_blockstate_variants(&state_str, Some(lower), |id| get_model(id))
                        .ok()
                })
            } else {
                local_baker
                    .bake_blockstate_variants(&state_str, Some(def), |id| get_model(id))
                    .ok()
                    .or_else(|| {
                        fallback_def.as_ref().and_then(|lower| {
                            local_baker
                                .bake_blockstate_variants(&state_str, Some(lower), |id| {
                                    get_model(id)
                                })
                                .ok()
                        })
                    })
            };
            let Some(mut group) = baked else {
                failures.push((state_str, "bake_failed"));
                continue;
            };
            if let Some(atlas) = atlas_map {
                group.remap_to_atlas_with(|tex| {
                    if is_dynamic_entity_texture(tex) {
                        return None;
                    }
                    if let Some(hit) = remap_cache.get(tex) {
                        *hit
                    } else {
                        let resolved = MaterialResolver::resolve(tex, None, atlas)
                            .map(|(_, sp)| (sp.frame_0_uv_bounds, sp.chunk_id, sp.texture_id));
                        remap_cache.insert(tex.to_string(), resolved);
                        resolved
                    }
                });
                group.update_cull_meta_with_atlas(|tex| {
                    if is_dynamic_entity_texture(tex) {
                        return None;
                    }
                    atlas.resolve_texture_key(tex).map(|sp| sp.is_opaque)
                });
            }
            group.deduplicate_faces();
            pairs.push((state_str, group));
        }
        if pairs.is_empty() {
            if let Some(lower) = fallback_def {
                for lower_state in lower.enumerate_all_states(&loc.as_string()) {
                    let Ok(mut group) =
                        local_baker.bake_blockstate_variants(&lower_state, Some(lower), |id| {
                            get_model(id)
                        })
                    else {
                        continue;
                    };
                    if let Some(atlas) = atlas_map {
                        group.remap_to_atlas_with(|tex| {
                            if is_dynamic_entity_texture(tex) {
                                return None;
                            }
                            if let Some(hit) = remap_cache.get(tex) {
                                *hit
                            } else {
                                let resolved =
                                    MaterialResolver::resolve(tex, None, atlas).map(|(_, sp)| {
                                        (sp.frame_0_uv_bounds, sp.chunk_id, sp.texture_id)
                                    });
                                remap_cache.insert(tex.to_string(), resolved);
                                resolved
                            }
                        });
                        group.update_cull_meta_with_atlas(|tex| {
                            if is_dynamic_entity_texture(tex) {
                                return None;
                            }
                            atlas.resolve_texture_key(tex).map(|sp| sp.is_opaque)
                        });
                    }
                    group.deduplicate_faces();
                    pairs.push((lower_state, group));
                }
                if !pairs.is_empty() {
                    failures.clear();
                }
            }
        }
        throttler.inc();
        (pairs, failures)
    };

    // 4. Bake all states concurrently
    #[cfg(feature = "parallel")]
    let baked_results: Vec<(
        Vec<(String, mtk_model::BakedVariantGroup)>,
        Vec<(String, &'static str)>,
    )> = mtk_core::threading::install(|| {
        blockstate_defs
            .par_iter()
            .map(bake_blockstate_entry)
            .collect()
    });

    #[cfg(not(feature = "parallel"))]
    let baked_results: Vec<(
        Vec<(String, mtk_model::BakedVariantGroup)>,
        Vec<(String, &'static str)>,
    )> = blockstate_defs.iter().map(bake_blockstate_entry).collect();

    let mut baked_pairs: Vec<(String, mtk_model::BakedVariantGroup)> = Vec::new();
    for (pairs, failures) in baked_results {
        baked_pairs.extend(pairs);
        discovery_failures.extend(failures);
    }

    // Abstract item models are not renderable items: inheritance-only templates and `air`.
    // Being referenced as a parent is NOT a reliable signal — real items such as
    // `item/bow` are parents of their own pulling variants — so only explicit names are
    // excluded. Everything else that cannot bake is reported through `bake_failures()`.
    const ABSTRACT_ITEM_MODELS: &[&str] = &[
        "air",
        "generated",
        "handheld",
        "handheld_mace",
        "handheld_rod",
        "spear_in_hand",
    ];
    item_model_locs.retain(|loc| {
        let stem = loc.path.strip_prefix("item/").unwrap_or(&loc.path);
        !(loc.path.starts_with("item/template_")
            || (loc.namespace == "minecraft" && ABSTRACT_ITEM_MODELS.contains(&stem)))
    });

    // 5. Bake all item models
    let total_items = item_model_locs.len();
    let baked_items = bake_all_item_models(
        stack,
        &item_model_locs,
        &shared_resolved,
        &obj_assets,
        atlas_map,
        &get_model,
        progress_callback,
    )?;

    let mut db = BakedModelDatabase::new();
    for (state_str, group) in baked_pairs {
        db.insert_variant_group(state_str, group);
    }
    for (keys, model) in baked_items.pairs {
        for key in keys {
            db.insert(key, model.clone());
        }
    }

    // 4b. Synthesize 1.21.4+ `assets/<ns>/items/*.json` entries (e.g. `player_head`, `*_banner`,
    // `copper_golem_statue`, `*_bed`) whose `models/item/<name>.json` no longer exists.
    super::items::synthesize_item_definitions(
        &item_definitions,
        &mut db,
        &shared_resolved,
        &obj_assets,
        atlas_map,
        &get_model,
    );

    for (key, reason) in discovery_failures.iter().chain(baked_items.failures.iter()) {
        db.push_bake_failure(key.clone(), *reason);
    }
    db.deduplicate_all();

    if let Some(cb) = progress_callback {
        cb(ProgressReport::new(
            "prebake_models",
            total_defs + total_items,
            (total_defs + total_items).max(1),
            format!("Completed baking {} models and items", db.len()),
        ));
        let failures = db.bake_failures();
        if !failures.is_empty() {
            let sample: Vec<&str> = failures
                .iter()
                .take(5)
                .map(|failure| failure.key.as_str())
                .collect();
            cb(ProgressReport::new(
                "prebake_models",
                total_defs + total_items,
                (total_defs + total_items).max(1),
                format!(
                    "{} models could not be baked ({}): {}",
                    failures.len(),
                    if failures.len() > sample.len() {
                        "showing first 5"
                    } else {
                        "complete list"
                    },
                    sample.join(", ")
                ),
            ));
        }
    }

    let mut extra_meta: BTreeMap<String, BTreeMap<String, serde_json::Value>> = BTreeMap::new();
    for (id, resolved) in shared_resolved.iter() {
        if !resolved.extra.is_empty() {
            extra_meta.insert(id.clone(), resolved.extra.clone());
        }
    }

    Ok(PrebakedModels {
        database: db,
        extra_meta,
    })
}

/// Prebakes all blockstates discovered across all active resource packs in the stack.
pub fn prebake_all_models(
    stack: &ResourcePackStack,
    atlas_map: Option<&AtlasAddressMap>,
) -> Result<BakedModelDatabase, MtkError> {
    prebake_all_models_with_progress(stack, atlas_map, None)
}
