use crate::ctm::types::{BlockMatch, CtmConnectPredicate};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};
use serde_json::Value;
use std::collections::HashMap;

fn canonical_block(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{DEFAULT_NAMESPACE}:{trimmed}")
    }
}

fn parse_properties_map(obj: &serde_json::Map<String, Value>) -> HashMap<String, Vec<String>> {
    let mut props = HashMap::new();
    for (k, v) in obj {
        let vals: Vec<String> = match v {
            Value::String(s) => vec![s.clone()],
            Value::Bool(b) => vec![b.to_string()],
            Value::Number(n) => vec![n.to_string()],
            Value::Array(arr) => arr
                .iter()
                .filter_map(|item| match item {
                    Value::String(s) => Some(s.clone()),
                    Value::Bool(b) => Some(b.to_string()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        if !vals.is_empty() {
            props.insert(k.clone(), vals);
        }
    }
    props
}

/// Parses Chisel CTM `extra.connect_to` JSON (array or single object of `{ "block", "predicate" }`)
/// into a `CtmConnectPredicate`.
pub(crate) fn parse_chisel_connect_to(value: &Value) -> Option<CtmConnectPredicate> {
    let items: Vec<&Value> = match value {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![value],
        _ => return None,
    };

    let mut matches = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(block_raw) = obj.get("block").and_then(Value::as_str) else {
            continue;
        };
        let properties = obj
            .get("predicate")
            .and_then(Value::as_object)
            .map(parse_properties_map)
            .unwrap_or_default();
        matches.push(BlockMatch {
            block: canonical_block(block_raw),
            properties,
        });
    }

    if matches.is_empty() {
        None
    } else {
        Some(CtmConnectPredicate::MatchBlocks(matches))
    }
}

/// Parses a Fusion `connections` predicate tree from `.png.mcmeta` or `fusion:model` JSON
/// (mirrors `SuperMartijn642/Fusion` `ConnectingModelType.loadPredicate` and predicate serializers).
pub(crate) fn parse_fusion_connection_predicate(value: &Value) -> Option<CtmConnectPredicate> {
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
                            .map(parse_properties_map)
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
                "and" => {
                    let subs: Vec<CtmConnectPredicate> = obj
                        .get("predicates")
                        .and_then(Value::as_array)?
                        .iter()
                        .filter_map(parse_fusion_connection_predicate)
                        .collect();
                    if subs.is_empty() {
                        None
                    } else {
                        Some(CtmConnectPredicate::And(subs))
                    }
                }
                "or" => {
                    let subs: Vec<CtmConnectPredicate> = obj
                        .get("predicates")
                        .and_then(Value::as_array)?
                        .iter()
                        .filter_map(parse_fusion_connection_predicate)
                        .collect();
                    if subs.is_empty() {
                        None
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

    // Case 1: Array or single typed predicate object -> applies to all textures in this model.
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

    // Case 2: Per-texture key map `{ "side": { ... }, "end": "#side" }`.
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
