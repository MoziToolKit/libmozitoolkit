use crate::ctm::types::{ConnectLogic, CtmMethod, CtmRule, CtmSymmetry};
use crate::identifier::ResourceLocation;
use mtk_core::DirMask;
use serde::Deserialize;
use std::collections::BTreeMap;

/// Priority for Chisel/CTM Mod `.png.mcmeta` rules so OptiFine `.properties` overrides
/// (default priority `0`) take precedence when both target the same sprite.
const CHISEL_CTM_DEFAULT_PRIORITY: i32 = -1;

#[derive(Debug, Deserialize)]
struct McmetaRoot {
    ctm: Option<ChiselCtmMeta>,
    fusion: Option<FusionCtmMeta>,
}

#[derive(Debug, Deserialize)]
struct FusionCtmMeta {
    #[serde(rename = "type")]
    fusion_type: Option<String>,
    layout: Option<String>,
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

fn grid_uv_rects(width: u32, height: u32) -> Vec<[f32; 4]> {
    let w = width as f32;
    let h = height as f32;
    let mut rects = Vec::with_capacity((width * height) as usize);
    for row in 0..height {
        let v0 = row as f32 / h;
        let v1 = (row + 1) as f32 / h;
        for col in 0..width {
            let u0 = col as f32 / w;
            let u1 = (col + 1) as f32 / w;
            rects.push([u0, v0, u1, v1]);
        }
    }
    rects
}

fn make_rule(
    base_sprite: &ResourceLocation,
    source_path: &str,
    method: CtmMethod,
    tiles: Vec<Option<ResourceLocation>>,
    tile_uv_rects: Vec<[f32; 4]>,
) -> CtmRule {
    let name = base_sprite
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&base_sprite.path)
        .to_string();
    CtmRule {
        name,
        source_path: source_path.to_string(),
        priority: CHISEL_CTM_DEFAULT_PRIORITY,
        pack_priority: 0,
        prioritized: true,
        is_overlay: false,
        method,
        tiles,
        tile_uv_rects,
        match_blocks: Vec::new(),
        match_tiles: vec![base_sprite.clone()],
        connect_logic: ConnectLogic::SameBlock,
        faces: DirMask::ALL,
        inner_seams: false,
        biomes: None,
        biomes_negated: false,
        height_ranges: None,
        tint_index: None,
        tint_block: None,
    }
}

/// Parses a Chisel / CTM Mod `.png.mcmeta` payload if it contains a `"ctm"` block.
pub(crate) fn parse_chisel_ctm_mcmeta(
    base_sprite: &ResourceLocation,
    source_path: &str,
    json_bytes: &[u8],
) -> Option<ChiselParsedEntry> {
    let root: McmetaRoot = serde_json::from_slice(json_bytes).ok()?;
    let ctm = root.ctm?;

    if let Some(proxy_raw) = ctm.proxy.as_deref() {
        let target = parse_chisel_texture_ref(proxy_raw, &base_sprite.namespace)?;
        return Some(ChiselParsedEntry::Proxy {
            base_sprite: base_sprite.clone(),
            source_path: source_path.to_string(),
            target,
        });
    }

    let ctm_type = ctm.ctm_type.as_deref()?.trim().to_ascii_lowercase();
    match ctm_type.as_str() {
        "ctm" => {
            let sheet = ctm
                .textures
                .first()
                .and_then(|t| parse_chisel_texture_ref(t, &base_sprite.namespace))?;
            // Chisel CTM 2x2 sheet layout maps 1:1 to OptiFine ctm_compact 5-tile indices:
            // 0 = base (isolated), 1 = TL (inner), 2 = TR (vertical), 3 = BL (horizontal), 4 = BR (inner corners)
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
                rule: make_rule(
                    base_sprite,
                    source_path,
                    CtmMethod::Compact,
                    tiles,
                    tile_uv_rects,
                ),
            })
        }
        "pillar" => {
            let sheet = ctm
                .textures
                .first()
                .and_then(|t| parse_chisel_texture_ref(t, &base_sprite.namespace))?;
            // Chisel pillar 2x2 sheet: TL=isolated(3), TR=top(2), BL=middle(1), BR=bottom(0)
            let tiles = vec![Some(sheet); 4];
            let tile_uv_rects = vec![
                [0.5, 0.5, 1.0, 1.0], // 0: bottom (up && !down)
                [0.0, 0.5, 0.5, 1.0], // 1: middle (up && down)
                [0.5, 0.0, 1.0, 0.5], // 2: top (!up && down)
                [0.0, 0.0, 0.5, 0.5], // 3: isolated (!up && !down)
            ];
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_rule(
                    base_sprite,
                    source_path,
                    CtmMethod::Vertical,
                    tiles,
                    tile_uv_rects,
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
                rule: make_rule(
                    base_sprite,
                    source_path,
                    CtmMethod::Repeat { width, height },
                    tiles,
                    tile_uv_rects,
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
            };
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_rule(base_sprite, source_path, method, tiles, tile_uv_rects),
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
        // Follow proxy chains up to depth 4 to guard against cycles.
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
            // Proxy pointing to a plain texture without its own CTM rule -> Fixed replacement.
            out.push(make_rule(
                &base_sprite,
                &source_path,
                CtmMethod::Fixed,
                vec![Some(cursor)],
                Vec::new(),
            ));
        }
    }

    out
}

/// Parses a Fusion Mod `.png.mcmeta` payload if it contains `"fusion": { "type": "connecting", ... }`.
///
/// Supported Fusion connecting layouts:
/// - `pieced` / `compact`: 5x1 horizontal strip (`80x16`) matching `CtmMethod::Compact`
///   (`0=isolated, 1=inner, 2=vertical, 3=horizontal, 4=inner_corner`).
/// - `horizontal`: 4x1 horizontal strip (`64x16`) (`[isolated, right, both, left]`).
/// - `vertical`: 1x4 vertical strip (`16x64`) (`[isolated, down, both, up]`).
/// - `simple`: 2x2 grid (`[isolated, inner, vertical, horizontal]`).
/// - `full` (or omitted): 8x8 sheet (47 tiles).
pub(crate) fn parse_fusion_ctm_mcmeta(
    base_sprite: &ResourceLocation,
    source_path: &str,
    json_bytes: &[u8],
) -> Option<CtmRule> {
    let root: McmetaRoot = serde_json::from_slice(json_bytes).ok()?;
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

    match layout.as_str() {
        "pieced" | "compact" => {
            let tiles = vec![Some(base_sprite.clone()); 5];
            let rects = grid_uv_rects(5, 1);
            Some(make_rule(
                base_sprite,
                source_path,
                CtmMethod::Compact,
                tiles,
                rects,
            ))
        }
        "horizontal" => {
            let r = grid_uv_rects(4, 1);
            let tiles = vec![Some(base_sprite.clone()); 4];
            let rects = vec![r[1], r[2], r[3], r[0]];
            Some(make_rule(
                base_sprite,
                source_path,
                CtmMethod::Horizontal,
                tiles,
                rects,
            ))
        }
        "vertical" => {
            let r = grid_uv_rects(1, 4);
            let tiles = vec![Some(base_sprite.clone()); 4];
            let rects = vec![r[3], r[2], r[1], r[0]];
            Some(make_rule(
                base_sprite,
                source_path,
                CtmMethod::Vertical,
                tiles,
                rects,
            ))
        }
        "simple" => {
            let r = grid_uv_rects(2, 2);
            let tiles = vec![Some(base_sprite.clone()); 5];
            // 2x2 simple sheet: [isolated, inner, vertical, horizontal] + inner for inner_corner
            let rects = vec![r[0], r[1], r[2], r[3], r[1]];
            Some(make_rule(
                base_sprite,
                source_path,
                CtmMethod::Compact,
                tiles,
                rects,
            ))
        }
        "full" => {
            let tiles = vec![Some(base_sprite.clone()); 47];
            let mut rects = grid_uv_rects(8, 8);
            rects.truncate(47);
            Some(make_rule(
                base_sprite,
                source_path,
                CtmMethod::Full,
                tiles,
                rects,
            ))
        }
        _ => None,
    }
}
