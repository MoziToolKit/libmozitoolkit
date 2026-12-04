use crate::ctm::predicates::{parse_chisel_connect_to, parse_fusion_connection_predicate};
use crate::ctm::types::{
    ConnectLogic, CtmMethod, CtmOrientationMode, CtmOverlayLayer, CtmRule, CtmSymmetry,
};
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
    connections: Option<serde_json::Value>,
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
    connect_to: Option<serde_json::Value>,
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
    connect_logic: ConnectLogic,
    inner_seams: bool,
) -> CtmRule {
    let name = base_sprite
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&base_sprite.path)
        .to_string();
    let orientation_mode = match method {
        CtmMethod::Repeat { .. } | CtmMethod::Random { .. } | CtmMethod::Fixed => {
            CtmOrientationMode::None
        }
        _ => CtmOrientationMode::Texture,
    };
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
        connect_logic,
        connect_blocks: Vec::new(),
        connect_tiles: Vec::new(),
        orientation_mode,
        overlay_layer: CtmOverlayLayer::Cutout,
        faces: DirMask::ALL,
        inner_seams,
        biomes: None,
        biomes_negated: false,
        height_ranges: None,
        tint_index: None,
        tint_block: None,
    }
}

/// Parses a Chisel / CTM Mod `.png.mcmeta` payload if it contains a `"ctm"` block.
///
/// Matches official `Chisel-Team/ConnectedTexturesMod` defaults (`TextureCTM.java`,
/// `ConnectionCheck.java`, `TexturePlane.java`):
/// - `extra.connect_inside` defaults to `false` (`inner_seams = true`);
/// - `extra.ignore_states` defaults to `false` (`ConnectLogic::SameState`);
/// - `extra.connect_to` overrides connection matching with explicit block/state predicates.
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

    // Chisel `ConnectionCheck.java:70`: `connect_inside` defaults to false -> `inner_seams = true`.
    let inner_seams = !ctm
        .extra
        .as_ref()
        .and_then(|e| e.connect_inside)
        .unwrap_or(false);
    // Chisel `TextureCTM.java:76-77`: `connect_to` overrides, else `ignore_states` (default false).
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
            // Chisel `TexturePlane.java:43-47`: 2x2 sheet -> 0(right)=BL, 1(both)=TR, 2(left)=BR, 3(none)=TL
            let tiles = vec![Some(sheet); 4];
            let tile_uv_rects = vec![
                [0.0, 0.5, 0.5, 1.0], // 0: right only (BL)
                [0.5, 0.0, 1.0, 0.5], // 1: both (TR)
                [0.5, 0.5, 1.0, 1.0], // 2: left only (BR)
                [0.0, 0.0, 0.5, 0.5], // 3: isolated (TL)
            ];
            Some(ChiselParsedEntry::Rule {
                base_sprite: base_sprite.clone(),
                rule: make_rule(
                    base_sprite,
                    source_path,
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
            // Chisel `TexturePlane.java:39-42`: 2x2 sheet -> 0(up)=BR, 1(both)=BL, 2(down)=TR, 3(none)=TL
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
                rule: make_rule(
                    base_sprite,
                    source_path,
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
                rule: make_rule(
                    base_sprite,
                    source_path,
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
                ConnectLogic::SameBlock,
                false,
            ));
        }
    }

    out
}

/// Fusion `layout = "full"` `(col, row)` coordinates on an 8-column sheet, indexed by OptiFine's
/// 47-tile index (`0..47`). Verified 1:1 against `SuperMartijn642/Fusion` `FullLayoutHandler.java`
/// (all 47 cells unique; `(1, 5)` is unused).
const FUSION_FULL_TILE_COORDS: [(u32, u32); 47] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (4, 5),
    (4, 4),
    (3, 5),
    (2, 5),
    (0, 1),
    (1, 1),
    (2, 1),
    (3, 1),
    (4, 1),
    (5, 1),
    (6, 1),
    (7, 1),
    (5, 5),
    (5, 4),
    (3, 4),
    (2, 4),
    (0, 2),
    (1, 2),
    (2, 2),
    (3, 2),
    (6, 2),
    (7, 2),
    (4, 2),
    (5, 2),
    (6, 4),
    (7, 4),
    (0, 4),
    (0, 5),
    (0, 3),
    (1, 3),
    (2, 3),
    (3, 3),
    (6, 3),
    (7, 3),
    (4, 3),
    (5, 3),
    (6, 5),
    (7, 5),
    (1, 4),
];

/// Fusion `layout = "simple"` `(col, row)` coordinates on a 4×4 sheet, indexed by OptiFine's
/// 47-tile index (`0..47`). Verified 1:1 against `SuperMartijn642/Fusion` `SimpleLayoutHandler.java`.
const FUSION_SIMPLE_TILE_COORDS: [(u32, u32); 47] = [
    (0, 0),
    (2, 1),
    (0, 1),
    (3, 0),
    (2, 2),
    (3, 2),
    (0, 2),
    (1, 2),
    (1, 0),
    (1, 0),
    (1, 0),
    (1, 0),
    (2, 0),
    (2, 2),
    (1, 2),
    (3, 2),
    (2, 3),
    (3, 3),
    (0, 3),
    (1, 3),
    (1, 0),
    (1, 0),
    (1, 0),
    (1, 0),
    (1, 1),
    (0, 2),
    (1, 0),
    (1, 3),
    (0, 2),
    (1, 2),
    (0, 2),
    (1, 2),
    (1, 0),
    (1, 0),
    (1, 0),
    (1, 0),
    (3, 1),
    (2, 3),
    (0, 3),
    (3, 3),
    (0, 3),
    (1, 3),
    (0, 3),
    (1, 3),
    (1, 0),
    (1, 0),
    (1, 0),
];

/// Fusion `layout = "compact"` column index on a 5×1 sheet, indexed by OptiFine's 47-tile index
/// (`0..47`). Verified 1:1 against `SuperMartijn642/Fusion` `CompactLayoutHandler.java`.
const FUSION_COMPACT_TILE_COLS: [u32; 47] = [
    0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 1, 2, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 4,
];

#[inline]
fn cell_uv_rect(col: u32, row: u32, cols: u32, rows: u32) -> [f32; 4] {
    let w = cols as f32;
    let h = rows as f32;
    [
        col as f32 / w,
        row as f32 / h,
        (col + 1) as f32 / w,
        (row + 1) as f32 / h,
    ]
}

/// Parses a Fusion Mod `.png.mcmeta` payload if it contains `"fusion": { "type": "connecting", ... }`.
///
/// Supported Fusion connecting layouts (matched against `SuperMartijn642/Fusion`):
/// - `pieced`: 5×1 horizontal strip (`PiecedLayoutHandler`, 4-quadrant `CtmMethod::Compact`).
/// - `compact`: 5×1 horizontal strip (`CompactLayoutHandler`, whole-face 47→5 selector).
/// - `horizontal`: 4×1 horizontal strip (`[isolated, right, both, left]`).
/// - `vertical`: 1×4 vertical strip (`[isolated, down, both, up]`).
/// - `simple`: 4×4 grid (`SimpleLayoutHandler`, 16 cardinal patterns).
/// - `full` (or omitted): 8×6 modern or 8×8 legacy square sheet (`FullLayoutHandler`, 47 tiles).
pub(crate) fn parse_fusion_ctm_mcmeta(
    base_sprite: &ResourceLocation,
    source_path: &str,
    json_bytes: &[u8],
    image_dims: Option<(u32, u32)>,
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

    let connect_logic = fusion
        .connections
        .as_ref()
        .and_then(parse_fusion_connection_predicate)
        .map(ConnectLogic::Predicate)
        // Fusion `ConnectingTextureType.java:55`: `FALLBACK_PREDICATE = isSameState()`.
        .unwrap_or(ConnectLogic::SameState);

    match layout.as_str() {
        "pieced" => {
            let tiles = vec![Some(base_sprite.clone()); 5];
            let rects = grid_uv_rects(5, 1);
            Some(make_rule(
                base_sprite,
                source_path,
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
            Some(make_rule(
                base_sprite,
                source_path,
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
            Some(make_rule(
                base_sprite,
                source_path,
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
            Some(make_rule(
                base_sprite,
                source_path,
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
            Some(make_rule(
                base_sprite,
                source_path,
                CtmMethod::Full,
                tiles,
                rects,
                connect_logic,
                false,
            ))
        }
        "full" => {
            // Fusion `ConnectingTextureType.java:66`: legacy square `full` sheets (e.g. 128x128)
            // place the 6 active rows in the top 6/8 of the image; modern 8:6 sheets (e.g. 128x96)
            // fill all 6 rows. Default to 8 when dimensions are unknown (most packs use 128x128).
            let grid_rows = match image_dims {
                Some((w, h)) if w > 0 && h > 0 && w != h && w * 6 == h * 8 => 6,
                _ => 8,
            };
            let tiles = vec![Some(base_sprite.clone()); 47];
            let rects = FUSION_FULL_TILE_COORDS
                .iter()
                .map(|&(col, row)| cell_uv_rect(col, row, 8, grid_rows))
                .collect();
            Some(make_rule(
                base_sprite,
                source_path,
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
