use std::collections::HashMap;

use serde_json::Value;

use crate::ctm::formats::common::{canonical_block, parse_json_properties_map};
use crate::ctm::model::{BlockMatch, CtmConnectPredicate};
use crate::identifier::ResourceLocation;

/// Parses a Fusion `connections` predicate tree from `.png.mcmeta` or `fusion:model` JSON
/// (mirrors `SuperMartijn642/Fusion` `ConnectingModelType.loadPredicate` and predicate serializers).
pub(super) fn parse_fusion_connection_predicate(value: &Value) -> Option<CtmConnectPredicate> {
    match value {
        Value::Array(arr) => {
            let subs: Vec<CtmConnectPredicate> = arr
                .iter()
                .filter_map(parse_fusion_connection_predicate)
                .collect();
            match subs.len() {
                0 => None,
                1 => subs.into_iter().next(),
                _ => Some(CtmConnectPredicate::Or(subs)),
            }
        }
        Value::Object(obj) => {
            let raw_type = obj.get("type")?.as_str()?.trim().to_ascii_lowercase();
            let ptype = raw_type.strip_prefix("fusion:").unwrap_or(&raw_type);
            match ptype {
                "is_same_block" => Some(CtmConnectPredicate::IsSameBlock),
                "is_same_state" => Some(CtmConnectPredicate::IsSameState),
                "is_face_visible" => Some(CtmConnectPredicate::IsFaceVisible),
                "true" => Some(CtmConnectPredicate::True),
                "false" => Some(CtmConnectPredicate::False),
                "match_block" | "match_state" => {
                    let mut block_names = Vec::new();
                    if let Some(b) = obj.get("block").and_then(Value::as_str) {
                        block_names.push(canonical_block(b));
                    } else if let Some(arr) = obj.get("blocks").and_then(Value::as_array) {
                        for item in arr {
                            if let Some(b) = item.as_str() {
                                block_names.push(canonical_block(b));
                            }
                        }
                    }
                    if block_names.is_empty() {
                        return None;
                    }
                    let properties = if ptype == "match_state" {
                        obj.get("properties")
                            .and_then(Value::as_object)
                            .map(parse_json_properties_map)
                            .unwrap_or_default()
                    } else {
                        HashMap::new()
                    };
                    let list = block_names
                        .into_iter()
                        .map(|block| BlockMatch {
                            block,
                            properties: properties.clone(),
                        })
                        .collect();
                    Some(CtmConnectPredicate::MatchBlocks(list))
                }
                "and" | "or" => {
                    let subs: Vec<CtmConnectPredicate> = obj
                        .get("predicates")
                        .and_then(Value::as_array)?
                        .iter()
                        .filter_map(parse_fusion_connection_predicate)
                        .collect();
                    if subs.is_empty() {
                        None
                    } else if ptype == "and" {
                        Some(CtmConnectPredicate::And(subs))
                    } else {
                        Some(CtmConnectPredicate::Or(subs))
                    }
                }
                "not" => {
                    let inner = parse_fusion_connection_predicate(obj.get("predicate")?)?;
                    Some(CtmConnectPredicate::Not(Box::new(inner)))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Extracts per-texture `connections` predicates from a `"loader": "fusion:model"` JSON file.
pub(crate) fn extract_fusion_model_connections(
    json_bytes: &[u8],
) -> Vec<(ResourceLocation, CtmConnectPredicate)> {
    let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(json_bytes) else {
        return Vec::new();
    };
    let is_fusion_loader = root
        .get("loader")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("fusion:model"));
    if !is_fusion_loader {
        return Vec::new();
    }
    let Some(connections_val) = root.get("connections") else {
        return Vec::new();
    };
    let Some(textures_obj) = root.get("textures").and_then(Value::as_object) else {
        return Vec::new();
    };

    let parse_tex = |raw: &str| -> Option<ResourceLocation> {
        let clean = raw.trim();
        if clean.is_empty() || clean.starts_with('#') {
            return None;
        }
        ResourceLocation::parse_texture_path(clean)
            .or_else(|_| ResourceLocation::parse(clean))
            .ok()
    };

    let is_default_pred = connections_val.is_array()
        || connections_val
            .as_object()
            .is_some_and(|o| o.contains_key("type"));
    if is_default_pred {
        let Some(pred) = parse_fusion_connection_predicate(connections_val) else {
            return Vec::new();
        };
        return textures_obj
            .values()
            .filter_map(Value::as_str)
            .filter_map(parse_tex)
            .map(|loc| (loc, pred.clone()))
            .collect();
    }

    let Some(conn_map) = connections_val.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (tex_key, tex_val) in textures_obj {
        let Some(loc) = tex_val.as_str().and_then(parse_tex) else {
            continue;
        };
        let mut cur_key = tex_key.as_str();
        for _ in 0..4 {
            match conn_map.get(cur_key) {
                Some(Value::String(ref_key)) => {
                    cur_key = ref_key.strip_prefix('#').unwrap_or(ref_key);
                }
                Some(pred_val) => {
                    if let Some(pred) = parse_fusion_connection_predicate(pred_val) {
                        out.push((loc, pred));
                    }
                    break;
                }
                None => break,
            }
        }
    }
    out
}
