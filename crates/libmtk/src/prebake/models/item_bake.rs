use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use mtk_core::{ProgressCallback, ProgressThrottler};
use mtk_model::{
    bake_item_from_png_bytes, BlockModelJson, ItemMeshOptions, ModelBaker, ObjAssetStore,
};
use mtk_resource::{ResourceLocation, ResourcePackStack};
use mtk_texture::AtlasAddressMap;

use super::resolve_item_atlas_uv;
use crate::MtkError;

/// Maps an item model location (`minecraft:item/chest`) to the block model that carries
/// its geometry (`minecraft:block/chest`).
///
/// `builtin/entity` items declare display transforms but no elements; vanilla renders them
/// from block geometry through a block-entity renderer.
fn block_model_id_for_item(loc: &ResourceLocation) -> Option<String> {
    let name = loc.path.strip_prefix("item/")?;
    Some(format!("{}:block/{}", loc.namespace, name))
}

#[inline]
fn open_item_texture_with_meta(
    stack: &ResourcePackStack,
    tex: &str,
) -> Result<Option<(Vec<u8>, Option<mtk_resource::AnimationMetadata>)>, mtk_resource::ResourceError>
{
    let loc = ResourceLocation::parse(tex).unwrap_or_else(|_| ResourceLocation::vanilla(tex));
    let mut candidates = Vec::with_capacity(3);
    candidates.push(loc.to_asset_path("textures", "png"));
    if !loc.path.contains('/') {
        candidates.push(format!(
            "assets/{}/textures/item/{}.png",
            loc.namespace, loc.path
        ));
        candidates.push(format!(
            "assets/{}/textures/block/{}.png",
            loc.namespace, loc.path
        ));
    }
    for candidate in candidates {
        if let Some(bytes) = stack.open_asset_raw(&candidate)? {
            let mcmeta_path = format!("{candidate}.mcmeta");
            let animation = stack.open_asset_raw(&mcmeta_path)?.and_then(|raw| {
                std::str::from_utf8(&raw)
                    .ok()
                    .and_then(mtk_resource::AnimationMetadata::parse_mcmeta_json)
            });
            return Ok(Some((bytes, animation)));
        }
    }
    Ok(None)
}

/// Why one item model produced no geometry.
///
/// A read failure must abort the bake (its own variant); the rest are per-model diagnostics.
enum ItemBakeError {
    Read(mtk_resource::ResourceError),
    Diagnostic { key: String, reason: &'static str },
}

pub(super) struct BakedItemsOutput {
    pub pairs: Vec<(Vec<String>, mtk_model::BakedModel)>,
    pub failures: Vec<(String, &'static str)>,
}

pub(super) fn bake_all_item_models(
    stack: &ResourcePackStack,
    item_model_locs: &[ResourceLocation],
    shared_resolved: &HashMap<String, Arc<mtk_model::ResolvedBlockModel>>,
    obj_assets: &Arc<ObjAssetStore>,
    atlas_map: Option<&AtlasAddressMap>,
    get_model: &(dyn Fn(&str) -> Option<BlockModelJson> + Sync),
    progress_callback: Option<ProgressCallback>,
) -> Result<BakedItemsOutput, MtkError> {
    let total_items = item_model_locs.len();
    let item_throttler =
        ProgressThrottler::new("prebake_items", total_items.max(1), progress_callback)
            .with_prefix("Baking item models");

    let item_mesh_opts = ItemMeshOptions::default();

    let bake_single_item =
        |loc: &ResourceLocation| -> Result<(Vec<String>, mtk_model::BakedModel), ItemBakeError> {
            let canon = loc.as_string();
            let resolved =
                shared_resolved
                    .get(&canon)
                    .ok_or_else(|| ItemBakeError::Diagnostic {
                        key: canon.clone(),
                        reason: "unresolved_model",
                    })?;

            let baked: Option<mtk_model::BakedModel> = if resolved.has_geometry() {
                let baker = ModelBaker::new().with_obj_assets(Arc::clone(obj_assets));
                Some(baker.bake_resolved_model(&canon, resolved))
            } else {
                // 2D sprite items: extrude the layer textures into a flat model.
                let mut combined_model: Option<mtk_model::BakedModel> = None;
                for layer_idx in 0..8 {
                    let layer_key = format!("layer{}", layer_idx);
                    if let Some(tex) = resolved.textures.get(&layer_key) {
                        if let Some((png_bytes, animation)) =
                            open_item_texture_with_meta(stack, tex).map_err(ItemBakeError::Read)?
                        {
                            if let Ok(layer_model) = bake_item_from_png_bytes(
                                &png_bytes,
                                tex,
                                animation.as_ref(),
                                &item_mesh_opts,
                            ) {
                                if let Some(ref mut base) = combined_model {
                                    base.elements.extend(layer_model.elements);
                                } else {
                                    combined_model = Some(layer_model);
                                }
                            }
                        }
                    }
                }

                // `builtin/entity` items (chests, shulker boxes, decorated pots, conduits, ...)
                // declare display transforms but no geometry: vanilla renders them through a
                // block-entity renderer. Bake that geometry and keep the item's own display data,
                // otherwise the item renders with guessed scale and orientation.
                if combined_model.is_none() {
                    if let Some(block_name) = loc.path.strip_prefix("item/") {
                        let raw_state = format!("{}:{}", loc.namespace, block_name);
                        let state = mtk_model::BuiltinModelRegistry::canonical_item_display_state(
                            &raw_state,
                            &std::collections::BTreeMap::new(),
                        );
                        let mut baker = ModelBaker::new().with_obj_assets(Arc::clone(obj_assets));
                        let builtin = baker
                            .bake_blockstate_with_entity(&state, None, None, get_model)
                            .ok()
                            .filter(|model| {
                                !model.elements.is_empty() || !model.obj_faces.is_empty()
                            });
                        if let Some(mut model) = builtin {
                            model.transforms = resolved.transforms.clone();
                            model.gui_light = resolved.gui_light.or(model.gui_light);
                            model.block_state = canon.clone();
                            combined_model = Some(model);
                        }

                        if combined_model.is_none() {
                            if let Some(block_id) = block_model_id_for_item(loc) {
                                if let Some(block_resolved) = shared_resolved.get(&block_id) {
                                    if block_resolved.has_geometry() {
                                        let mut model = ModelBaker::new()
                                            .with_obj_assets(Arc::clone(obj_assets))
                                            .bake_resolved_model(&canon, block_resolved);
                                        model.transforms = resolved.transforms.clone();
                                        model.gui_light =
                                            resolved.gui_light.or(block_resolved.gui_light);
                                        combined_model = Some(model);
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(ref mut model) = combined_model {
                    if resolved.transforms != mtk_model::ItemTransforms::default() {
                        model.transforms = resolved.transforms.clone();
                    }
                    if resolved.gui_light.is_some() {
                        model.gui_light = resolved.gui_light;
                    }
                }
                combined_model
            };

            let mut baked = baked.ok_or_else(|| ItemBakeError::Diagnostic {
                key: canon.clone(),
                reason: if resolved.textures.is_empty() {
                    "no_geometry"
                } else {
                    "no_texture_layers"
                },
            })?;

            if let Some(atlas) = atlas_map {
                baked.remap_to_atlas_with(|tex| resolve_item_atlas_uv(tex, atlas));
            }
            baked.rebuild_face_buckets();
            baked.deduplicate_faces();

            // Only canonical item-model keys. Inserting the bare item name (e.g.
            // `minecraft:chest`) would overwrite the blockstate entry with item geometry
            // and item display data, corrupting block meshing for every block item.
            let keys = vec![loc.as_string(), loc.path.clone()];

            item_throttler.inc();
            Ok((keys, baked))
        };

    #[cfg(feature = "parallel")]
    let item_results: Vec<Result<(Vec<String>, mtk_model::BakedModel), ItemBakeError>> =
        mtk_core::threading::install(|| item_model_locs.par_iter().map(bake_single_item).collect());

    #[cfg(not(feature = "parallel"))]
    let item_results: Vec<Result<(Vec<String>, mtk_model::BakedModel), ItemBakeError>> =
        item_model_locs.iter().map(bake_single_item).collect();

    let mut pairs: Vec<(Vec<String>, mtk_model::BakedModel)> = Vec::new();
    let mut failures: Vec<(String, &'static str)> = Vec::new();
    for result in item_results {
        match result {
            Ok(pair) => pairs.push(pair),
            Err(ItemBakeError::Read(err)) => return Err(err.into()),
            Err(ItemBakeError::Diagnostic { key, reason }) => failures.push((key, reason)),
        }
    }

    Ok(BakedItemsOutput { pairs, failures })
}
