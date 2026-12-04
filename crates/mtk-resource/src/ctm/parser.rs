use crate::ctm::types::{
    BlockMatch, ConnectLogic, CtmMethod, CtmOrientationMode, CtmOverlayLayer, CtmRule, CtmSymmetry,
};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};
use mtk_core::DirMask;
use std::collections::{BTreeMap, HashMap};

pub(crate) fn parse_ctm_properties(
    source_path: &str,
    namespace: &str,
    content: &str,
) -> Option<CtmRule> {
    parse_ctm_properties_with_condition(source_path, namespace, content).map(|(rule, _)| rule)
}

/// Parses Java `.properties` text with `#`/`!`/`//` comments, trailing `\` line continuations,
/// and `=` or `:` key-value separators.
fn read_properties_map(content: &str) -> HashMap<String, String> {
    let mut props = HashMap::new();
    let mut logical_line = String::new();
    let mut continuing = false;

    let mut flush = |line: &str| {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('!')
            || trimmed.starts_with("//")
        {
            return;
        }
        // Find the first unescaped `=` or `:` separator.
        let sep_idx = trimmed.find(['=', ':']);
        if let Some(idx) = sep_idx {
            let k = trimmed[..idx].trim().to_ascii_lowercase();
            let v = trimmed[idx + 1..].trim().to_string();
            if !k.is_empty() {
                props.insert(k, v);
            }
        }
    };

    for raw in content.lines() {
        let line = if continuing {
            raw.trim_start()
        } else {
            let t = raw.trim_start();
            if t.is_empty() || t.starts_with('#') || t.starts_with('!') || t.starts_with("//") {
                continue;
            }
            t
        };

        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        let trailing_backslashes = trimmed_end
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count();
        if trailing_backslashes % 2 == 1 {
            logical_line.push_str(&trimmed_end[..trimmed_end.len() - 1]);
            continuing = true;
        } else {
            logical_line.push_str(trimmed_end);
            flush(&logical_line);
            logical_line.clear();
            continuing = false;
        }
    }
    if !logical_line.is_empty() {
        flush(&logical_line);
    }

    props
}

pub(crate) fn parse_ctm_properties_with_condition(
    source_path: &str,
    namespace: &str,
    content: &str,
) -> Option<(CtmRule, Option<String>)> {
    let props = read_properties_map(content);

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

    let (mut method, is_overlay, default_orient) = match method_str {
        "ctm" | "glass" => (CtmMethod::Full, false, CtmOrientationMode::Texture),
        "ctm_compact" => (
            CtmMethod::Compact {
                tile_replacements: BTreeMap::new(),
            },
            false,
            CtmOrientationMode::Texture,
        ),
        "horizontal" | "bookshelf" => (CtmMethod::Horizontal, false, CtmOrientationMode::Texture),
        "vertical" => (CtmMethod::Vertical, false, CtmOrientationMode::Texture),
        "horizontal+vertical" | "h+v" => (
            CtmMethod::HorizontalVertical,
            false,
            CtmOrientationMode::Texture,
        ),
        "vertical+horizontal" | "v+h" => (
            CtmMethod::VerticalHorizontal,
            false,
            CtmOrientationMode::Texture,
        ),
        "top" => (CtmMethod::Top, false, CtmOrientationMode::None),
        "repeat" | "overlay_repeat" => {
            let width: u32 = props.get("width").and_then(|w| w.parse().ok())?;
            let height: u32 = props.get("height").and_then(|h| h.parse().ok())?;
            if width == 0 || height == 0 {
                return None;
            }
            let symmetry = props
                .get("symmetry")
                .map(|s| CtmSymmetry::parse(s))
                .unwrap_or_default();
            (
                CtmMethod::Repeat {
                    width,
                    height,
                    symmetry,
                },
                method_str == "overlay_repeat",
                CtmOrientationMode::None,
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
            let random_loops = props
                .get("randomloops")
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|&v| v <= 9)
                .unwrap_or(0);
            let (weights, total_weight) = parse_random_weights(props.get("weights"));
            (
                CtmMethod::Random {
                    weights,
                    total_weight,
                    symmetry,
                    linked,
                    random_loops,
                },
                method_str == "overlay_random",
                CtmOrientationMode::None,
            )
        }
        "fixed" => (CtmMethod::Fixed, false, CtmOrientationMode::None),
        "overlay" => (CtmMethod::Overlay, true, CtmOrientationMode::None),
        "overlay_ctm" => (CtmMethod::Full, true, CtmOrientationMode::Texture),
        "overlay_fixed" => (CtmMethod::Fixed, true, CtmOrientationMode::None),
        "overlay_horizontal" => (CtmMethod::Horizontal, true, CtmOrientationMode::Texture),
        "overlay_vertical" => (CtmMethod::Vertical, true, CtmOrientationMode::Texture),
        "overlay_horizontal+vertical" | "overlay_h+v" => (
            CtmMethod::HorizontalVertical,
            true,
            CtmOrientationMode::Texture,
        ),
        "overlay_vertical+horizontal" | "overlay_v+h" => (
            CtmMethod::VerticalHorizontal,
            true,
            CtmOrientationMode::Texture,
        ),
        _ => return None,
    };

    let orientation_mode = props
        .get("orient")
        .and_then(|s| CtmOrientationMode::parse(s))
        .unwrap_or(default_orient);

    let overlay_layer = props
        .get("layer")
        .and_then(|s| CtmOverlayLayer::parse(s))
        .unwrap_or_default();

    // 2. Tiles — Continuity requires the property, splits on `[ ,]`, understands `<skip>`,
    // `<default>`, `a-b` ranges and `namespace:path` / relative / absolute spellings.
    let tiles = parse_tiles(props.get("tiles")?, namespace, parent_dir);

    // Continuity's `TileAmountValidator` + `RepeatCtmProperties.Validator`.
    let tile_count = tiles.len() as u32;
    let valid_tile_count = match &method {
        CtmMethod::Full => tile_count >= 47,
        CtmMethod::Compact { .. } => tile_count >= 5,
        CtmMethod::Horizontal | CtmMethod::Vertical => tile_count == 4,
        CtmMethod::HorizontalVertical | CtmMethod::VerticalHorizontal => tile_count == 7,
        CtmMethod::Top | CtmMethod::Fixed => tile_count == 1,
        CtmMethod::Overlay => tile_count >= 17,
        CtmMethod::Repeat { width, height, .. } => width.checked_mul(*height) == Some(tile_count),
        CtmMethod::Random { .. } => tile_count > 0,
    };
    if !valid_tile_count {
        return None;
    }

    // Continuity `CompactConnectingCtmProperties.parseTileReplacements`: `ctm.<0..46>=<tile>`.
    if let CtmMethod::Compact {
        ref mut tile_replacements,
    } = method
    {
        for (k, v) in &props {
            if let Some(idx_str) = k.strip_prefix("ctm.") {
                if let (Ok(ctm_idx), Ok(tile_idx)) = (idx_str.parse::<u8>(), v.parse::<usize>()) {
                    if ctm_idx < 47 && tile_idx < tiles.len() {
                        tile_replacements.insert(ctm_idx, tile_idx);
                    }
                }
            }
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

    // 4. Connect Logic + `connectBlocks` / `connectTiles`
    let connect_blocks: Vec<BlockMatch> = props
        .get("connectblocks")
        .map(|cb| {
            cb.split_whitespace()
                .map(|s| BlockMatch::parse_with_namespace(s, namespace))
                .collect()
        })
        .unwrap_or_default();

    let connect_tiles: Vec<ResourceLocation> = props
        .get("connecttiles")
        .map(|ct| {
            ct.split_whitespace()
                .filter_map(|s| parse_ctm_tile_matcher(s, namespace, parent_dir))
                .collect()
        })
        .unwrap_or_default();

    let base_connect = if let Some(conn) = props.get("connect") {
        match conn.trim().to_ascii_lowercase().as_str() {
            "tile" => ConnectLogic::SameTile,
            "state" => ConnectLogic::SameState,
            _ => ConnectLogic::SameBlock,
        }
    } else if !match_blocks.is_empty() {
        ConnectLogic::SameBlock
    } else if !match_tiles.is_empty() {
        ConnectLogic::SameTile
    } else {
        ConnectLogic::SameBlock
    };

    // For `method=overlay`, `connect_logic` is always the base `connect=` predicate (preventing
    // self-overlay) while `connect_blocks` and `connect_tiles` are AND-combined separately.
    // For non-overlay rules, preserve `connectTiles=` / `connectBlocks=` in `connect_logic` when
    // no explicit `connect=` was provided.
    let connect_logic = if matches!(method, CtmMethod::Overlay) {
        base_connect
    } else if !connect_tiles.is_empty() && !props.contains_key("connect") {
        ConnectLogic::Textures(connect_tiles.clone())
    } else if !connect_blocks.is_empty() && !props.contains_key("connect") {
        ConnectLogic::BlockNames(connect_blocks.iter().map(|b| b.block.clone()).collect())
    } else {
        base_connect
    };

    // 5. Faces — Continuity: unknown tokens are skipped, an empty result invalidates the rule,
    // and `all` covers every face even when mixed with other tokens.
    let faces = parse_faces(props.get("faces"))?;

    // 6. Weight / Priority
    let priority = props
        .get("weight")
        .and_then(|w| w.parse().ok())
        .unwrap_or(0);

    // 7. Biomes & Heights
    let (biomes, biomes_negated) = parse_biomes(props.get("biomes"))?;
    let height_ranges = parse_heights(&props)?;

    // Continuity `parsePrioritize`: defaults to `true` when `matchTiles` is specified.
    let prioritized = props
        .get("prioritize")
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(!match_tiles.is_empty());

    let resource_condition = props.get("resourcecondition").cloned();

    let tint_index = props
        .get("tintindex")
        .and_then(|t| t.parse::<i32>().ok())
        .filter(|&i| i >= 0);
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
            connect_blocks,
            connect_tiles,
            orientation_mode,
            overlay_layer,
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

fn parse_random_weights(raw: Option<&String>) -> (Vec<f32>, f32) {
    let mut weights = Vec::new();
    let mut total_weight = 0.0f32;
    let Some(w_str) = raw else {
        return (weights, total_weight);
    };
    for token in w_str.split([' ', ',']).filter(|t| !t.is_empty()) {
        let mut push = |weight: u32| {
            weights.push(weight as f32);
            total_weight += weight as f32;
        };
        if let Some((min_s, max_s)) = token.split_once('-') {
            if let (Ok(min), Ok(max)) = (min_s.parse::<u32>(), max_s.parse::<u32>()) {
                if min > 0 && max >= min {
                    for weight in min..=max {
                        push(weight);
                    }
                    continue;
                }
            }
        }
        if let Ok(weight) = token.parse::<u32>() {
            if weight > 0 {
                push(weight);
            }
        }
    }
    (weights, total_weight)
}

fn parse_tiles(
    tiles_str: &str,
    namespace: &str,
    parent_dir: &str,
) -> Vec<Option<ResourceLocation>> {
    let mut tiles = Vec::new();
    for token in tiles_str
        .split([' ', ','])
        .filter(|token| !token.is_empty())
    {
        if token.ends_with("<skip>")
            || token.ends_with("<skip>.png")
            || token.ends_with("<default>")
            || token.ends_with("<default>.png")
        {
            tiles.push(None);
            continue;
        }

        if let Some((start_s, end_s)) = token.split_once('-') {
            if let (Ok(start), Ok(end)) = (start_s.parse::<u32>(), end_s.parse::<u32>()) {
                if start <= end {
                    for index in start..=end {
                        tiles.push(Some(ResourceLocation::new(
                            namespace,
                            format!("{parent_dir}{index}"),
                        )));
                    }
                    continue;
                }
            }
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
        } else if let Some(opt_rel) = token.strip_prefix('/') {
            let clean_rel = opt_rel.strip_suffix(".png").unwrap_or(opt_rel);
            tiles.push(Some(ResourceLocation::new(
                namespace,
                format!("optifine/{clean_rel}"),
            )));
        } else if let Some((ns, raw_path)) = token.split_once(':') {
            let clean = raw_path.strip_suffix(".png").unwrap_or(raw_path);
            let stripped = clean.strip_prefix("textures/").unwrap_or(clean);
            let final_path = if !stripped.contains('/') {
                format!("block/{stripped}")
            } else {
                stripped.to_string()
            };
            tiles.push(Some(ResourceLocation::new(ns, final_path)));
        } else if token.contains('/') {
            let clean = token
                .strip_prefix("assets/minecraft/")
                .or_else(|| token.strip_prefix("assets/"))
                .unwrap_or(token);
            let clean = clean.strip_suffix(".png").unwrap_or(clean);
            let stripped = clean.strip_prefix("textures/").unwrap_or(clean);
            tiles.push(Some(ResourceLocation::new(namespace, stripped)));
        } else {
            let clean_token = token.strip_suffix(".png").unwrap_or(token);
            tiles.push(Some(ResourceLocation::new(
                namespace,
                format!("{parent_dir}{clean_token}"),
            )));
        }
    }
    tiles
}

fn parse_faces(faces_opt: Option<&String>) -> Option<DirMask> {
    let Some(faces_str) = faces_opt else {
        return Some(DirMask::ALL);
    };
    let mut custom_faces = DirMask::empty();
    for f in faces_str.split([' ', ',']).filter(|f| !f.is_empty()) {
        match f.to_ascii_lowercase().as_str() {
            "all" => return Some(DirMask::ALL),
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
    if custom_faces.is_empty() {
        None
    } else {
        Some(custom_faces)
    }
}

fn parse_biomes(biomes_opt: Option<&String>) -> Option<(Option<Vec<String>>, bool)> {
    let Some(raw) = biomes_opt else {
        return Some((None, false));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (negated, list) = match trimmed.strip_prefix('!') {
        Some(rest) => (true, rest.trim()),
        None => (false, trimmed),
    };
    let entries: Vec<String> = list
        .split_whitespace()
        .map(|b| {
            let low = b.to_ascii_lowercase();
            if low.contains(':') {
                low
            } else {
                format!("{DEFAULT_NAMESPACE}:{low}")
            }
        })
        .collect();
    if entries.is_empty() && !negated {
        return None;
    }
    Some((Some(entries), negated))
}

/// Parses Continuity `heights=` (and legacy `minHeight`/`maxHeight`), supporting `..` ranges
/// (`..64`, `0..`, `-64..0`), hyphen ranges with negative numbers and parentheses
/// (`(-64)-(-10)`, `-64-0`, `20-10`), and space/comma delimiters.
fn parse_heights(props: &HashMap<String, String>) -> Option<Option<Vec<(i32, i32)>>> {
    if let Some(h) = props.get("heights") {
        let mut ranges = Vec::new();
        for token in h.split([' ', ',']).filter(|t| !t.is_empty()) {
            if let Some((min_s, max_s)) = token.split_once("..") {
                match (min_s.is_empty(), max_s.is_empty()) {
                    (false, true) => {
                        if let Ok(min) = min_s.parse::<i32>() {
                            ranges.push((min, i32::MAX));
                        }
                    }
                    (true, false) => {
                        if let Ok(max) = max_s.parse::<i32>() {
                            ranges.push((i32::MIN, max));
                        }
                    }
                    (false, false) => {
                        if let (Ok(a), Ok(b)) = (min_s.parse::<i32>(), max_s.parse::<i32>()) {
                            ranges.push((a.min(b), a.max(b)));
                        }
                    }
                    (true, true) => {}
                }
            } else {
                let cleaned: String = token.chars().filter(|&c| c != '(' && c != ')').collect();
                if cleaned.is_empty() {
                    continue;
                }
                let start_search = usize::from(cleaned.starts_with('-'));
                if let Some(rel_sep) = cleaned[start_search..].find('-') {
                    let sep = start_search + rel_sep;
                    if let (Ok(a), Ok(b)) = (
                        cleaned[..sep].parse::<i32>(),
                        cleaned[sep + 1..].parse::<i32>(),
                    ) {
                        ranges.push((a.min(b), a.max(b)));
                    }
                } else if let Ok(val) = cleaned.parse::<i32>() {
                    ranges.push((val, val));
                }
            }
        }
        if ranges.is_empty() {
            return None;
        }
        return Some(Some(ranges));
    }

    if props.contains_key("minheight") || props.contains_key("maxheight") {
        let min_h = props
            .get("minheight")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(i32::MIN);
        let max_h = props
            .get("maxheight")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(i32::MAX);
        return Some(Some(vec![(min_h.min(max_h), min_h.max(max_h))]));
    }

    Some(None)
}

/// Normalizes an OptiFine `matchTiles` / `connectTiles` token into a canonical atlas sprite
/// `ResourceLocation` matching Continuity `PropertiesParsingHelper.parseMatchTiles`.
fn parse_ctm_tile_matcher(
    token: &str,
    default_namespace: &str,
    parent_dir: &str,
) -> Option<ResourceLocation> {
    let clean = token.trim().strip_suffix(".png").unwrap_or(token.trim());
    if clean.is_empty() {
        return None;
    }

    let (ns_opt, mut path) = match clean.split_once(':') {
        Some((ns, p)) => (Some(ns), p.to_string()),
        None => (None, clean.to_string()),
    };

    let mut ns = ns_opt;
    if ns.is_none() {
        if let Some(rest) = path.strip_prefix("assets/minecraft/") {
            path = rest.to_string();
        } else if let Some(rest) = path.strip_prefix("./") {
            if rest.is_empty() {
                return None;
            }
            path = format!("{parent_dir}{rest}");
        } else if let Some(rest) = path.strip_prefix("~/") {
            if rest.is_empty() {
                return None;
            }
            path = format!("optifine/{rest}");
        } else if let Some(rest) = path.strip_prefix('/') {
            if rest.is_empty() {
                return None;
            }
            path = format!("optifine/{rest}");
        }
    }

    if let Some(rest) = path.strip_prefix("textures/") {
        path = rest.to_string();
    } else if path.starts_with("optifine/") {
        if ns.is_none() {
            ns = Some(default_namespace);
        }
    } else if !path.contains('/') {
        path = format!("block/{path}");
    }

    let path = path.trim_start_matches('/');
    if path.is_empty() {
        return None;
    }
    Some(ResourceLocation::new(ns.unwrap_or(DEFAULT_NAMESPACE), path))
}
