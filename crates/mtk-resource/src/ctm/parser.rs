use crate::ctm::types::{BlockMatch, ConnectLogic, CtmMethod, CtmRule, CtmSymmetry};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};
use mtk_core::DirMask;
use std::collections::HashMap;

pub(crate) fn parse_ctm_properties(
    source_path: &str,
    namespace: &str,
    content: &str,
) -> Option<CtmRule> {
    parse_ctm_properties_with_condition(source_path, namespace, content).map(|(rule, _)| rule)
}

pub(crate) fn parse_ctm_properties_with_condition(
    source_path: &str,
    namespace: &str,
    content: &str,
) -> Option<(CtmRule, Option<String>)> {
    let mut props: HashMap<String, String> = HashMap::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            props.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }

    // Continuity `wrapWithOptifineOnlyCheck`: skip rules marked `optifineOnly=true`.
    if props
        .get("optifineonly")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        return None;
    }

    let parent_dir = if let Some(idx) = source_path.rfind('/') {
        &source_path[..idx + 1]
    } else {
        ""
    };

    // 1. Method — Continuity's registry (`ContinuityClient`). An unknown method drops the rule;
    // silently falling back to 47-tile CTM applies the wrong algorithm.
    let method_str = props.get("method").map(|s| s.as_str()).unwrap_or("ctm");
    let inner_seams = props
        .get("innerseams")
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let (method, is_overlay) = match method_str {
        "ctm" | "glass" => (CtmMethod::Full, false),
        "ctm_compact" => (CtmMethod::Compact, false),
        "horizontal" | "bookshelf" => (CtmMethod::Horizontal, false),
        "vertical" => (CtmMethod::Vertical, false),
        "horizontal+vertical" | "h+v" => (CtmMethod::HorizontalVertical, false),
        "vertical+horizontal" | "v+h" => (CtmMethod::VerticalHorizontal, false),
        "top" => (CtmMethod::Top, false),
        "repeat" | "overlay_repeat" => {
            let width = props.get("width").and_then(|w| w.parse().ok()).unwrap_or(2);
            let height = props
                .get("height")
                .and_then(|h| h.parse().ok())
                .unwrap_or(2);
            (
                CtmMethod::Repeat { width, height },
                method_str == "overlay_repeat",
            )
        }
        "random" | "overlay_random" => {
            let symmetry = props
                .get("symmetry")
                .map(|s| CtmSymmetry::parse(s))
                .unwrap_or_default();
            let linked = props
                .get("linked")
                .map(|s| s.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            // Continuity parses integer weights separated by `[ ,]` and expands `a-b` ranges;
            // non-positive values are rejected.
            let mut weights = Vec::new();
            let mut total_weight = 0.0f32;
            if let Some(w_str) = props.get("weights") {
                for token in w_str.split([' ', ',']).filter(|t| !t.is_empty()) {
                    let mut push = |weight: u32| {
                        weights.push(weight as f32);
                        total_weight += weight as f32;
                    };
                    if let Some((min_s, max_s)) = token.split_once('-') {
                        if let (Ok(min), Ok(max)) = (min_s.parse::<u32>(), max_s.parse::<u32>()) {
                            for weight in min..=max {
                                if weight > 0 {
                                    push(weight);
                                }
                            }
                            continue;
                        }
                    }
                    if let Ok(weight) = token.parse::<u32>() {
                        if weight > 0 {
                            push(weight);
                        }
                    }
                }
            }
            (
                CtmMethod::Random {
                    weights,
                    total_weight,
                    symmetry,
                    linked,
                },
                method_str == "overlay_random",
            )
        }
        "fixed" => (CtmMethod::Fixed, false),
        "overlay" => (CtmMethod::Overlay, true),
        "overlay_ctm" => (CtmMethod::Full, true),
        "overlay_fixed" => (CtmMethod::Fixed, true),
        "overlay_horizontal" => (CtmMethod::Horizontal, true),
        "overlay_vertical" => (CtmMethod::Vertical, true),
        "overlay_horizontal+vertical" | "overlay_h+v" => (CtmMethod::HorizontalVertical, true),
        "overlay_vertical+horizontal" | "overlay_v+h" => (CtmMethod::VerticalHorizontal, true),
        _ => return None,
    };

    // Continuity's `TileAmountValidator`: a 47-tile method with four tiles is a broken rule.
    let requires: Option<(u32, bool)> = match &method {
        CtmMethod::Full => Some((47, true)),
        CtmMethod::Compact => Some((5, true)),
        CtmMethod::Horizontal | CtmMethod::Vertical => Some((4, false)),
        CtmMethod::HorizontalVertical | CtmMethod::VerticalHorizontal => Some((7, false)),
        CtmMethod::Top | CtmMethod::Fixed => Some((1, false)),
        CtmMethod::Overlay => Some((17, true)),
        CtmMethod::Random { .. } | CtmMethod::Repeat { .. } => None,
    };

    // 2. Tiles — Continuity requires the property, splits on `[ ,]`, understands `<skip>`,
    // `<default>`, `a-b` ranges and `namespace:path` / relative / absolute spellings.
    let mut tiles: Vec<Option<ResourceLocation>> = Vec::new();
    {
        let tiles_str = props.get("tiles")?;
        for token in tiles_str
            .split([' ', ','])
            .filter(|token| !token.is_empty())
        {
            if token.ends_with("<skip>") || token.ends_with("<skip>.png") {
                tiles.push(None);
                continue;
            }
            if token.ends_with("<default>") || token.ends_with("<default>.png") {
                tiles.push(None);
                continue;
            }

            let mut handled = false;
            if let Some((start_s, end_s)) = token.split_once('-') {
                if let (Ok(start), Ok(end)) = (start_s.parse::<u32>(), end_s.parse::<u32>()) {
                    for index in start..=end {
                        tiles.push(Some(ResourceLocation::new(
                            namespace,
                            format!("{parent_dir}{index}"),
                        )));
                    }
                    handled = true;
                }
            }
            if handled {
                continue;
            }

            if let Some(rel) = token.strip_prefix("./") {
                let clean_rel = rel.strip_suffix(".png").unwrap_or(rel);
                tiles.push(Some(ResourceLocation::new(
                    namespace,
                    format!("{parent_dir}{clean_rel}"),
                )));
            } else if let Some(opt_rel) = token.strip_prefix("~/") {
                let clean_rel = opt_rel.strip_suffix(".png").unwrap_or(opt_rel);
                tiles.push(Some(ResourceLocation::new(
                    namespace,
                    format!("optifine/{clean_rel}"),
                )));
            } else if token.contains(':') {
                if let Ok(loc) = ResourceLocation::parse_texture_path(token) {
                    tiles.push(Some(loc));
                } else if let Ok(loc) = ResourceLocation::parse(token) {
                    tiles.push(Some(loc));
                }
            } else if token.contains('/') {
                let clean = token.strip_prefix("assets/").unwrap_or(token);
                tiles.push(Some(
                    ResourceLocation::parse_texture_path(clean)
                        .unwrap_or_else(|_| ResourceLocation::new(namespace, clean)),
                ));
            } else {
                let clean_token = token.strip_suffix(".png").unwrap_or(token);
                tiles.push(Some(ResourceLocation::new(
                    namespace,
                    format!("{parent_dir}{clean_token}"),
                )));
            }
        }
    }

    // Continuity's `TileAmountValidator`: reject rules whose tile count the method cannot use.
    if let Some((amount, at_least)) = requires {
        let count = tiles.len() as u32;
        let ok = if at_least {
            count >= amount
        } else {
            count == amount
        };
        if !ok {
            return None;
        }
    }

    // 3. Match Blocks / Match Tiles (Preserving context namespace)
    let mut match_blocks = Vec::new();
    if let Some(mb) = props.get("matchblocks") {
        for token in mb.split_whitespace() {
            match_blocks.push(BlockMatch::parse_with_namespace(token, namespace));
        }
    }

    let mut match_tiles = Vec::new();
    if let Some(mt) = props.get("matchtiles") {
        for token in mt.split_whitespace() {
            if let Some(loc) = parse_ctm_tile_matcher(token, namespace, parent_dir) {
                match_tiles.push(loc);
            }
        }
    }

    // Default match from filename if neither specified
    let file_stem = source_path
        .rsplit('/')
        .next()
        .unwrap_or(source_path)
        .strip_suffix(".properties")
        .unwrap_or(source_path);
    if match_blocks.is_empty() && match_tiles.is_empty() {
        if let Some(stripped) = file_stem.strip_prefix("block_") {
            match_blocks.push(BlockMatch::parse_with_namespace(stripped, namespace));
        } else {
            match_tiles.push(ResourceLocation::new(
                namespace,
                format!("block/{}", file_stem),
            ));
        }
    }

    // 4. Connect Logic
    let connect_logic = if let Some(ct) = props.get("connecttiles") {
        let list = ct
            .split_whitespace()
            .filter_map(|s| parse_ctm_tile_matcher(s, namespace, parent_dir))
            .collect();
        ConnectLogic::Textures(list)
    } else if let Some(cb) = props.get("connectblocks") {
        let list = cb
            .split_whitespace()
            .map(|s| {
                if s.contains(':') {
                    s.to_string()
                } else {
                    format!("{}:{}", namespace, s)
                }
            })
            .collect();
        ConnectLogic::BlockNames(list)
    } else if let Some(conn) = props.get("connect") {
        match conn.trim().to_lowercase().as_str() {
            "tile" => ConnectLogic::SameTile,
            "state" => ConnectLogic::SameState,
            _ => ConnectLogic::SameBlock,
        }
    } else if !match_tiles.is_empty() {
        ConnectLogic::SameTile
    } else {
        ConnectLogic::SameBlock
    };

    // 5. Faces — Continuity: unknown tokens are skipped, an empty result invalidates the rule,
    // and `all` covers every face even when mixed with other tokens.
    let mut faces = DirMask::all();
    if let Some(faces_str) = props.get("faces") {
        let mut custom_faces = DirMask::empty();
        let mut saw_all = false;
        for f in faces_str.split([' ', ',']).filter(|f| !f.is_empty()) {
            match f.to_lowercase().as_str() {
                "all" => {
                    saw_all = true;
                    break;
                }
                "sides" => {
                    custom_faces |= DirMask::NORTH | DirMask::SOUTH | DirMask::EAST | DirMask::WEST
                }
                "north" => custom_faces |= DirMask::NORTH,
                "south" => custom_faces |= DirMask::SOUTH,
                "east" => custom_faces |= DirMask::EAST,
                "west" => custom_faces |= DirMask::WEST,
                "up" | "top" => custom_faces |= DirMask::UP,
                "down" | "bottom" => custom_faces |= DirMask::DOWN,
                _ => {}
            }
        }
        if !saw_all {
            if custom_faces.is_empty() {
                return None;
            }
            faces = custom_faces;
        }
    }

    // 6. Weight / Priority
    let priority = props
        .get("weight")
        .and_then(|w| w.parse().ok())
        .unwrap_or(0);

    // 7. Biomes & Heights
    // `biomes=!a b` excludes the listed biomes (Continuity's `parseBiomes`).
    let (biomes, biomes_negated) = match props.get("biomes") {
        Some(raw) => {
            let trimmed = raw.trim();
            let (negated, list) = match trimmed.strip_prefix('!') {
                Some(rest) => (true, rest.trim()),
                None => (false, trimmed),
            };
            let entries: Vec<String> = list
                .split_whitespace()
                .map(|b| {
                    if b.contains(':') {
                        b.to_string()
                    } else {
                        format!("{}:{}", DEFAULT_NAMESPACE, b)
                    }
                })
                .collect();
            if entries.is_empty() && !negated {
                return None;
            }
            (Some(entries), negated)
        }
        None => (None, false),
    };

    let height_ranges = if let Some(h) = props.get("heights") {
        let mut ranges = Vec::new();
        for token in h.split_whitespace() {
            if let Some((min_s, max_s)) = token.split_once('-') {
                if let (Ok(min), Ok(max)) = (min_s.parse(), max_s.parse()) {
                    ranges.push((min, max));
                }
            } else if let Ok(val) = token.parse() {
                ranges.push((val, val));
            }
        }
        Some(ranges)
    } else if props.contains_key("minheight") || props.contains_key("maxheight") {
        // Continuity `parseLegacyHeights`: `minHeight` / `maxHeight` pair.
        let min_h = props
            .get("minheight")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(i32::MIN);
        let max_h = props
            .get("maxheight")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(i32::MAX);
        Some(vec![(min_h, max_h)])
    } else {
        None
    };

    // Continuity `parsePrioritize`: defaults to `true` when `matchTiles` is specified.
    let prioritized = props
        .get("prioritize")
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(!match_tiles.is_empty());

    let resource_condition = props.get("resourcecondition").cloned();

    let tint_index = props.get("tintindex").and_then(|t| t.parse().ok());
    let tint_block = props.get("tintblock").cloned();

    Some((
        CtmRule {
            name: file_stem.to_string(),
            source_path: source_path.to_string(),
            priority,
            pack_priority: 0,
            prioritized,
            is_overlay,
            method,
            tiles,
            tile_uv_rects: Vec::new(),
            match_blocks,
            match_tiles,
            connect_logic,
            faces,
            inner_seams,
            biomes,
            biomes_negated,
            height_ranges,
            tint_index,
            tint_block,
        },
        resource_condition,
    ))
}

/// Normalizes an OptiFine `matchTiles` / `connectTiles` token into a canonical atlas sprite
/// `ResourceLocation` (resolving `./` relative to `parent_dir`, `~/` to `optifine/`, and
/// stripping `.png` and any leading `textures/` prefix).
fn parse_ctm_tile_matcher(
    token: &str,
    default_namespace: &str,
    parent_dir: &str,
) -> Option<ResourceLocation> {
    let clean = token.strip_suffix(".png").unwrap_or(token).trim();
    if clean.is_empty() {
        return None;
    }
    if let Some(rel) = clean.strip_prefix("./") {
        if rel.is_empty() {
            return None;
        }
        return Some(ResourceLocation::new(
            default_namespace,
            format!("{parent_dir}{rel}"),
        ));
    }
    if let Some(opt_rel) = clean.strip_prefix("~/") {
        if opt_rel.is_empty() {
            return None;
        }
        return Some(ResourceLocation::new(
            default_namespace,
            format!("optifine/{opt_rel}"),
        ));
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
    let final_path = if !clean.contains(':') && !path.contains('/') {
        format!("block/{path}")
    } else {
        path.to_string()
    };
    Some(ResourceLocation::new(ns, final_path))
}
