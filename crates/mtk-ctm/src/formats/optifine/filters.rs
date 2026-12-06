use std::collections::HashMap;

use mtk_core::DirMask;

use crate::DEFAULT_NAMESPACE;
use mtk_resource::ResourceLocation;

pub(super) fn parse_random_weights(raw: Option<&String>) -> (Vec<f32>, f32) {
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

pub(super) fn parse_tiles(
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

pub(super) fn parse_faces(faces_opt: Option<&String>) -> Option<DirMask> {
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

pub(super) fn parse_biomes(biomes_opt: Option<&String>) -> Option<(Option<Vec<String>>, bool)> {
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

/// Parses Continuity `heights=` (and legacy `minHeight`/`maxHeight`), supporting `..` ranges,
/// hyphen ranges with negative numbers and parentheses, and space/comma delimiters.
pub(super) fn parse_heights(props: &HashMap<String, String>) -> Option<Option<Vec<(i32, i32)>>> {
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
pub(super) fn parse_ctm_tile_matcher(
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
