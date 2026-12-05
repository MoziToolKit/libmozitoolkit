//! Fusion Mod `.png.mcmeta` + `fusion:model` JSON format adapter.

mod layouts;
mod predicates;

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::ctm::formats::common::{grid_uv_rects, make_mcmeta_rule};
use crate::ctm::model::{ConnectLogic, CtmMethod, CtmRule};
use crate::identifier::ResourceLocation;

use layouts::{
    cell_uv_rect, FUSION_COMPACT_TILE_COLS, FUSION_FULL_TILE_COORDS, FUSION_SIMPLE_TILE_COORDS,
};
use predicates::parse_fusion_connection_predicate;

pub(crate) use predicates::extract_fusion_model_connections;

const FUSION_CTM_DEFAULT_PRIORITY: i32 = -1;

#[derive(Debug, Deserialize)]
struct FusionMcmetaRoot {
    fusion: Option<FusionCtmMeta>,
}

#[derive(Debug, Deserialize)]
struct FusionCtmMeta {
    #[serde(rename = "type")]
    fusion_type: Option<String>,
    layout: Option<String>,
    connections: Option<Value>,
}

/// Parses a Fusion Mod `.png.mcmeta` payload if it contains `"fusion": { "type": "connecting", ... }`.
pub(crate) fn parse_fusion_ctm_mcmeta(
    base_sprite: &ResourceLocation,
    source_path: &str,
    json_bytes: &[u8],
    image_dims: Option<(u32, u32)>,
) -> Option<CtmRule> {
    let root: FusionMcmetaRoot = serde_json::from_slice(json_bytes).ok()?;
    let fusion = root.fusion?;
    let ftype = fusion
        .fusion_type
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if ftype != "connecting" && ftype != "fusion:connecting" {
        return None;
    }

    let layout = fusion
        .layout
        .as_deref()
        .unwrap_or("full")
        .trim()
        .to_ascii_lowercase();

    let connect_logic = fusion
        .connections
        .as_ref()
        .and_then(parse_fusion_connection_predicate)
        .map(ConnectLogic::Predicate)
        .unwrap_or(ConnectLogic::SameState);

    match layout.as_str() {
        "pieced" => {
            let tiles = vec![Some(base_sprite.clone()); 5];
            let rects = grid_uv_rects(5, 1);
            Some(make_mcmeta_rule(
                base_sprite,
                source_path,
                FUSION_CTM_DEFAULT_PRIORITY,
                CtmMethod::Compact {
                    tile_replacements: BTreeMap::new(),
                },
                tiles,
                rects,
                connect_logic,
                false,
            ))
        }
        "compact" => {
            let tiles = vec![Some(base_sprite.clone()); 47];
            let rects = FUSION_COMPACT_TILE_COLS
                .iter()
                .map(|&col| cell_uv_rect(col, 0, 5, 1))
                .collect();
            Some(make_mcmeta_rule(
                base_sprite,
                source_path,
                FUSION_CTM_DEFAULT_PRIORITY,
                CtmMethod::Full,
                tiles,
                rects,
                connect_logic,
                false,
            ))
        }
        "horizontal" => {
            let r = grid_uv_rects(4, 1);
            let tiles = vec![Some(base_sprite.clone()); 4];
            let rects = vec![r[1], r[2], r[3], r[0]];
            Some(make_mcmeta_rule(
                base_sprite,
                source_path,
                FUSION_CTM_DEFAULT_PRIORITY,
                CtmMethod::Horizontal,
                tiles,
                rects,
                connect_logic,
                false,
            ))
        }
        "vertical" => {
            let r = grid_uv_rects(1, 4);
            let tiles = vec![Some(base_sprite.clone()); 4];
            let rects = vec![r[3], r[2], r[1], r[0]];
            Some(make_mcmeta_rule(
                base_sprite,
                source_path,
                FUSION_CTM_DEFAULT_PRIORITY,
                CtmMethod::Vertical,
                tiles,
                rects,
                connect_logic,
                false,
            ))
        }
        "simple" => {
            let tiles = vec![Some(base_sprite.clone()); 47];
            let rects = FUSION_SIMPLE_TILE_COORDS
                .iter()
                .map(|&(col, row)| cell_uv_rect(col, row, 4, 4))
                .collect();
            Some(make_mcmeta_rule(
                base_sprite,
                source_path,
                FUSION_CTM_DEFAULT_PRIORITY,
                CtmMethod::Full,
                tiles,
                rects,
                connect_logic,
                false,
            ))
        }
        "full" => {
            let grid_rows = match image_dims {
                Some((w, h)) if w > 0 && h > 0 && w != h && w * 6 == h * 8 => 6,
                _ => 8,
            };
            let tiles = vec![Some(base_sprite.clone()); 47];
            let rects = FUSION_FULL_TILE_COORDS
                .iter()
                .map(|&(col, row)| cell_uv_rect(col, row, 8, grid_rows))
                .collect();
            Some(make_mcmeta_rule(
                base_sprite,
                source_path,
                FUSION_CTM_DEFAULT_PRIORITY,
                CtmMethod::Full,
                tiles,
                rects,
                connect_logic,
                false,
            ))
        }
        _ => None,
    }
}
