//! OptiFine / MCPatcher / Continuity `.properties` CTM format parser.

mod filters;

use std::collections::{BTreeMap, HashMap};

use crate::ctm::model::{
    BlockMatch, ConnectLogic, CtmMethod, CtmOrientationMode, CtmOverlayLayer, CtmRule, CtmSymmetry,
};
use crate::identifier::ResourceLocation;

use filters::{
    parse_biomes, parse_ctm_tile_matcher, parse_faces, parse_heights, parse_random_weights,
    parse_tiles,
};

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
    let props = read_properties_map(content);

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

    let tiles = parse_tiles(props.get("tiles")?, namespace, parent_dir);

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

    let connect_logic = if matches!(method, CtmMethod::Overlay) {
        base_connect
    } else if !connect_tiles.is_empty() && !props.contains_key("connect") {
        ConnectLogic::Textures(connect_tiles.clone())
    } else if !connect_blocks.is_empty() && !props.contains_key("connect") {
        ConnectLogic::BlockNames(connect_blocks.iter().map(|b| b.block.clone()).collect())
    } else {
        base_connect
    };

    let faces = parse_faces(props.get("faces"))?;
    let priority = props
        .get("weight")
        .and_then(|w| w.parse().ok())
        .unwrap_or(0);
    let (biomes, biomes_negated) = parse_biomes(props.get("biomes"))?;
    let height_ranges = parse_heights(&props)?;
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
