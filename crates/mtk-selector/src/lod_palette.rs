//! Prebaked `.mtkcache` `average_color` & biome tint lookup table for Distant Horizons-style
//! simplified 6-face LOD meshing.
//!
//! Resolves each canonical blockstate string at most once into compact RGB8 per-face colors
//! (`+Y` top, sides, `-Y` bottom), opacity class, and biome tint channel, avoiding repeated
//! model/atlas/string lookups inside the voxel meshing hot loop.

use std::sync::{Arc, RwLock};

use mtk_core::Direction;
use mtk_cull::{is_non_mesh_placeholder_block, parse_block_name_and_props};
use mtk_material::{
    compute_face_tint, get_unit_cube_tint_indices, resolve_biome_color_set_with_colormaps,
    BiomeResolver, MaterialResolver, VanillaColormaps, TINT_TYPE_DRY_FOLIAGE, TINT_TYPE_FOLIAGE,
    TINT_TYPE_GRASS, TINT_TYPE_HARDCODED, TINT_TYPE_NONE, TINT_TYPE_WATER,
};
use mtk_model::BakedModelDatabase;
use mtk_texture::{AtlasAddressMap, SpriteAlphaMode};
use rustc_hash::FxHashMap;

/// Visibility / culling class of a block in LOD 1/2 (6-face simplified cube representation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LodBlockKind {
    /// Skipped completely at LOD distance (air, tiny non-volume flora, torches, rails).
    Air = 0,
    /// Fully solid 6-face cube that occludes neighbor faces.
    Opaque = 1,
    /// Non-occluding cube (leaves, fences, stairs, glass-like cutouts) rendered in opaque pass.
    Cutout = 2,
    /// Semi-transparent cube (water, stained glass, ice, honey, slime, portals).
    Translucent = 3,
}

/// Compact per-blockstate appearance for fast LOD meshing (no heap allocation in hot loops).
#[derive(Debug, Clone, Copy)]
pub struct LodBlockInfo {
    pub kind: LodBlockKind,
    /// Base average sRGB color for `[top (+Y), side (±X/±Z), bottom (-Y)]`.
    pub face_srgb: [[u8; 3]; 3],
    /// Tint type per face (`mtk_material::TINT_TYPE_*`).
    pub face_tint: [u8; 3],
    /// Optional hardcoded tint multiplier (e.g. birch/spruce/redstone) when `face_tint == HARDCODED`.
    pub hardcoded_tint: [u8; 3],
    /// Alpha byte (`255` for opaque/cutout, `< 255` for translucent fluids/glass).
    pub alpha: u8,
}

impl LodBlockInfo {
    pub const AIR: Self = Self {
        kind: LodBlockKind::Air,
        face_srgb: [[0, 0, 0]; 3],
        face_tint: [TINT_TYPE_NONE; 3],
        hardcoded_tint: [255, 255, 255],
        alpha: 0,
    };

    /// Iconic magenta fallback color for unknown blocks missing from `.mtkcache`.
    pub const UNKNOWN: Self = Self {
        kind: LodBlockKind::Opaque,
        face_srgb: [[232, 32, 232]; 3],
        face_tint: [TINT_TYPE_NONE; 3],
        hardcoded_tint: [255, 255, 255],
        alpha: 255,
    };

    #[inline]
    pub fn is_air(self) -> bool {
        self.kind == LodBlockKind::Air
    }

    /// Computes final packed sRGB `RGBA8` (`0xAABBGGRR`) for `face_slot` (`0=top, 1=side, 2=bottom`)
    /// given a resolved biome color set.
    #[inline]
    pub fn packed_color_for_face(self, face_slot: usize, biome: &BiomeLodColors) -> u32 {
        let base = self.face_srgb[face_slot];
        let tint_rgb = match self.face_tint[face_slot] {
            TINT_TYPE_GRASS => biome.grass,
            TINT_TYPE_FOLIAGE => biome.foliage,
            TINT_TYPE_DRY_FOLIAGE => biome.dry_foliage,
            TINT_TYPE_WATER => biome.water,
            TINT_TYPE_HARDCODED => self.hardcoded_tint,
            _ => [255, 255, 255],
        };
        let r = ((base[0] as u16 * tint_rgb[0] as u16 + 127) / 255) as u8;
        let g = ((base[1] as u16 * tint_rgb[1] as u16 + 127) / 255) as u8;
        let b = ((base[2] as u16 * tint_rgb[2] as u16 + 127) / 255) as u8;
        pack_rgba8(r, g, b, self.alpha)
    }
}

/// Pre-resolved sRGB8 biome tint colors for one biome identifier.
#[derive(Debug, Clone, Copy)]
pub struct BiomeLodColors {
    pub grass: [u8; 3],
    pub foliage: [u8; 3],
    pub dry_foliage: [u8; 3],
    pub water: [u8; 3],
}

impl Default for BiomeLodColors {
    fn default() -> Self {
        Self {
            grass: [145, 189, 89],
            foliage: [119, 171, 47],
            dry_foliage: [163, 134, 70],
            water: [63, 118, 228],
        }
    }
}

/// Shared, lazily-cached blockstate & biome lookup table backed by `.mtkcache`.
pub struct LodPaletteResolver {
    model_db: Option<Arc<BakedModelDatabase>>,
    atlas_map: Option<Arc<AtlasAddressMap>>,
    biome_resolver: Option<Arc<BiomeResolver>>,
    colormaps: Option<Arc<VanillaColormaps>>,
    block_cache: RwLock<FxHashMap<String, LodBlockInfo>>,
    biome_cache: RwLock<FxHashMap<String, BiomeLodColors>>,
}

impl LodPaletteResolver {
    pub fn new(
        model_db: Option<Arc<BakedModelDatabase>>,
        atlas_map: Option<Arc<AtlasAddressMap>>,
        biome_resolver: Option<Arc<BiomeResolver>>,
        colormaps: Option<Arc<VanillaColormaps>>,
    ) -> Self {
        Self {
            model_db,
            atlas_map,
            biome_resolver,
            colormaps,
            block_cache: RwLock::new(FxHashMap::default()),
            biome_cache: RwLock::new(FxHashMap::default()),
        }
    }

    /// Resolves `state_str` into its cached [`LodBlockInfo`].
    pub fn resolve_block(&self, state_str: &str) -> LodBlockInfo {
        if state_str.is_empty() || state_str == "minecraft:air" {
            return LodBlockInfo::AIR;
        }
        if let Ok(guard) = self.block_cache.read() {
            if let Some(&info) = guard.get(state_str) {
                return info;
            }
        }
        let computed = self.compute_block_info(state_str);
        if let Ok(mut guard) = self.block_cache.write() {
            guard.insert(state_str.to_string(), computed);
        }
        computed
    }

    /// Resolves a biome identifier into cached sRGB8 biome tint colors.
    pub fn resolve_biome(&self, biome_id: &str) -> BiomeLodColors {
        if let Ok(guard) = self.biome_cache.read() {
            if let Some(&cols) = guard.get(biome_id) {
                return cols;
            }
        }
        let (set, _, _, _) =
            resolve_biome_color_set_with_colormaps(biome_id, None, None, self.colormaps.as_deref());
        let cols = BiomeLodColors {
            grass: linear_rgba_to_srgb8(set.grass),
            foliage: linear_rgba_to_srgb8(set.foliage),
            dry_foliage: linear_rgba_to_srgb8(set.dry_foliage),
            water: linear_rgba_to_srgb8(set.water),
        };
        if let Ok(mut guard) = self.biome_cache.write() {
            guard.insert(biome_id.to_string(), cols);
        }
        cols
    }

    fn compute_block_info(&self, state_str: &str) -> LodBlockInfo {
        if is_non_mesh_placeholder_block(state_str) {
            return LodBlockInfo::AIR;
        }
        let (clean_block, _props) = parse_block_name_and_props(state_str);
        let short_name = clean_block
            .strip_prefix("minecraft:")
            .unwrap_or(&clean_block);

        if is_skipped_lod_decoration(short_name) {
            return LodBlockInfo::AIR;
        }

        // Procedural fluids (water / lava) do not live as standard JSON block models in model_db.
        if short_name == "water" || short_name == "bubble_column" {
            let base = self
                .lookup_tex_average_srgb("minecraft:block/water_still")
                .unwrap_or([160, 185, 220]);
            return LodBlockInfo {
                kind: LodBlockKind::Translucent,
                face_srgb: [base; 3],
                face_tint: [TINT_TYPE_WATER; 3],
                hardcoded_tint: [255, 255, 255],
                alpha: 180,
            };
        }
        if short_name == "lava" {
            let base = self
                .lookup_tex_average_srgb("minecraft:block/lava_still")
                .unwrap_or([228, 92, 22]);
            return LodBlockInfo {
                kind: LodBlockKind::Opaque,
                face_srgb: [base; 3],
                face_tint: [TINT_TYPE_NONE; 3],
                hardcoded_tint: [255, 255, 255],
                alpha: 255,
            };
        }

        let is_translucent = is_translucent_lod_block(short_name);
        let is_cutout = is_cutout_lod_block(short_name);

        // 1. Prefer BakedModelDatabase face textures so grass_block, logs, snowy variants,
        //    terracotta, etc. automatically get exact per-face average_color + tint_index.
        if let Some(model_db) = self.model_db.as_deref() {
            if let Some(model) = model_db.get(state_str) {
                let mut face_tex: [Option<&str>; 3] = [None, None, None];
                let mut face_tint_idx: [i16; 3] = [-1, -1, -1];
                let mut any_tex: Option<&str> = None;
                let mut any_tint_idx: i16 = -1;

                for elem in &model.elements {
                    for (&dir, bf) in &elem.faces {
                        if bf.texture.is_empty() {
                            continue;
                        }
                        if any_tex.is_none() {
                            any_tex = Some(bf.texture.as_str());
                            any_tint_idx = bf.tint_index;
                        }
                        let slot = direction_to_lod_slot(dir);
                        if face_tex[slot].is_none() {
                            face_tex[slot] = Some(bf.texture.as_str());
                            face_tint_idx[slot] = bf.tint_index;
                        }
                    }
                }

                let mut face_srgb = [[180u8; 3]; 3];
                let mut face_tint = [TINT_TYPE_NONE; 3];
                let mut hardcoded_tint = [255u8; 3];
                let mut any_resolved = false;
                let mut sprite_translucent = false;

                for slot in 0..3 {
                    let tex = face_tex[slot].or(any_tex);
                    let tidx = if face_tex[slot].is_some() {
                        face_tint_idx[slot]
                    } else {
                        any_tint_idx
                    };
                    if let Some(tex_key) = tex {
                        if let Some((rgb, alpha_mode)) = self.lookup_tex_appearance(tex_key) {
                            face_srgb[slot] = rgb;
                            any_resolved = true;
                            if alpha_mode == SpriteAlphaMode::Translucent {
                                sprite_translucent = true;
                            }
                        }
                        if tidx >= 0 {
                            let (tint_data, tint_lin) = compute_face_tint(
                                tex_key,
                                Some(clean_block.as_str()),
                                tidx,
                                self.biome_resolver.as_deref(),
                                self.colormaps.as_deref(),
                            );
                            let ttype = tint_data[3].round() as u8;
                            face_tint[slot] = ttype;
                            if ttype == TINT_TYPE_HARDCODED {
                                hardcoded_tint = linear_rgba_to_srgb8(tint_lin);
                            }
                        }
                    }
                }

                // Grass block side texture mixes dirt + grass overlay; keep average color untinted
                // unless top face so distant grass hills stay natural.
                if short_name == "grass_block" {
                    face_tint[1] = TINT_TYPE_NONE;
                    face_tint[2] = TINT_TYPE_NONE;
                }

                if any_resolved {
                    let effective_translucent = is_translucent || sprite_translucent;
                    let kind = if effective_translucent {
                        LodBlockKind::Translucent
                    } else if !model.is_opaque || is_cutout {
                        LodBlockKind::Cutout
                    } else {
                        LodBlockKind::Opaque
                    };
                    let alpha = if effective_translucent {
                        translucent_lod_alpha(short_name)
                    } else {
                        255
                    };
                    return LodBlockInfo {
                        kind,
                        face_srgb,
                        face_tint,
                        hardcoded_tint,
                        alpha,
                    };
                }
            }
        }

        // 2. Fallback: direct texture name lookup in AtlasAddressMap (handles unit cubes / mods).
        let (ns, path) = clean_block
            .split_once(':')
            .unwrap_or(("minecraft", short_name));
        let top_cands = [
            format!("{ns}:block/{path}_top"),
            format!("{ns}:block/{path}"),
        ];
        let side_cands = [
            format!("{ns}:block/{path}_side"),
            format!("{ns}:block/{path}"),
        ];
        let bot_cands = [
            format!("{ns}:block/{path}_bottom"),
            format!("{ns}:block/{path}_top"),
            format!("{ns}:block/{path}"),
        ];

        let top_app = top_cands.iter().find_map(|c| self.lookup_tex_appearance(c));
        let side_app = side_cands
            .iter()
            .find_map(|c| self.lookup_tex_appearance(c))
            .or(top_app);
        let bot_app = bot_cands
            .iter()
            .find_map(|c| self.lookup_tex_appearance(c))
            .or(side_app);

        if let (Some((t, ta)), Some((s, sa)), Some((b, ba))) = (top_app, side_app, bot_app) {
            let tint_indices = get_unit_cube_tint_indices(path);
            let mut face_tint = [TINT_TYPE_NONE; 3];
            let mut hardcoded_tint = [255u8; 3];
            let fallback_tex = format!("{ns}:block/{path}");
            for (slot, dir_idx) in [(0, 2usize), (1, 0usize), (2, 3usize)] {
                let tidx = tint_indices[dir_idx];
                if tidx >= 0 {
                    let (td, tl) = compute_face_tint(
                        &fallback_tex,
                        Some(clean_block.as_str()),
                        tidx,
                        self.biome_resolver.as_deref(),
                        self.colormaps.as_deref(),
                    );
                    face_tint[slot] = td[3].round() as u8;
                    if face_tint[slot] == TINT_TYPE_HARDCODED {
                        hardcoded_tint = linear_rgba_to_srgb8(tl);
                    }
                }
            }
            let effective_translucent = is_translucent
                || ta == SpriteAlphaMode::Translucent
                || sa == SpriteAlphaMode::Translucent
                || ba == SpriteAlphaMode::Translucent;
            let kind = if effective_translucent {
                LodBlockKind::Translucent
            } else if is_cutout {
                LodBlockKind::Cutout
            } else {
                LodBlockKind::Opaque
            };
            return LodBlockInfo {
                kind,
                face_srgb: [t, s, b],
                face_tint,
                hardcoded_tint,
                alpha: if effective_translucent {
                    translucent_lod_alpha(short_name)
                } else {
                    255
                },
            };
        }

        // 3. Unknown block: iconic magenta fallback cube (or simple fallback when no cache loaded).
        if self.atlas_map.is_none() {
            return LodBlockInfo {
                kind: LodBlockKind::Opaque,
                face_srgb: [[138, 146, 152]; 3],
                face_tint: [TINT_TYPE_NONE; 3],
                hardcoded_tint: [255, 255, 255],
                alpha: 255,
            };
        }
        LodBlockInfo::UNKNOWN
    }

    fn lookup_tex_average_srgb(&self, tex_key: &str) -> Option<[u8; 3]> {
        self.lookup_tex_appearance(tex_key).map(|(rgb, _)| rgb)
    }

    fn lookup_tex_appearance(&self, tex_key: &str) -> Option<([u8; 3], SpriteAlphaMode)> {
        let atlas = self.atlas_map.as_deref()?;
        let (_, sprite) = MaterialResolver::resolve(tex_key, None, atlas)?;
        let hex = sprite.average_color.as_deref()?;
        let rgb = parse_hex_srgb8(hex)?;
        Some((rgb, sprite.effective_alpha_mode(tex_key)))
    }
}

#[inline]
fn direction_to_lod_slot(dir: Direction) -> usize {
    match dir {
        Direction::Up => 0,
        Direction::Down => 2,
        Direction::North | Direction::South | Direction::East | Direction::West => 1,
    }
}

#[inline]
pub fn pack_rgba8(r: u8, g: u8, b: u8, a: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16) | ((a as u32) << 24)
}

#[inline]
fn parse_hex_srgb8(hex: &str) -> Option<[u8; 3]> {
    let h = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if h.len() < 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some([r, g, b])
}

#[inline]
fn linear_to_srgb_u8(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline]
fn linear_rgba_to_srgb8(lin: [f32; 4]) -> [u8; 3] {
    [
        linear_to_srgb_u8(lin[0]),
        linear_to_srgb_u8(lin[1]),
        linear_to_srgb_u8(lin[2]),
    ]
}

fn is_translucent_lod_block(short: &str) -> bool {
    short == "water"
        || short == "ice"
        || short == "frosted_ice"
        || short == "brittle_ice"
        || short == "slime_block"
        || short == "honey_block"
        || short == "nether_portal"
        || short == "glass"
        || short == "glass_pane"
        || short.ends_with("stained_glass")
        || short.ends_with("stained_glass_pane")
        || short == "tinted_glass"
}

fn translucent_lod_alpha(short: &str) -> u8 {
    match short {
        "water" => 180,
        "ice" | "frosted_ice" | "brittle_ice" => 190,
        "slime_block" => 180,
        "honey_block" => 189,
        "nether_portal" => 185,
        "tinted_glass" => 160,
        "glass" | "glass_pane" => 96,
        s if s.ends_with("stained_glass") || s.ends_with("stained_glass_pane") => 140,
        _ => 164,
    }
}

fn is_cutout_lod_block(short: &str) -> bool {
    short.ends_with("_leaves")
        || short.ends_with("_fence")
        || short.ends_with("_fence_gate")
        || short.ends_with("_wall")
        || short.ends_with("_bars")
        || short.ends_with("_slab")
        || short.ends_with("_stairs")
        || short.ends_with("_door")
        || short.ends_with("_trapdoor")
}

/// Tiny sub-block clutter skipped in distant LOD 1/2 so grass plains & forests stay crisp instead
/// of turning into solid 1m-tall blocks covering the terrain.
fn is_skipped_lod_decoration(short: &str) -> bool {
    matches!(
        short,
        "air"
            | "cave_air"
            | "void_air"
            | "short_grass"
            | "tall_grass"
            | "grass"
            | "fern"
            | "large_fern"
            | "dead_bush"
            | "bush"
            | "firefly_bush"
            | "short_dry_grass"
            | "tall_dry_grass"
            | "seagrass"
            | "tall_seagrass"
            | "kelp"
            | "kelp_plant"
            | "vine"
            | "glow_lichen"
            | "sculk_vein"
            | "leaf_litter"
            | "pink_petals"
            | "wildflowers"
            | "torch"
            | "wall_torch"
            | "soul_torch"
            | "soul_wall_torch"
            | "redstone_torch"
            | "redstone_wall_torch"
            | "redstone_wire"
            | "lever"
            | "tripwire"
            | "tripwire_hook"
            | "cobweb"
            | "lily_pad"
            | "sugar_cane"
            | "dandelion"
            | "poppy"
            | "blue_orchid"
            | "allium"
            | "azure_bluet"
            | "oxeye_daisy"
            | "cornflower"
            | "lily_of_the_valley"
            | "wither_rose"
            | "sunflower"
            | "lilac"
            | "rose_bush"
            | "peony"
            | "brown_mushroom"
            | "red_mushroom"
            | "crimson_roots"
            | "warped_roots"
            | "nether_sprouts"
            | "hanging_roots"
            | "lantern"
            | "soul_lantern"
            | "chain"
            | "snow"
            | "rail"
            | "powered_rail"
            | "detector_rail"
            | "activator_rail"
    ) || short.ends_with("_tulip")
        || short.ends_with("_sapling")
        || short.ends_with("_button")
        || short.ends_with("_pressure_plate")
        || short.ends_with("_sign")
        || short.ends_with("_carpet")
        || short.ends_with("_coral")
        || short.ends_with("_coral_fan")
        || short.ends_with("_candle")
        || short.ends_with("_banner")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_and_hex_parse_roundtrip() {
        assert_eq!(parse_hex_srgb8("#78A45C"), Some([0x78, 0xA4, 0x5C]));
        assert_eq!(parse_hex_srgb8("FF00AA"), Some([0xFF, 0x00, 0xAA]));
        assert_eq!(pack_rgba8(10, 20, 30, 255), 0xFF_1E_14_0A);
    }

    #[test]
    fn water_and_decorations_classify_cleanly() {
        let resolver = LodPaletteResolver::new(None, None, None, None);
        let water = resolver.resolve_block("minecraft:water[level=0]");
        assert_eq!(water.kind, LodBlockKind::Translucent);
        assert_eq!(water.face_tint[0], TINT_TYPE_WATER);
        assert_eq!(water.alpha, 180);

        let grass = resolver.resolve_block("minecraft:short_grass");
        assert!(grass.is_air());

        assert!(is_translucent_lod_block("ice"));
        assert!(is_translucent_lod_block("frosted_ice"));
        assert!(is_translucent_lod_block("brittle_ice"));
        assert!(is_translucent_lod_block("glass"));
        assert!(!is_translucent_lod_block("packed_ice"));
        assert!(!is_translucent_lod_block("blue_ice"));
        assert_eq!(translucent_lod_alpha("ice"), 190);
        assert_eq!(translucent_lod_alpha("glass"), 96);
    }
}
