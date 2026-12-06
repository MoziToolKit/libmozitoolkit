//! Chisel / CTM Mod `.png.mcmeta` format adapter.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::formats::common::{
    canonical_block, grid_uv_rects, make_mcmeta_rule, parse_json_properties_map,
};
use crate::model::{
    BlockMatch, ConnectLogic, CtmConnectPredicate, CtmMethod, CtmRule, CtmSymmetry,
};
use mtk_resource::ResourceLocation;

/// Priority for Chisel/CTM Mod `.png.mcmeta` rules so OptiFine `.properties` overrides
/// (default priority `0`) take precedence when both target the same sprite.
const CHISEL_CTM_DEFAULT_PRIORITY: i32 = -1;

#[derive(Debug, Deserialize)]
struct ChiselMcmetaRoot {
    ctm: Option<ChiselCtmMeta>,
}

#[derive(Debug, Deserialize)]
struct ChiselCtmMeta {
    #[serde(rename = "type")]
    ctm_type: Option<String>,
    proxy: Option<String>,
    #[serde(default)]
    textures: Vec<String>,
    extra: Option<ChiselCtmExtra>,
}

#[derive(Debug, Deserialize)]
struct ChiselCtmExtra {
    width: Option<u32>,
    height: Option<u32>,
    size: Option<u32>,
    connect_inside: Option<bool>,
    ignore_states: Option<bool>,
    connect_to: Option<Value>,
}

pub(crate) enum ChiselParsedEntry {
    Rule {
        base_sprite: ResourceLocation,
        rule: CtmRule,
    },
    Proxy {
        base_sprite: ResourceLocation,
        source_path: String,
        target: ResourceLocation,
    },
}

/// Parses Chisel CTM `extra.connect_to` JSON (array or single object of `{ "block", "predicate" }`)
/// into a `CtmConnectPredicate`.
fn parse_chisel_connect_to(value: &Value) -> Option<CtmConnectPredicate> {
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
            .map(parse_json_properties_map)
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

fn parse_chisel_texture_ref(raw: &str, default_namespace: &str) -> Option<ResourceLocation> {
    let clean = raw.trim().strip_suffix(".png").unwrap_or(raw.trim());
    if clean.is_empty() {
        return None;
    }
    let (ns, raw_path) = match clean.split_once(':') {
        Some((ns, p)) => (ns, p),
        None => (default_namespace, clean),
    };
    let path = raw_path
        .trim_start_matches('/')
        .strip_prefix("textures/")
        .unwrap_or_else(|| raw_path.trim_start_matches('/'));
    if path.is_empty() {
        return None;
    }
    Some(ResourceLocation::new(ns, path))
}

/// Parses a Chisel / CTM Mod `.png.mcmeta` payload if it contains a `"ctm"` block.
pub(crate) fn parse_chisel_ctm_mcmeta(
    base_sprite: &ResourceLocation,
    source_path: &str,
    json_bytes: &[u8],
) -> Option<ChiselParsedEntry> {
    let root: ChiselMcmetaRoot = serde_json::from_slice(json_bytes).ok()?;
    let ctm = root.ctm?;

    if let Some(proxy_raw) = ctm.proxy.as_deref() {
        let target = parse_chisel_texture_ref(proxy_raw, &base_sprite.namespace)?;
        return Some(ChiselParsedEntry::Proxy {
            base_sprite: base_sprite.clone(),
            source_path: source_path.to_string(),
            target,
        });
    }

    let inner_seams = !ctm
        .extra
        .as_ref()
        .and_then(|e| e.connect_inside)
        .unwrap_or(false);
    let connect_logic = if let Some(pred) = ctm
        .extra
        .as_ref()
        .and_then(|e| e.connect_to.as_ref())
        .and_then(parse_chisel_connect_to)
    {
        ConnectLogic::Predicate(pred)
    } else if ctm
        .extra
        .as_ref()
        .and_then(|e| e.ignore_states)
        .unwrap_or(false)
    {
        ConnectLogic::SameBlock
    } else {
        ConnectLogic::SameState
    };

    let ctm_type = ctm.ctm_type.as_deref()?.trim().to_ascii_lowercase();
    match ctm_type.as_str() {
        "ctm" => {
            let sheet = ctm
                .textures
                .first()
                .and_then(|t| parse_chisel_texture_ref(t, &base_sprite.namespace))?;
            let tiles = vec![
                Some(base_sprite.clone()),
                Some(sheet.clone()),
                Some(sheet.clone()),
                Some(sheet.clone()),
                Some(sheet),
            ];
            let tile_uv_rects = vec![
                [0.0, 0.0, 1.0, 1.0],
                [0.0, 0.0, 0.5, 0.5],
                [0.5, 0.0, 1.0, 0.5],
                [0.0, 0.5, 0.5, 1.0],
                [0.5, 0.5, 1.0, 1.0],
            ];
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_mcmeta_rule(
                    base_sprite,
                    source_path,
                    CHISEL_CTM_DEFAULT_PRIORITY,
                    CtmMethod::Compact {
                        tile_replacements: BTreeMap::new(),
                    },
                    tiles,
                    tile_uv_rects,
                    connect_logic,
                    inner_seams,
                ),
            })
        }
        "ctmh" | "ctm_horizontal" => {
            let sheet = ctm
                .textures
                .first()
                .and_then(|t| parse_chisel_texture_ref(t, &base_sprite.namespace))
                .unwrap_or_else(|| base_sprite.clone());
            let tiles = vec![Some(sheet); 4];
            let tile_uv_rects = vec![
                [0.0, 0.5, 0.5, 1.0],
                [0.5, 0.0, 1.0, 0.5],
                [0.5, 0.5, 1.0, 1.0],
                [0.0, 0.0, 0.5, 0.5],
            ];
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_mcmeta_rule(
                    base_sprite,
                    source_path,
                    CHISEL_CTM_DEFAULT_PRIORITY,
                    CtmMethod::Horizontal,
                    tiles,
                    tile_uv_rects,
                    connect_logic,
                    inner_seams,
                ),
            })
        }
        "pillar" | "ctm_vertical" => {
            let sheet = ctm
                .textures
                .first()
                .and_then(|t| parse_chisel_texture_ref(t, &base_sprite.namespace))
                .unwrap_or_else(|| base_sprite.clone());
            let tiles = vec![Some(sheet); 4];
            let tile_uv_rects = vec![
                [0.5, 0.5, 1.0, 1.0],
                [0.0, 0.5, 0.5, 1.0],
                [0.5, 0.0, 1.0, 0.5],
                [0.0, 0.0, 0.5, 0.5],
            ];
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_mcmeta_rule(
                    base_sprite,
                    source_path,
                    CHISEL_CTM_DEFAULT_PRIORITY,
                    CtmMethod::Vertical,
                    tiles,
                    tile_uv_rects,
                    connect_logic,
                    inner_seams,
                ),
            })
        }
        "pattern" => {
            let extra = ctm.extra.as_ref()?;
            let width = extra.width.or(extra.size).unwrap_or(1);
            let height = extra.height.or(extra.size).unwrap_or(1);
            if width == 0 || height == 0 || (width == 1 && height == 1) {
                return None;
            }
            let sheet = ctm
                .textures
                .first()
                .and_then(|t| parse_chisel_texture_ref(t, &base_sprite.namespace))
                .unwrap_or_else(|| base_sprite.clone());
            let count = (width as usize).checked_mul(height as usize)?;
            if count > 4096 {
                return None;
            }
            let tiles = vec![Some(sheet); count];
            let tile_uv_rects = grid_uv_rects(width, height);
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_mcmeta_rule(
                    base_sprite,
                    source_path,
                    CHISEL_CTM_DEFAULT_PRIORITY,
                    CtmMethod::Repeat {
                        width,
                        height,
                        symmetry: CtmSymmetry::None,
                    },
                    tiles,
                    tile_uv_rects,
                    connect_logic,
                    false,
                ),
            })
        }
        "random" => {
            let extra = ctm.extra.as_ref()?;
            let width = extra.width.or(extra.size).unwrap_or(1);
            let height = extra.height.or(extra.size).unwrap_or(1);
            let count = (width as usize).checked_mul(height as usize)?;
            if count <= 1 || count > 4096 {
                return None;
            }
            let sheet = ctm
                .textures
                .first()
                .and_then(|t| parse_chisel_texture_ref(t, &base_sprite.namespace))
                .unwrap_or_else(|| base_sprite.clone());
            let tiles = vec![Some(sheet); count];
            let tile_uv_rects = grid_uv_rects(width, height);
            let method = CtmMethod::Random {
                weights: vec![1.0; count],
                total_weight: count as f32,
                symmetry: CtmSymmetry::None,
                linked: false,
                random_loops: 0,
            };
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_mcmeta_rule(
                    base_sprite,
                    source_path,
                    CHISEL_CTM_DEFAULT_PRIORITY,
                    method,
                    tiles,
                    tile_uv_rects,
                    connect_logic,
                    false,
                ),
            })
        }
        _ => None,
    }
}

/// Resolves collected Chisel/CTM Mod entries (rules + proxy indirections) into final `CtmRule`s.
pub(crate) fn finalize_chisel_entries(entries: Vec<ChiselParsedEntry>) -> Vec<CtmRule> {
    let mut by_sprite: BTreeMap<ResourceLocation, CtmRule> = BTreeMap::new();
    let mut proxies: Vec<(ResourceLocation, String, ResourceLocation)> = Vec::new();
    let mut proxy_targets: BTreeMap<ResourceLocation, ResourceLocation> = BTreeMap::new();

    for entry in entries {
        match entry {
            ChiselParsedEntry::Rule { base_sprite, rule } => {
                by_sprite.insert(base_sprite, rule);
            }
            ChiselParsedEntry::Proxy {
                base_sprite,
                source_path,
                target,
            } => {
                proxy_targets.insert(base_sprite.clone(), target.clone());
                proxies.push((base_sprite, source_path, target));
            }
        }
    }

    let mut out: Vec<CtmRule> = by_sprite.values().cloned().collect();

    for (base_sprite, source_path, initial_target) in proxies {
        let mut cursor = initial_target;
        for _ in 0..4 {
            if by_sprite.contains_key(&cursor) {
                break;
            }
            if let Some(next) = proxy_targets.get(&cursor) {
                cursor = next.clone();
            } else {
                break;
            }
        }

        if let Some(target_rule) = by_sprite.get(&cursor) {
            let mut proxied = target_rule.clone();
            proxied.source_path = source_path;
            proxied.match_tiles = vec![base_sprite];
            out.push(proxied);
        } else {
            out.push(make_mcmeta_rule(
                &base_sprite,
                &source_path,
                CHISEL_CTM_DEFAULT_PRIORITY,
                CtmMethod::Fixed,
                vec![Some(cursor)],
                Vec::new(),
                ConnectLogic::SameBlock,
                false,
            ));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::{finalize_chisel_entries, parse_chisel_ctm_mcmeta};
    use crate::{CtmResolvedFace, CtmSolver};
    use glam::IVec3;
    use mtk_core::Direction;
    use mtk_resource::ResourceLocation;

    #[test]
    fn test_chisel_ctm_mcmeta_types_and_proxy() {
        let framed = ResourceLocation::new("yuushya", "block_/framed_bricks");
        let e_ctm = parse_chisel_ctm_mcmeta(
            &framed,
            "assets/yuushya/textures/block_/framed_bricks.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"type":"CTM","textures":["yuushya:block_/framed_bricks_ctm"]}}"#,
        )
        .unwrap();

        let bb_ctm = ResourceLocation::new("yuushya", "0extra/blackboard_ctm");
        let e_pat = parse_chisel_ctm_mcmeta(
            &bb_ctm,
            "assets/yuushya/textures/0extra/blackboard_ctm.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"type":"pattern","extra":{"width":2,"height":2}}}"#,
        )
        .unwrap();

        let bb_base = ResourceLocation::new("yuushya", "0extra/blackboard");
        let e_proxy = parse_chisel_ctm_mcmeta(
            &bb_base,
            "assets/yuushya/textures/0extra/blackboard.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"proxy":"yuushya:0extra/blackboard_ctm"}}"#,
        )
        .unwrap();

        let curtain = ResourceLocation::new("yuushya", "0extra/curtain_cyan");
        let e_pillar = parse_chisel_ctm_mcmeta(
            &curtain,
            "assets/yuushya/textures/0extra/curtain_cyan.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"type":"pillar","textures":["yuushya:0extra/curtain_cyan_vertical"]}}"#,
        )
        .unwrap();

        let rules = finalize_chisel_entries(vec![e_ctm, e_pat, e_proxy, e_pillar]);
        let solver = CtmSolver::new(rules);

        let get_2x2 = |p: IVec3| {
            matches!((p.x, p.y, p.z), (-1, 0, 0) | (0, -1, 0) | (-1, -1, 0))
                .then_some("yuushya:framed_bricks")
        };
        match solver
            .resolve_face(
                "yuushya:framed_bricks",
                Direction::North,
                IVec3::ZERO,
                Some(&framed),
                None,
                get_2x2,
            )
            .unwrap()
        {
            CtmResolvedFace::Quadrants(q) => {
                assert_eq!(q[0].as_ref().unwrap().location, framed);
                assert_eq!(q[0].as_ref().unwrap().uv_rect, [0.0, 0.0, 1.0, 1.0]);
                assert_eq!(q[1].as_ref().unwrap().uv_rect, [0.0, 0.5, 0.5, 1.0]);
                assert_eq!(q[2].as_ref().unwrap().uv_rect, [0.5, 0.0, 1.0, 0.5]);
                assert_eq!(q[3].as_ref().unwrap().uv_rect, [0.0, 0.0, 0.5, 0.5]);
            }
            other => panic!("expected Quadrants, got {:?}", other),
        }

        match solver
            .resolve_face(
                "yuushya:blackboard",
                Direction::North,
                IVec3::new(-1, 0, 0),
                Some(&bb_base),
                None,
                |_| None::<&str>,
            )
            .unwrap()
        {
            CtmResolvedFace::Single(t) => {
                assert_eq!(t.location, bb_ctm);
                assert_eq!(t.uv_rect, [0.0, 0.0, 0.5, 0.5]);
            }
            other => panic!("expected Single, got {:?}", other),
        }

        match solver
            .resolve_face(
                "yuushya:curtain_cyan",
                Direction::North,
                IVec3::ZERO,
                Some(&curtain),
                None,
                |p| (p == IVec3::new(0, 1, 0)).then_some("yuushya:curtain_cyan"),
            )
            .unwrap()
        {
            CtmResolvedFace::Single(t) => {
                assert_eq!(t.location.path, "0extra/curtain_cyan_vertical");
                assert_eq!(t.uv_rect, [0.5, 0.5, 1.0, 1.0]);
            }
            other => panic!("expected Single, got {:?}", other),
        }
    }
}
