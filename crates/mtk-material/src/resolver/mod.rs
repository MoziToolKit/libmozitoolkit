use mtk_resource::ResourceLocation;
use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation};
use std::collections::HashMap;

/// Generic helper to clean a raw material or texture name into a normalized identifier stem.
pub(crate) fn clean_identifier(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();

    // 1. Strip file extensions
    if let Some(stripped) = s.strip_suffix(".png").or_else(|| s.strip_suffix(".jpg")) {
        s = stripped.to_string();
    }

    // 2. Strip blender duplicate suffixes (".001", "_001")
    if let Some(idx) = s.rfind('.') {
        if s[idx + 1..].chars().all(|c| c.is_ascii_digit()) {
            s = s[..idx].to_string();
        }
    }

    // 3. Strip canonical Minecraft namespace and path prefixes
    if let Some(rest) = s
        .strip_prefix("minecraft:")
        .or_else(|| s.strip_prefix("tex/minecraft/"))
    {
        s = rest.to_string();
    }

    let prefixes = [
        "textures/block/",
        "textures/entity/",
        "textures/item/",
        "textures/banner/",
        "textures/painting/",
        "textures/",
        "block/",
        "entity/",
        "item/",
        "painting/",
    ];

    for prefix in prefixes {
        if s.starts_with(prefix) {
            s = s[prefix.len()..].to_string();
            break;
        }
    }

    if !s.contains('/') {
        s = s.replace([' ', '-'], "_");
    }

    s
}

#[inline]
fn get_fluid_candidates(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "water" | "minecraft:water" | "stationary_water" | "water_still" => {
            Some(&["block/water_still", "block/water_flow"])
        }
        "flowing_water" | "minecraft:flowing_water" | "water_flow" => {
            Some(&["block/water_flow", "block/water_still"])
        }
        "lava" | "minecraft:lava" | "stationary_lava" | "lava_still" => {
            Some(&["block/lava_still", "block/lava_flow"])
        }
        "flowing_lava" | "minecraft:flowing_lava" | "lava_flow" => {
            Some(&["block/lava_flow", "block/lava_still"])
        }
        _ => None,
    }
}

/// Resolve a raw material name to a dedicated animated sprite, if one exists.
///
/// This is the shared animation-routing policy used by both the voxel mesher and
/// the external-mesh material remapper. It checks the exact string first, then the
/// parsed resource location, the cleaned identifier, and finally user aliases.
pub fn resolve_animated_sprite<'a>(
    raw_material_name: &str,
    custom_aliases: Option<&HashMap<String, Vec<String>>>,
    address_map: &'a AtlasAddressMap,
) -> Option<(ResourceLocation, &'a AtlasSpriteLocation)> {
    if address_map.anim_sprites.is_empty() {
        return None;
    }
    let raw = raw_material_name.trim();
    if raw.is_empty() {
        return None;
    }

    // 0. Direct O(1) lookup on the raw string first (avoids cleaning for standard texture paths).
    if let Some(sprite) = address_map.lookup_animated_str(raw) {
        if let Ok(loc) = ResourceLocation::parse_texture_path(raw) {
            return Some((loc, sprite));
        }
        if let Ok(loc) = ResourceLocation::parse(raw) {
            return Some((loc, sprite));
        }
    }

    // 1. Parsed resource location.
    if let Ok(loc) = ResourceLocation::parse(raw) {
        if let Some(sprite) = address_map.lookup_animated(&loc) {
            return Some((loc, sprite));
        }
    }

    // 2. Built-in fluid alias prioritization
    let cleaned = clean_identifier(raw);
    if let Some(candidates) = get_fluid_candidates(raw).or_else(|| get_fluid_candidates(&cleaned)) {
        for &cand in candidates {
            if let Some(sprite) = address_map.lookup_animated_str(cand) {
                let loc = ResourceLocation::parse(cand)
                    .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                return Some((loc, sprite));
            }
        }
    }

    // 3. Cleaned identifier.
    if cleaned != raw {
        if let Some(sprite) = address_map.lookup_animated_str(&cleaned) {
            if let Ok(loc) = ResourceLocation::parse(&cleaned) {
                return Some((loc, sprite));
            }
        }
    }

    // 4. Custom alias table.
    if let Some(aliases) = custom_aliases {
        if let Some(candidates) = aliases.get(raw).or_else(|| aliases.get(&cleaned)) {
            for cand in candidates {
                if let Some(sprite) = address_map.lookup_animated_str(cand) {
                    let loc = ResourceLocation::parse(cand)
                        .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand.as_str()));
                    return Some((loc, sprite));
                }
            }
        }
    }

    None
}

/// Extract `[total_frames, frametime, interpolate]` and `[frame_width, frame_height, 0]`
/// from an atlas sprite. Static sprites return safe defaults.
pub fn extract_animation_metrics(sprite: Option<&AtlasSpriteLocation>) -> ([f32; 3], [f32; 3]) {
    if let Some(sprite) = sprite {
        if sprite.is_animated {
            let total_frames = sprite.frame_count.max(1) as f32;
            let frametime = sprite
                .animation
                .as_ref()
                .map(|a| a.frametime as f32)
                .unwrap_or(1.0)
                .max(1.0);
            let interpolate = if sprite
                .animation
                .as_ref()
                .map(|a| a.interpolate)
                .unwrap_or(false)
            {
                1.0
            } else {
                0.0
            };
            return (
                [total_frames, frametime, interpolate],
                [
                    sprite.frame_size[0] as f32,
                    sprite.frame_size[1] as f32,
                    0.0,
                ],
            );
        }
    }
    ([1.0, 1.0, 0.0], [16.0, 16.0, 0.0])
}

/// Unified data-driven resolver for mapping raw DCC material names to canonical AtlasSpriteLocations.
pub struct MaterialResolver;

impl MaterialResolver {
    /// Resolve a raw material name to a target Atlas Sprite Location using optional external alias table.
    pub fn resolve<'a>(
        raw_material_name: &str,
        custom_aliases: Option<&HashMap<String, Vec<String>>>,
        address_map: &'a AtlasAddressMap,
    ) -> Option<(ResourceLocation, &'a AtlasSpriteLocation)> {
        let cleaned = clean_identifier(raw_material_name);

        // 0. Built-in fluid alias prioritization for un-prefixed or block-prefixed names.
        // Prevents bare "water" or "lava" from missing or colliding with non-block textures,
        // but never hijacks paths that explicitly target other categories like
        // "painting/water", "item/water_bucket", or "entity/xxx".
        let has_non_block_path = raw_material_name.contains('/')
            && !raw_material_name.starts_with("block/")
            && !raw_material_name.starts_with("textures/block/")
            && !raw_material_name.starts_with("minecraft:block/");

        if !has_non_block_path {
            if let Some(candidates) =
                get_fluid_candidates(raw_material_name).or_else(|| get_fluid_candidates(&cleaned))
            {
                for &cand in candidates {
                    if let Some(sprite_loc) = address_map.lookup_str(cand) {
                        let res_loc = ResourceLocation::parse(cand)
                            .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                        return Some((res_loc, sprite_loc));
                    }
                }
            }
        }

        // 1. Direct O(1) lookup attempt on raw name
        if let Some(loc) = address_map.lookup_str(raw_material_name) {
            if let Ok(res_loc) = ResourceLocation::parse(raw_material_name) {
                return Some((res_loc, loc));
            }
        }

        // 1b. Direct O(1) lookup with default 'minecraft:' namespace if missing
        if !raw_material_name.contains(':') {
            let with_ns = format!("minecraft:{}", raw_material_name);
            if let Some(loc) = address_map.lookup_str(&with_ns) {
                if let Ok(res_loc) = ResourceLocation::parse(&with_ns) {
                    return Some((res_loc, loc));
                }
            }
        }

        // 2. Direct O(1) lookup attempt on cleaned name
        if let Some(loc) = address_map.lookup_str(&cleaned) {
            if let Ok(res_loc) = ResourceLocation::parse(&cleaned) {
                return Some((res_loc, loc));
            }
        }

        // 4. Search external / user-provided alias table
        if let Some(alias_map) = custom_aliases {
            // Check raw name
            if let Some(candidates) = alias_map.get(raw_material_name) {
                for cand in candidates {
                    if let Some(sprite_loc) = address_map.lookup_str(cand) {
                        let res_loc = ResourceLocation::parse(cand)
                            .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                        return Some((res_loc, sprite_loc));
                    }
                }
            }

            // Check cleaned name
            if cleaned != raw_material_name {
                if let Some(candidates) = alias_map.get(&cleaned) {
                    for cand in candidates {
                        if let Some(sprite_loc) = address_map.lookup_str(cand) {
                            let res_loc = ResourceLocation::parse(cand)
                                .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                            return Some((res_loc, sprite_loc));
                        }
                    }
                }
            }
        }

        // 3.6 Special built-in canonical aliases (End Portal, Gateway, Conduit, Banner, Hanging Signs)
        if raw_material_name.contains("end_portal")
            || raw_material_name.contains("end_gateway")
            || cleaned == "end_portal"
            || cleaned == "end_gateway"
        {
            for &cand in &[
                "entity/end_portal/end_portal",
                "entity/end_portal",
                "block/end_portal",
            ] {
                if let Some(sprite_loc) = address_map.lookup_str(cand) {
                    let res_loc = ResourceLocation::parse(cand)
                        .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                    return Some((res_loc, sprite_loc));
                }
            }
        }

        if cleaned == "conduit" || raw_material_name.contains("conduit") {
            for &cand in &["entity/conduit/base", "block/conduit"] {
                if let Some(sprite_loc) = address_map.lookup_str(cand) {
                    let res_loc = ResourceLocation::parse(cand)
                        .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                    return Some((res_loc, sprite_loc));
                }
            }
        }

        if cleaned == "banner" || cleaned == "banner_base" || cleaned == "base" {
            for &cand in &["entity/banner/banner_base", "entity/banner/base"] {
                if let Some(sprite_loc) = address_map.lookup_str(cand) {
                    let res_loc = ResourceLocation::parse(cand)
                        .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                    return Some((res_loc, sprite_loc));
                }
            }
        }

        if cleaned == "decorated_pot"
            || cleaned == "decorated_pot_base"
            || cleaned == "decorated_pot_side"
            || raw_material_name.contains("decorated_pot")
        {
            for &cand in &[
                "entity/decorated_pot/decorated_pot_side",
                "entity/decorated_pot/decorated_pot_base",
            ] {
                if let Some(sprite_loc) = address_map.lookup_str(cand) {
                    let res_loc = ResourceLocation::parse(cand)
                        .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                    return Some((res_loc, sprite_loc));
                }
            }
        }

        if cleaned.contains("pottery_pattern") {
            let cand = format!("entity/decorated_pot/{}", cleaned);
            if let Some(sprite_loc) = address_map.lookup_str(&cand) {
                let res_loc = ResourceLocation::parse(&cand)
                    .unwrap_or_else(|_| ResourceLocation::new("minecraft", &cand));
                return Some((res_loc, sprite_loc));
            }
        }

        if raw_material_name.contains("sign") {
            let clean_raw = raw_material_name
                .strip_prefix("minecraft:")
                .unwrap_or(raw_material_name);
            let raw_stem = clean_raw.rsplit('/').next().unwrap_or("");
            let pure_wood = raw_stem
                .strip_suffix("_wall_hanging_sign")
                .or_else(|| raw_stem.strip_suffix("_hanging_sign"))
                .or_else(|| raw_stem.strip_suffix("_wall_hanging"))
                .or_else(|| raw_stem.strip_suffix("_hanging"))
                .or_else(|| raw_stem.strip_suffix("_wall_sign"))
                .or_else(|| raw_stem.strip_suffix("_sign"))
                .unwrap_or(raw_stem);

            let is_hanging = raw_material_name.contains("hanging");
            let candidates = if is_hanging {
                vec![
                    format!("entity/signs/hanging/{}", pure_wood),
                    format!("block/{}_hanging_sign", pure_wood),
                    format!("entity/signs/{}", pure_wood),
                    format!("block/{}_sign", pure_wood),
                    format!("block/{}_planks", pure_wood),
                ]
            } else {
                vec![
                    format!("entity/signs/{}", pure_wood),
                    format!("block/{}_sign", pure_wood),
                    format!("entity/signs/hanging/{}", pure_wood),
                    format!("block/{}_hanging_sign", pure_wood),
                    format!("block/{}_planks", pure_wood),
                ]
            };

            for cand in &candidates {
                if let Some(sprite_loc) = address_map.lookup_str(cand) {
                    let res_loc = ResourceLocation::parse(cand)
                        .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                    return Some((res_loc, sprite_loc));
                }
            }
        }

        // 5. Default standard Minecraft category fallbacks
        let fallbacks = [
            format!("block/{}", cleaned),
            format!("item/{}", cleaned),
            format!("entity/{}", cleaned),
            format!("painting/{}", cleaned),
            cleaned.clone(),
        ];

        for cand in &fallbacks {
            if let Some(sprite_loc) = address_map.lookup_str(cand) {
                let res_loc = ResourceLocation::parse(cand)
                    .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                return Some((res_loc, sprite_loc));
            }
        }

        // 6. Cross-version vanilla rename fallback (`chain` <-> `iron_chain`, `grass` <-> `short_grass`).
        let is_vanilla_namespace =
            !raw_material_name.contains(':') || raw_material_name.starts_with("minecraft:");
        if is_vanilla_namespace {
            if let Some(alias) = mtk_resource::vanilla_renamed_block_alias(cleaned.as_str()) {
                let alias_cands = if raw_material_name.contains("item/") {
                    [format!("item/{}", alias), format!("block/{}", alias)]
                } else {
                    [format!("block/{}", alias), format!("item/{}", alias)]
                };
                for cand in &alias_cands {
                    if let Some(sprite_loc) = address_map.lookup_str(cand) {
                        let res_loc = ResourceLocation::parse(cand)
                            .unwrap_or_else(|_| ResourceLocation::new("minecraft", cand));
                        return Some((res_loc, sprite_loc));
                    }
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_identifier() {
        assert_eq!(clean_identifier("block/stone.png"), "stone");
        assert_eq!(clean_identifier("minecraft:stone.001"), "stone");
        assert_eq!(
            clean_identifier("textures/block/grass_block_top"),
            "grass_block_top"
        );
    }

    #[test]
    fn test_cross_version_vanilla_rename_texture_fallback() {
        let mut map = AtlasAddressMap::new();
        map.sprites.insert(
            ResourceLocation::new("minecraft", "block/chain"),
            AtlasSpriteLocation {
                category: "blocks".to_string(),
                ..Default::default()
            },
        );
        let (loc, _) = MaterialResolver::resolve("minecraft:block/iron_chain", None, &map)
            .expect("iron_chain should fall back to block/chain when 1.21 pack has chain");
        assert_eq!(loc.to_string(), "minecraft:block/chain");
    }
}
