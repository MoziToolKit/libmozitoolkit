//! # Scene Asset Collector
//!
//! Gathers all blockstates, referenced textures, fluid textures (via `FluidType`),
//! and block entity visuals (skulls, decorated pots, banners) needed by a scene.

use std::collections::{BTreeMap, BTreeSet};

use mtk_model::{
    BakedModelDatabase, BlockEntityData, BuiltinModelRegistry, StaticEntityData, StaticEntityKind,
};
use mtk_voxel::{FluidType, SparseVoxelPayload};

/// Collected asset identifiers needed by the scene.
#[derive(Debug, Default, Clone)]
pub struct NeededSceneAssets {
    /// Texture paths/identifiers needed across all models.
    pub needed_textures: BTreeSet<String>,
    /// Unique blockstates referenced in the sparse voxel grid.
    pub needed_blockstates: BTreeSet<String>,
    /// Relevant tree-shaken CTM rules for this scene.
    pub shaken_ctm_rules: Vec<mtk_resource::CtmRule>,
    /// Relevant tree-shaken painting variant definitions referenced by paintings in this scene.
    pub shaken_painting_variants: BTreeMap<String, serde_json::Value>,
}

/// Collects all unique blockstate strings, textures, CTM rules, and painting variants
/// required to render the scene.
pub fn collect_needed_assets(
    voxels: &SparseVoxelPayload,
    source_models: &BakedModelDatabase,
    source_ctm_rules: Option<&[mtk_resource::CtmRule]>,
    source_painting_variants: Option<&BTreeMap<String, serde_json::Value>>,
) -> NeededSceneAssets {
    let mut needed_textures = BTreeSet::new();
    let mut needed_blockstates = BTreeSet::new();
    let mut shaken_painting_variants = BTreeMap::new();

    // 1. Inspect top-level blockstates (models, builtins, fluids, banners)
    for state in &voxels.state_palette {
        collect_blockstate_assets(
            state,
            source_models,
            &mut needed_blockstates,
            &mut needed_textures,
        );
    }

    // 2. Inspect block entity & static entity visual NBTs for models, textures, and variants
    for entity_json in &voxels.entity_palette {
        if let Some(se) = StaticEntityData::from_visual_json(entity_json) {
            match &se.kind {
                StaticEntityKind::Painting { variant } => {
                    let resolved_asset_id = resolve_and_collect_painting_variant(
                        variant,
                        source_painting_variants,
                        &mut shaken_painting_variants,
                    );
                    needed_textures
                        .insert(StaticEntityData::painting_texture_key(&resolved_asset_id));
                    needed_textures.insert("minecraft:painting/back".to_string());
                }
                StaticEntityKind::ItemFrame {
                    glowing,
                    invisible,
                    item,
                    ..
                } => {
                    let map_id = item.as_ref().and_then(|i| i.map_id);
                    let has_map = map_id.is_some();
                    if let Some(id) = map_id {
                        needed_textures
                            .insert(mtk_core::constants::atlas::dynamic_map_texture_key(id));
                        if !invisible {
                            // `emit_framed_map` uses birch planks for the watertight backing/rim.
                            needed_textures.insert("minecraft:block/birch_planks".to_string());
                        }
                    }
                    if !invisible {
                        let frame_state = match (*glowing, has_map) {
                            (false, false) => "minecraft:item_frame[map=false]",
                            (false, true) => "minecraft:item_frame[map=true]",
                            (true, false) => "minecraft:glow_item_frame[map=false]",
                            (true, true) => "minecraft:glow_item_frame[map=true]",
                        };
                        needed_blockstates.insert(frame_state.to_string());
                        collect_model_textures(frame_state, source_models, &mut needed_textures);
                    }
                    if let Some(framed) = item {
                        collect_framed_item_assets(
                            framed,
                            mtk_model::ItemDisplayContext::Fixed,
                            source_models,
                            &mut needed_blockstates,
                            &mut needed_textures,
                        );
                    }
                }
            }
        } else if let Some(be) = BlockEntityData::from_visual_json(entity_json) {
            collect_block_entity_textures(&be, &mut needed_textures);
            if let BlockEntityData::Shelf { items, .. } = &be {
                for framed in items.iter().flatten() {
                    collect_framed_item_assets(
                        framed,
                        mtk_model::ItemDisplayContext::OnShelf,
                        source_models,
                        &mut needed_blockstates,
                        &mut needed_textures,
                    );
                }
            } else if let BlockEntityData::TransformedBlocks { layers } = &be {
                for layer in layers {
                    collect_blockstate_assets(
                        &layer.block_state,
                        source_models,
                        &mut needed_blockstates,
                        &mut needed_textures,
                    );
                }
            }
        }
    }

    // 3. CTM Tree-shaking: collect rules matching needed blockstates or base textures
    let mut shaken_ctm_rules = Vec::new();
    if let Some(rules) = source_ctm_rules {
        for rule in rules {
            if rule.applies_to_scene(&needed_blockstates, &needed_textures) {
                for tile_loc in rule.tiles.iter().flatten() {
                    needed_textures.insert(tile_loc.to_string());
                }
                shaken_ctm_rules.push(rule.clone());
            }
        }
    }

    NeededSceneAssets {
        needed_textures,
        needed_blockstates,
        shaken_ctm_rules,
        shaken_painting_variants,
    }
}

/// Resolves a painting variant against `source_painting_variants`, tree-shaking the matching
/// entry into `shaken` and returning the `asset_id` used to locate the painting texture.
fn resolve_and_collect_painting_variant(
    variant: &str,
    source_painting_variants: Option<&BTreeMap<String, serde_json::Value>>,
    shaken: &mut BTreeMap<String, serde_json::Value>,
) -> String {
    let Some(map) = source_painting_variants else {
        return variant.to_string();
    };
    let canonical = if variant.contains(':') {
        variant.to_string()
    } else {
        format!("minecraft:{variant}")
    };
    let stripped = canonical.strip_prefix("minecraft:").unwrap_or(&canonical);

    let found = map
        .get_key_value(&canonical)
        .or_else(|| map.get_key_value(variant))
        .or_else(|| map.get_key_value(stripped));

    if let Some((k, val)) = found {
        shaken.insert(k.clone(), val.clone());
        return val
            .get("asset_id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| k.clone());
    }

    variant.to_string()
}

/// Unified blockstate asset collector shared by top-level voxels and `TransformedBlocks` layers.
///
/// Covers `source_models`, `variant_groups`, `BuiltinModelRegistry::bake_block_entity` fallbacks,
/// canonical fluid textures, and default banner textures.
fn collect_blockstate_assets(
    state: &str,
    source_models: &BakedModelDatabase,
    needed_blockstates: &mut BTreeSet<String>,
    needed_textures: &mut BTreeSet<String>,
) {
    needed_blockstates.insert(state.to_string());
    let has_model =
        source_models.get(state).is_some() || source_models.get_variant_group(state).is_some();
    if has_model {
        collect_model_textures(state, source_models, needed_textures);
    } else if let Some(builtin) = BuiltinModelRegistry::bake_block_entity(state, None) {
        collect_baked_model_textures(&builtin, needed_textures);
    }

    let fluid_type = FluidType::from_name(state).or_else(|| {
        if state.contains("waterlogged=true")
            || state.contains("seagrass")
            || state.contains("kelp")
        {
            Some(FluidType::Water)
        } else {
            None
        }
    });
    if let Some(fluid) = fluid_type {
        match fluid {
            FluidType::Water => {
                needed_textures.insert("minecraft:block/water_still".to_string());
                needed_textures.insert("minecraft:block/water_flow".to_string());
            }
            FluidType::Lava => {
                needed_textures.insert("minecraft:block/lava_still".to_string());
                needed_textures.insert("minecraft:block/lava_flow".to_string());
            }
        }
    }

    if let Some(color) = mtk_model::banner::extract_banner_color_from_state(state) {
        needed_textures.insert("minecraft:entity/banner/banner_base".to_string());
        needed_textures.insert(mtk_model::banner::banner_texture_identifier(color, &[]));
    }
}

fn collect_framed_item_assets(
    framed: &mtk_model::FramedItemData,
    context: mtk_model::ItemDisplayContext,
    source_models: &BakedModelDatabase,
    needed_blockstates: &mut BTreeSet<String>,
    needed_textures: &mut BTreeSet<String>,
) {
    let item_key = framed.item_model_key();
    if source_models.get(&item_key).is_some()
        || source_models.get_variant_group(&item_key).is_some()
    {
        needed_blockstates.insert(item_key.clone());
        collect_model_textures(&item_key, source_models, needed_textures);
    } else {
        needed_blockstates.insert(framed.item_id.clone());
        collect_model_textures(&framed.item_id, source_models, needed_textures);
    }
    if let Some(selector) = source_models
        .get(&item_key)
        .and_then(|m| m.item_selector.as_ref())
    {
        if let Some(selected_key) = selector.evaluate(framed, context) {
            if source_models.get(selected_key).is_some()
                || source_models.get_variant_group(selected_key).is_some()
            {
                needed_blockstates.insert(selected_key.to_string());
                collect_model_textures(selected_key, source_models, needed_textures);
            }
        }
    }
    if !framed.block_state_properties.is_empty() {
        let display_state = framed.display_block_state();
        if source_models.get(&display_state).is_some()
            || source_models.get_variant_group(&display_state).is_some()
        {
            needed_blockstates.insert(display_state.clone());
            collect_model_textures(&display_state, source_models, needed_textures);
        }
    }
    if let Some(inner_be) = &framed.block_entity {
        collect_block_entity_textures(inner_be, needed_textures);
    }
}

fn collect_model_textures(
    key: &str,
    source_models: &BakedModelDatabase,
    needed_textures: &mut BTreeSet<String>,
) {
    if let Some(model) = source_models.get(key) {
        collect_baked_model_textures(model, needed_textures);
    }
    if let Some(group) = source_models.get_variant_group(key) {
        for model in &group.models {
            collect_baked_model_textures(model, needed_textures);
        }
    }
}

fn collect_baked_model_textures(
    model: &mtk_model::BakedModel,
    needed_textures: &mut BTreeSet<String>,
) {
    for elem in &model.elements {
        for face in elem.faces.values() {
            if !face.texture.is_empty() {
                needed_textures.insert(face.texture.clone());
            }
        }
    }
    for face in &model.faces {
        if !face.texture.is_empty() {
            needed_textures.insert(face.texture.clone());
        }
    }
    for face in &model.unculled_faces {
        if !face.texture.is_empty() {
            needed_textures.insert(face.texture.clone());
        }
    }
    for obj_face in &model.obj_faces {
        if !obj_face.texture.is_empty() {
            needed_textures.insert(obj_face.texture.clone());
        }
    }
}

fn collect_block_entity_textures(be: &BlockEntityData, needed_textures: &mut BTreeSet<String>) {
    if let Some(tex) = be.texture_identifier() {
        needed_textures.insert(tex);
    }
    match be {
        BlockEntityData::DecoratedPot { sherds } => {
            for sherd in sherds.iter().flatten() {
                needed_textures.insert(BlockEntityData::sherd_texture(Some(sherd)));
            }
        }
        BlockEntityData::Banner {
            base_color,
            patterns,
        } => {
            needed_textures.insert("minecraft:entity/banner/banner_base".to_string());
            needed_textures.insert(mtk_model::banner::banner_texture_identifier(
                base_color, patterns,
            ));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtk_core::Direction;
    use mtk_model::{
        BakedModel, FramedItemData, PlayerProfileData, SkullKind, StaticEntityData,
        StaticEntityKind,
    };

    #[test]
    fn collector_gathers_painting_textures_frame_models_and_framed_item_assets() {
        let mut db = BakedModelDatabase::new();
        let mut frame_model = BakedModel {
            block_state: "minecraft:item_frame[map=false]".to_string(),
            ..Default::default()
        };
        frame_model.faces[0].texture = "minecraft:block/birch_planks".to_string();
        db.insert("minecraft:item_frame[map=false]".to_string(), frame_model);

        let mut sword_model = BakedModel {
            block_state: "minecraft:item/diamond_sword".to_string(),
            ..Default::default()
        };
        sword_model.faces[0].texture = "minecraft:item/diamond_sword".to_string();
        db.insert("minecraft:item/diamond_sword".to_string(), sword_model);

        let mut statue_item_model = BakedModel {
            block_state: "minecraft:item/weathered_copper_golem_statue".to_string(),
            ..Default::default()
        };
        statue_item_model.faces[0].texture =
            "minecraft:entity/copper_golem/copper_golem_weathered".to_string();
        db.insert(
            "minecraft:item/weathered_copper_golem_statue".to_string(),
            statue_item_model,
        );

        let mut statue_star_model = BakedModel {
            block_state:
                "minecraft:weathered_copper_golem_statue[copper_golem_pose=star,facing=south]"
                    .to_string(),
            ..Default::default()
        };
        statue_star_model.faces[0].texture =
            "minecraft:entity/copper_golem/copper_golem_weathered".to_string();
        db.insert(
            "minecraft:weathered_copper_golem_statue[copper_golem_pose=star,facing=south]"
                .to_string(),
            statue_star_model,
        );

        let painting = StaticEntityData {
            entity_uuid: None,
            pos: [0.5, 0.5, 0.96875],
            block_pos: [0, 0, 0],
            facing: Direction::North,
            kind: StaticEntityKind::Painting {
                variant: "minecraft:alban".to_string(),
            },
        };
        let sword_frame = StaticEntityData {
            entity_uuid: None,
            pos: [1.5, 0.5, 0.96875],
            block_pos: [1, 0, 0],
            facing: Direction::North,
            kind: StaticEntityKind::ItemFrame {
                glowing: false,
                invisible: false,
                fixed: false,
                item_rotation: 0,
                item: Some(FramedItemData {
                    item_id: "minecraft:diamond_sword".to_string(),
                    ..Default::default()
                }),
            },
        };
        let skull_frame = StaticEntityData {
            entity_uuid: None,
            pos: [2.5, 0.5, 0.96875],
            block_pos: [2, 0, 0],
            facing: Direction::North,
            kind: StaticEntityKind::ItemFrame {
                glowing: true,
                invisible: true,
                fixed: false,
                item_rotation: 0,
                item: Some(FramedItemData {
                    item_id: "minecraft:player_head".to_string(),
                    block_entity: Some(BlockEntityData::new_skull(
                        SkullKind::Player,
                        None,
                        Some(PlayerProfileData {
                            name: Some("Notch".to_string()),
                            id: None,
                            skin_url: None,
                            skin_base64: None,
                        }),
                    )),
                    ..Default::default()
                }),
            },
        };
        let mut statue_props = std::collections::BTreeMap::new();
        statue_props.insert("copper_golem_pose".to_string(), "star".to_string());
        let statue_frame = StaticEntityData {
            entity_uuid: None,
            pos: [3.5, 0.5, 0.96875],
            block_pos: [3, 0, 0],
            facing: Direction::North,
            kind: StaticEntityKind::ItemFrame {
                glowing: false,
                invisible: false,
                fixed: false,
                item_rotation: 0,
                item: Some(FramedItemData {
                    item_id: "minecraft:weathered_copper_golem_statue".to_string(),
                    block_state_properties: statue_props,
                    ..Default::default()
                }),
            },
        };

        let mut voxels = SparseVoxelPayload::with_capacity(4);
        for se in [&painting, &sword_frame, &skull_frame, &statue_frame] {
            let json = se.to_visual_json();
            voxels.push_with_entity_json(
                se.block_pos[0],
                se.block_pos[1],
                se.block_pos[2],
                se.state_id(),
                "minecraft:plains",
                Some(&json),
                None,
            );
        }

        let needed = collect_needed_assets(&voxels, &db, None, None);
        assert!(needed.needed_textures.contains("minecraft:painting/alban"));
        assert!(needed.needed_textures.contains("minecraft:painting/back"));
        assert!(needed
            .needed_blockstates
            .contains("minecraft:item_frame[map=false]"));
        assert!(needed
            .needed_textures
            .contains("minecraft:block/birch_planks"));
        assert!(needed
            .needed_blockstates
            .contains("minecraft:item/diamond_sword"));
        assert!(needed
            .needed_textures
            .contains("minecraft:item/diamond_sword"));
        assert!(
            needed.needed_textures.iter().any(|t| t.contains("notch")),
            "framed player head skin texture must be collected: {:?}",
            needed.needed_textures
        );
        assert!(needed
            .needed_blockstates
            .contains("minecraft:item/weathered_copper_golem_statue"));
        assert!(needed.needed_blockstates.contains(
            "minecraft:weathered_copper_golem_statue[copper_golem_pose=star,facing=south]"
        ));
    }
}
