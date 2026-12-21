//! Canonical block & block-entity appearance resolver (SSOT).
//!
//! Computes compact per-face average sRGB colors (`[top (+Y), side (±X/±Z), bottom (-Y)]`),
//! visibility/culling class, biome tint channels, and translucency alpha directly from
//! `.mtkcache` (`BakedModelDatabase`, `AtlasAddressMap`, `BiomeResolver`, `VanillaColormaps`)
//! using the exact same model, builtin block-entity, OBJ, and unit-cube fallback rules as
//! [`crate::SectionMesher`] and [`crate::unknown`].

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use mtk_core::Direction;
use mtk_cull::{is_non_mesh_placeholder_block, parse_block_name_and_props};
use mtk_material::{
    compute_face_tint, get_unit_cube_tint_indices, resolve_biome_color_set_with_colormaps,
    BiomeResolver, MaterialResolver, VanillaColormaps, TINT_TYPE_DRY_FOLIAGE, TINT_TYPE_FOLIAGE,
    TINT_TYPE_GRASS, TINT_TYPE_HARDCODED, TINT_TYPE_NONE, TINT_TYPE_WATER,
};
use mtk_model::{BakedModel, BakedModelDatabase, BlockEntityData, BuiltinModelRegistry};
use mtk_texture::{AtlasAddressMap, SpriteAlphaMode};

use crate::mesher::heuristic::get_unit_cube_texture_candidates;
use crate::mesher::ModelSource;
use crate::world::VoxelWorld;

/// Visibility / culling class of a simplified block cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BlockAppearanceKind {
    /// Non-rendered cell (air, non-mesh placeholders, intentional empty/blank models, or skipped LOD clutter).
    Air = 0,
    /// Fully solid 6-face cube that occludes neighbor faces.
    Opaque = 1,
    /// Non-occluding block (leaves, fences, stairs, glass cutouts, sub-block props) rendered in opaque pass.
    Cutout = 2,
    /// Semi-transparent block (water, stained glass, ice, honey, slime, portals).
    Translucent = 3,
}

/// Compact per-blockstate appearance for fast flat-color meshing (no heap allocation in hot loops).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockAppearance {
    pub kind: BlockAppearanceKind,
    /// Base average sRGB color for `[top (+Y), side (±X/±Z), bottom (-Y)]`.
    pub face_srgb: [[u8; 3]; 3],
    /// Tint type per face (`mtk_material::TINT_TYPE_*`).
    pub face_tint: [u8; 3],
    /// Optional hardcoded tint multiplier (e.g. birch/spruce/redstone) when `face_tint == TINT_TYPE_HARDCODED`.
    pub hardcoded_tint: [u8; 3],
    /// Alpha byte (`255` for opaque/cutout, `< 255` for translucent fluids/glass).
    pub alpha: u8,
    /// `true` only when the block failed all model, builtin-entity, and atlas fallback lookups.
    pub is_unknown: bool,
}

impl BlockAppearance {
    pub const AIR: Self = Self {
        kind: BlockAppearanceKind::Air,
        face_srgb: [[0, 0, 0]; 3],
        face_tint: [TINT_TYPE_NONE; 3],
        hardcoded_tint: [255, 255, 255],
        alpha: 0,
        is_unknown: false,
    };

    /// Iconic magenta fallback color for unknown blocks missing from `.mtkcache`.
    pub const UNKNOWN: Self = Self {
        kind: BlockAppearanceKind::Opaque,
        face_srgb: [[232, 32, 232]; 3],
        face_tint: [TINT_TYPE_NONE; 3],
        hardcoded_tint: [255, 255, 255],
        alpha: 255,
        is_unknown: true,
    };

    #[inline]
    pub fn is_air(self) -> bool {
        self.kind == BlockAppearanceKind::Air
    }

    /// Computes final packed sRGB `RGBA8` (`0xAABBGGRR`) for `face_slot` (`0=top, 1=side, 2=bottom`)
    /// given a resolved biome color set.
    #[inline]
    pub fn packed_color_for_face(self, face_slot: usize, biome: &BiomeAppearanceColors) -> u32 {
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BiomeAppearanceColors {
    pub grass: [u8; 3],
    pub foliage: [u8; 3],
    pub dry_foliage: [u8; 3],
    pub water: [u8; 3],
}

impl Default for BiomeAppearanceColors {
    fn default() -> Self {
        Self {
            grass: [145, 189, 89],
            foliage: [119, 171, 47],
            dry_foliage: [163, 134, 70],
            water: [63, 118, 228],
        }
    }
}

/// Shared, lazily-cached blockstate, block-entity, & biome appearance lookup table backed by `.mtkcache`.
pub struct BlockAppearanceResolver {
    model_db: Option<Arc<BakedModelDatabase>>,
    atlas_map: Option<Arc<AtlasAddressMap>>,
    biome_resolver: Option<Arc<BiomeResolver>>,
    colormaps: Option<Arc<VanillaColormaps>>,
    block_cache: RwLock<HashMap<String, BlockAppearance>>,
    entity_cache: RwLock<HashMap<(String, BlockEntityData), BlockAppearance>>,
    biome_cache: RwLock<HashMap<String, BiomeAppearanceColors>>,
}

impl BlockAppearanceResolver {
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
            block_cache: RwLock::new(HashMap::new()),
            entity_cache: RwLock::new(HashMap::new()),
            biome_cache: RwLock::new(HashMap::new()),
        }
    }

    /// Resolves the true physical appearance of `state_str` (never skips tiny decorations).
    pub fn resolve_block(&self, state_str: &str) -> BlockAppearance {
        if state_str.is_empty() || state_str == "minecraft:air" {
            return BlockAppearance::AIR;
        }
        if let Ok(guard) = self.block_cache.read() {
            if let Some(&info) = guard.get(state_str) {
                return info;
            }
        }
        let computed = self.compute_block_appearance(state_str);
        if let Ok(mut guard) = self.block_cache.write() {
            guard.insert(state_str.to_string(), computed);
        }
        computed
    }

    /// Resolves `state_str` for distant LOD meshing, skipping tiny sub-block clutter
    /// (grass tufts, flowers, torches, rails, signs, carpets) so distant terrain stays crisp.
    pub fn resolve_lod_block(&self, state_str: &str) -> BlockAppearance {
        if state_str.is_empty() || state_str == "minecraft:air" {
            return BlockAppearance::AIR;
        }
        let (clean_block, _) = parse_block_name_and_props(state_str);
        let short_name = clean_block
            .strip_prefix("minecraft:")
            .unwrap_or(&clean_block);
        if is_skipped_lod_decoration(short_name) {
            return BlockAppearance::AIR;
        }
        self.resolve_block(state_str)
    }

    /// Resolves a block cell carrying optional [`BlockEntityData`] for distant LOD meshing.
    ///
    /// - `None` or `BlockEntityData::Shelf` fast-paths directly to [`Self::resolve_lod_block`].
    /// - `BlockEntityData::TransformedBlocks` (e.g. `yuushya:showblock`) resolves its child layers
    ///   through [`Self::resolve_block`] so scaled props/carpets/signs never turn purple or vanish.
    /// - Builtin block entities (`DecoratedPot`, `Skull`, `Banner`, etc.) resolve via
    ///   [`BuiltinModelRegistry::bake_block_entity`] using the exact same path as `SectionMesher`.
    pub fn resolve_lod_block_with_entity(
        &self,
        state_str: &str,
        entity: Option<&BlockEntityData>,
    ) -> BlockAppearance {
        let Some(be) = entity else {
            return self.resolve_lod_block(state_str);
        };
        if matches!(be, BlockEntityData::Shelf { .. }) {
            return self.resolve_lod_block(state_str);
        }

        if let Ok(guard) = self.entity_cache.read() {
            // Fast probe without cloning `BlockEntityData` when cache is populated.
            if !guard.is_empty() {
                let probe = (state_str.to_string(), be.clone());
                if let Some(&info) = guard.get(&probe) {
                    return info;
                }
            }
        }

        let computed = self.compute_entity_appearance(state_str, be);
        if let Ok(mut guard) = self.entity_cache.write() {
            guard.insert((state_str.to_string(), be.clone()), computed);
        }
        computed
    }

    /// Resolves a biome identifier into cached sRGB8 biome tint colors.
    pub fn resolve_biome(&self, biome_id: &str) -> BiomeAppearanceColors {
        if let Ok(guard) = self.biome_cache.read() {
            if let Some(&cols) = guard.get(biome_id) {
                return cols;
            }
        }
        let (set, _, _, _) =
            resolve_biome_color_set_with_colormaps(biome_id, None, None, self.colormaps.as_deref());
        let cols = BiomeAppearanceColors {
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

    fn compute_entity_appearance(
        &self,
        state_str: &str,
        entity: &BlockEntityData,
    ) -> BlockAppearance {
        if let BlockEntityData::TransformedBlocks { layers } = entity {
            if layers.is_empty() {
                return BlockAppearance::AIR;
            }
            // Pick the visually dominant non-air child layer by surface footprint, preferring
            // resolved (non-unknown) and solid/cutout layers over translucent layers.
            let mut best: Option<(u8, f32, BlockAppearance, [f32; 3])> = None;
            for layer in layers {
                let app = self.resolve_block(&layer.block_state);
                if app.is_air() {
                    continue;
                }
                let sc = layer.scale_f32();
                let sx = sc[0].abs();
                let sy = sc[1].abs();
                let sz = sc[2].abs();
                let area = sx * sy + sy * sz + sz * sx;
                let tier = if app.is_unknown {
                    0u8
                } else if app.kind == BlockAppearanceKind::Translucent {
                    1u8
                } else {
                    2u8
                };
                let better =
                    best.is_none_or(|(bt, ba, _, _)| tier > bt || (tier == bt && area > ba));
                if better {
                    best = Some((tier, area, app, [sx, sy, sz]));
                }
            }
            let Some((_, _, mut app, [sx, sy, sz])) = best else {
                return BlockAppearance::AIR;
            };
            // Sub-block scaled props stay Cutout so they never cull solid walls behind them in LOD;
            // full-cube opaque facades remain Opaque for greedy merging and interior culling.
            if app.kind == BlockAppearanceKind::Opaque && (sx < 0.9 || sy < 0.9 || sz < 0.9) {
                app.kind = BlockAppearanceKind::Cutout;
            }
            return app;
        }

        let (clean_block, _) = parse_block_name_and_props(state_str);
        let short_name = clean_block
            .strip_prefix("minecraft:")
            .unwrap_or(&clean_block);
        if is_skipped_lod_decoration(short_name) {
            return BlockAppearance::AIR;
        }

        if let Some(baked) = BuiltinModelRegistry::bake_block_entity(state_str, Some(entity)) {
            if let Some(app) = self.appearance_from_baked_model(&baked, &clean_block, short_name) {
                return app;
            }
        }
        self.resolve_block(state_str)
    }

    fn compute_block_appearance(&self, state_str: &str) -> BlockAppearance {
        if is_non_mesh_placeholder_block(state_str) {
            return BlockAppearance::AIR;
        }
        let (clean_block, _props) = parse_block_name_and_props(state_str);
        let short_name = clean_block
            .strip_prefix("minecraft:")
            .unwrap_or(&clean_block);

        // 1. Procedural fluids (water / lava) do not live as standard JSON block models.
        if matches!(short_name, "water" | "flowing_water" | "bubble_column") {
            let base = self
                .lookup_tex_average_srgb("minecraft:block/water_still")
                .unwrap_or([160, 185, 220]);
            return BlockAppearance {
                kind: BlockAppearanceKind::Translucent,
                face_srgb: [base; 3],
                face_tint: [TINT_TYPE_WATER; 3],
                hardcoded_tint: [255, 255, 255],
                alpha: 180,
                is_unknown: false,
            };
        }
        if matches!(short_name, "lava" | "flowing_lava") {
            let base = self
                .lookup_tex_average_srgb("minecraft:block/lava_still")
                .unwrap_or([228, 92, 22]);
            return BlockAppearance {
                kind: BlockAppearanceKind::Opaque,
                face_srgb: [base; 3],
                face_tint: [TINT_TYPE_NONE; 3],
                hardcoded_tint: [255, 255, 255],
                alpha: 255,
                is_unknown: false,
            };
        }

        // 2. Canonical model lookup (matches `SectionMesher` via `VoxelWorld::model_source_for_state`).
        let source = VoxelWorld::model_source_for_state(self.model_db.as_deref(), state_str);
        if let Some(model) = primary_model_from_source(&source) {
            if model.elements.is_empty() && model.obj_faces.is_empty() {
                // Empty JSON models may be builtin entity blocks (chest/bed/pot/skull/sign) OR
                // intentional blank multi-block dummy parts (e.g. `yuushya:extra_building_material/blank`).
                if let Some(baked_builtin) =
                    BuiltinModelRegistry::bake_block_entity(state_str, None)
                {
                    if let Some(app) =
                        self.appearance_from_baked_model(&baked_builtin, &clean_block, short_name)
                    {
                        return app;
                    }
                }
                return BlockAppearance::AIR;
            }
            if let Some(app) = self.appearance_from_baked_model(model, &clean_block, short_name) {
                return app;
            }
        } else if let Some(baked_builtin) = BuiltinModelRegistry::bake_block_entity(state_str, None)
        {
            if let Some(app) =
                self.appearance_from_baked_model(&baked_builtin, &clean_block, short_name)
            {
                return app;
            }
        }

        // 3. Unit-cube heuristic fallback (shares exact candidates with `SectionMesher` & `unknown.rs`).
        let clean_sub = clean_block
            .strip_prefix("minecraft:")
            .unwrap_or(&clean_block);
        let top_app = get_unit_cube_texture_candidates(clean_sub, Direction::Up)
            .into_iter()
            .find_map(|c| self.lookup_tex_appearance(&c));
        let side_app = get_unit_cube_texture_candidates(clean_sub, Direction::North)
            .into_iter()
            .find_map(|c| self.lookup_tex_appearance(&c))
            .or(top_app);
        let bot_app = get_unit_cube_texture_candidates(clean_sub, Direction::Down)
            .into_iter()
            .find_map(|c| self.lookup_tex_appearance(&c))
            .or(side_app);

        if let (Some((t, ta)), Some((s, sa)), Some((b, ba))) = (top_app, side_app, bot_app) {
            let tint_indices = get_unit_cube_tint_indices(short_name);
            let mut face_tint = [TINT_TYPE_NONE; 3];
            let mut hardcoded_tint = [255u8; 3];
            let (ns, path) = clean_block
                .split_once(':')
                .unwrap_or(("minecraft", short_name));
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
            let effective_translucent = is_translucent_lod_block(short_name)
                || ta == SpriteAlphaMode::Translucent
                || sa == SpriteAlphaMode::Translucent
                || ba == SpriteAlphaMode::Translucent;
            let kind = if effective_translucent {
                BlockAppearanceKind::Translucent
            } else if is_cutout_lod_block(short_name)
                || ta == SpriteAlphaMode::Cutout
                || sa == SpriteAlphaMode::Cutout
                || ba == SpriteAlphaMode::Cutout
            {
                BlockAppearanceKind::Cutout
            } else {
                BlockAppearanceKind::Opaque
            };
            return BlockAppearance {
                kind,
                face_srgb: [t, s, b],
                face_tint,
                hardcoded_tint,
                alpha: if effective_translucent {
                    translucent_lod_alpha(short_name)
                } else {
                    255
                },
                is_unknown: false,
            };
        }

        // 4. Unknown block (or neutral gray when running without an `.mtkcache` atlas).
        if self.atlas_map.is_none() {
            return BlockAppearance {
                kind: BlockAppearanceKind::Opaque,
                face_srgb: [[138, 146, 152]; 3],
                face_tint: [TINT_TYPE_NONE; 3],
                hardcoded_tint: [255, 255, 255],
                alpha: 255,
                is_unknown: false,
            };
        }
        BlockAppearance::UNKNOWN
    }

    /// Extracts `[top, side, bottom]` appearance from a [`BakedModel`] (scanning both JSON
    /// `elements` and Wavefront `obj_faces`, skipping unresolved/`missing` faces cleanly).
    fn appearance_from_baked_model(
        &self,
        model: &BakedModel,
        clean_block: &str,
        short_name: &str,
    ) -> Option<BlockAppearance> {
        // When no atlas is loaded, a non-empty model still classifies its opacity cleanly.
        if self.atlas_map.is_none() {
            let effective_translucent = is_translucent_lod_block(short_name);
            let kind = if effective_translucent {
                BlockAppearanceKind::Translucent
            } else if !model.is_opaque || is_cutout_lod_block(short_name) {
                BlockAppearanceKind::Cutout
            } else {
                BlockAppearanceKind::Opaque
            };
            return Some(BlockAppearance {
                kind,
                face_srgb: [[138, 146, 152]; 3],
                face_tint: [TINT_TYPE_NONE; 3],
                hardcoded_tint: [255, 255, 255],
                alpha: if effective_translucent {
                    translucent_lod_alpha(short_name)
                } else {
                    255
                },
                is_unknown: false,
            });
        }

        type SlotHit<'a> = (&'a str, i16, [u8; 3], SpriteAlphaMode);
        let mut slots: [Option<SlotHit<'_>>; 3] = [None, None, None];
        let mut any_hit: Option<SlotHit<'_>> = None;

        // Deterministic direction order across JSON elements.
        'elements: for elem in &model.elements {
            for dir in Direction::ALL {
                let Some(bf) = elem.faces.get(&dir) else {
                    continue;
                };
                if is_missing_texture_key(&bf.texture) {
                    continue;
                }
                let slot = direction_to_face_slot(dir);
                if slots[slot].is_some() && any_hit.is_some() {
                    continue;
                }
                let Some((rgb, alpha_mode)) = self.lookup_tex_appearance(&bf.texture) else {
                    continue;
                };
                let hit = (bf.texture.as_str(), bf.tint_index, rgb, alpha_mode);
                if any_hit.is_none() {
                    any_hit = Some(hit);
                }
                if slots[slot].is_none() {
                    slots[slot] = Some(hit);
                    if slots[0].is_some() && slots[1].is_some() && slots[2].is_some() {
                        break 'elements;
                    }
                }
            }
        }

        // Also scan Wavefront OBJ faces (NeoForge/Forge OBJ mod models).
        if slots[0].is_none() || slots[1].is_none() || slots[2].is_none() {
            for obj_face in &model.obj_faces {
                if is_missing_texture_key(&obj_face.texture) {
                    continue;
                }
                let slot = normal_to_face_slot(obj_face.normal);
                if slots[slot].is_some() && any_hit.is_some() {
                    continue;
                }
                let Some((rgb, alpha_mode)) = self.lookup_tex_appearance(&obj_face.texture) else {
                    continue;
                };
                let hit = (
                    obj_face.texture.as_str(),
                    obj_face.tint_index,
                    rgb,
                    alpha_mode,
                );
                if any_hit.is_none() {
                    any_hit = Some(hit);
                }
                if slots[slot].is_none() {
                    slots[slot] = Some(hit);
                    if slots[0].is_some() && slots[1].is_some() && slots[2].is_some() {
                        break;
                    }
                }
            }
        }

        let fallback_hit = any_hit?;
        let mut face_srgb = [[180u8; 3]; 3];
        let mut face_tint = [TINT_TYPE_NONE; 3];
        let mut hardcoded_tint = [255u8; 3];
        let mut sprite_translucent = false;
        let mut sprite_cutout = false;

        for slot in 0..3 {
            let (tex_key, tidx, rgb, alpha_mode) = slots[slot].unwrap_or(fallback_hit);
            face_srgb[slot] = rgb;
            match alpha_mode {
                SpriteAlphaMode::Translucent => sprite_translucent = true,
                SpriteAlphaMode::Cutout => sprite_cutout = true,
                SpriteAlphaMode::Opaque => {}
            }
            if tidx >= 0 {
                let (tint_data, tint_lin) = compute_face_tint(
                    tex_key,
                    Some(clean_block),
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

        // Grass block side texture mixes dirt + grass overlay; keep average color untinted
        // unless top face so distant grass hills stay natural.
        if short_name == "grass_block" {
            face_tint[1] = TINT_TYPE_NONE;
            face_tint[2] = TINT_TYPE_NONE;
        }

        let effective_translucent = is_translucent_lod_block(short_name) || sprite_translucent;
        let kind = if effective_translucent {
            BlockAppearanceKind::Translucent
        } else if !model.is_opaque || sprite_cutout {
            BlockAppearanceKind::Cutout
        } else {
            BlockAppearanceKind::Opaque
        };
        let alpha = if effective_translucent {
            translucent_lod_alpha(short_name)
        } else {
            255
        };

        Some(BlockAppearance {
            kind,
            face_srgb,
            face_tint,
            hardcoded_tint,
            alpha,
            is_unknown: false,
        })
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
fn primary_model_from_source<'a>(source: &'a ModelSource<'a>) -> Option<&'a BakedModel> {
    match source {
        ModelSource::Single(m) => Some(*m),
        ModelSource::OwnedSingle(m) => Some(m.as_ref()),
        ModelSource::Variant(g) => Some(g.select_primary()),
        ModelSource::OwnedVariant(g) => Some(g.select_primary()),
        ModelSource::None => None,
    }
}

#[inline]
fn is_missing_texture_key(tex: &str) -> bool {
    tex.is_empty() || tex == "missing" || tex == "#missing" || tex == "minecraft:missingno"
}

#[inline]
fn direction_to_face_slot(dir: Direction) -> usize {
    match dir {
        Direction::Up => 0,
        Direction::Down => 2,
        Direction::North | Direction::South | Direction::East | Direction::West => 1,
    }
}

#[inline]
fn normal_to_face_slot(normal: glam::Vec3) -> usize {
    if normal.y > 0.5 {
        0
    } else if normal.y < -0.5 {
        2
    } else {
        1
    }
}

#[inline]
pub(crate) fn pack_rgba8(r: u8, g: u8, b: u8, a: u8) -> u32 {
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

/// Tiny sub-block clutter skipped in distant LOD 1/2/3 so grass plains & streets stay crisp
/// instead of turning into solid 1m-tall cubes covering the terrain.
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
