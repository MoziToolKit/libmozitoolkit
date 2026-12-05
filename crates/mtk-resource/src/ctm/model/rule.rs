use std::collections::{BTreeMap, BTreeSet};

use glam::IVec3;
use mtk_core::{DirMask, Direction};
use serde::{Deserialize, Serialize};

use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};

use super::matcher::{BlockMatch, ConnectLogic};
use super::orientation::{rotate_face_for_axis, CtmOrientationMode, CtmSymmetry};

/// Render layer hint for overlay CTM rules (mirrors Continuity `OverlayPropertiesSection.layer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CtmOverlayLayer {
    #[default]
    Cutout,
    Translucent,
}

impl CtmOverlayLayer {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cutout" => Some(Self::Cutout),
            "translucent" => Some(Self::Translucent),
            _ => None,
        }
    }
}

/// The CTM connection algorithm method.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CtmMethod {
    /// 47-tile full connected textures
    Full,
    /// 5-tile compact connected textures with optional `ctm.<0..46>=<tile>` full-face replacements
    Compact {
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        tile_replacements: BTreeMap<u8, usize>,
    },
    /// 4-tile horizontal connection (e.g. bookshelves, logs)
    Horizontal,
    /// 4-tile vertical connection (e.g. pillars)
    Vertical,
    /// Grid horizontal + vertical connection
    HorizontalVertical,
    /// Grid vertical + horizontal connection
    VerticalHorizontal,
    /// Top/bottom capping connection
    Top,
    /// NxM large texture repeat pattern
    Repeat {
        width: u32,
        height: u32,
        #[serde(default)]
        symmetry: CtmSymmetry,
    },
    /// Weighted pseudo-random variant selection
    Random {
        weights: Vec<f32>,
        total_weight: f32,
        symmetry: CtmSymmetry,
        linked: bool,
        #[serde(default)]
        random_loops: u8,
    },
    /// Direct fixed texture replacement
    Fixed,
    /// Overlay alpha-transition edge blending
    Overlay,
}

/// A resolved CTM texture tile together with its normalized `[u0, v0, u1, v1]` sub-rectangle
/// in top-left image space (`[0.0, 0.0, 1.0, 1.0]` for a full texture) and optional tint override.
#[derive(Debug, Clone, PartialEq)]
pub struct CtmTileRef {
    pub location: ResourceLocation,
    pub uv_rect: [f32; 4],
    pub tint_index: Option<i32>,
    pub tint_block: Option<String>,
}

/// Resolved CTM face output from [`crate::ctm::CtmSolver`].
#[derive(Debug, Clone, PartialEq)]
pub enum CtmResolvedFace {
    /// Whole face uses a single tile (with optional sprite-sheet UV sub-rectangle).
    Single(CtmTileRef),
    /// `ctm_compact` / Chisel `CTM` 4-quadrant split: `[TL, TR, BL, BR]`.
    /// Each entry holds the full-tile `CtmTileRef` for that quadrant (`None` = `<skip>`, preserving
    /// the original face texture for that quadrant); callers sample the quadrant's own UV quarter
    /// inside `tile.uv_rect`.
    Quadrants([Option<CtmTileRef>; 4]),
}

/// Fully parsed OptiFine / Continuity / Chisel / Fusion CTM rule definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CtmRule {
    pub name: String,
    pub source_path: String,
    /// Explicit OptiFine `weight` (default `0`).
    pub priority: i32,
    /// Resource pack stack priority (higher = higher priority pack, matching Continuity).
    #[serde(default)]
    pub pack_priority: i32,
    /// Continuity `prioritize`: defaults to `true` when `match_tiles` is non-empty.
    #[serde(default)]
    pub prioritized: bool,
    /// True for Continuity overlay methods (`overlay`, `overlay_ctm`, `overlay_fixed`, etc.) that
    /// emit extra blended quads on top of the base face instead of replacing it.
    #[serde(default)]
    pub is_overlay: bool,
    pub method: CtmMethod,
    /// Ordered list of referenced sprite tiles. None represents `<skip>` or `<default>`.
    pub tiles: Vec<Option<ResourceLocation>>,
    /// Optional per-tile normalized UV sub-rectangles `[u0, v0, u1, v1]` in top-left image space,
    /// parallel to `tiles`. Empty for standard OptiFine rules (full `[0, 0, 1, 1]` per tile);
    /// populated for Chisel/CTM Mod & Fusion sprite-sheet rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tile_uv_rects: Vec<[f32; 4]>,
    pub match_blocks: Vec<BlockMatch>,
    pub match_tiles: Vec<ResourceLocation>,
    pub connect_logic: ConnectLogic,
    /// Optional `connectBlocks=` predicate (used by `method=overlay` AND-combined with `connect`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect_blocks: Vec<BlockMatch>,
    /// Optional `connectTiles=` predicate (used by `method=overlay` AND-combined with `connect`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect_tiles: Vec<ResourceLocation>,
    /// Orientation mode (`orient=none|state_axis|texture`).
    #[serde(default)]
    pub orientation_mode: CtmOrientationMode,
    /// Render layer hint for overlay rules (`layer=cutout|translucent`).
    #[serde(default)]
    pub overlay_layer: CtmOverlayLayer,
    pub faces: DirMask,
    /// `innerSeams=true`: connect only when the block *behind* the neighbour does not connect.
    pub inner_seams: bool,
    pub biomes: Option<Vec<String>>,
    /// `biomes=!...`: the listed biomes are excluded instead of selected.
    pub biomes_negated: bool,
    pub height_ranges: Option<Vec<(i32, i32)>>,
    pub tint_index: Option<i32>,
    pub tint_block: Option<String>,
}

impl CtmRule {
    /// Returns the tile location, normalized UV sub-rectangle, and optional tint override for `idx`.
    #[inline]
    pub(crate) fn tile_ref(&self, idx: usize) -> Option<CtmTileRef> {
        let location = self.tiles.get(idx)?.clone()?;
        let uv_rect = self
            .tile_uv_rects
            .get(idx)
            .copied()
            .unwrap_or([0.0, 0.0, 1.0, 1.0]);
        Some(CtmTileRef {
            location,
            uv_rect,
            tint_index: self.tint_index,
            tint_block: self.tint_block.clone(),
        })
    }

    /// Continuity-aligned rule precedence comparator (higher precedence sorts earlier).
    ///
    /// Order: `prioritized` (desc) -> `pack_priority` (desc) -> `priority` / `weight` (desc) ->
    /// `source_path` (asc).
    pub(crate) fn cmp_precedence(&self, other: &Self) -> std::cmp::Ordering {
        other
            .prioritized
            .cmp(&self.prioritized)
            .then_with(|| other.pack_priority.cmp(&self.pack_priority))
            .then_with(|| other.priority.cmp(&self.priority))
            .then_with(|| self.source_path.cmp(&other.source_path))
    }

    /// Checks whether this rule could potentially match any of the given block states or base texture identifiers.
    pub fn applies_to_scene(
        &self,
        blockstates: &BTreeSet<String>,
        textures: &BTreeSet<String>,
    ) -> bool {
        if !self.match_blocks.is_empty() {
            for state in blockstates {
                if self.match_blocks.iter().any(|m| m.matches(state)) {
                    return true;
                }
            }
        }
        if !self.match_tiles.is_empty() {
            for tex in textures {
                let loc = ResourceLocation::parse_texture_path(tex)
                    .or_else(|_| ResourceLocation::parse(tex))
                    .unwrap_or_else(|_| ResourceLocation::new(DEFAULT_NAMESPACE, tex));
                if self.match_tiles.contains(&loc) {
                    return true;
                }
            }
        }
        false
    }

    /// Checks if this rule applies to the given block state, face, world coordinates, and biome.
    pub fn matches_block(
        &self,
        state: &str,
        face: Direction,
        world_pos: IVec3,
        base_tile: Option<&ResourceLocation>,
        biome: Option<&str>,
    ) -> bool {
        let effective_face = if self.faces != DirMask::ALL {
            rotate_face_for_axis(face, state)
        } else {
            face
        };
        if !self.faces.contains_dir(effective_face) {
            return false;
        }
        if let Some(ref heights) = self.height_ranges {
            let y = world_pos.y;
            if !heights.iter().any(|&(min, max)| y >= min && y <= max) {
                return false;
            }
        }
        if let Some(ref biomes) = self.biomes {
            let listed = biome.is_some_and(|b| {
                if b.contains(':') {
                    biomes.iter().any(|entry| entry == b)
                } else {
                    biomes.iter().any(|entry| {
                        entry
                            .strip_prefix(DEFAULT_NAMESPACE)
                            .and_then(|rest| rest.strip_prefix(':'))
                            == Some(b)
                    })
                }
            });
            if listed == self.biomes_negated {
                return false;
            }
        }
        if !self.match_blocks.is_empty() && !self.match_blocks.iter().any(|m| m.matches(state)) {
            return false;
        }
        if !self.match_tiles.is_empty() {
            match base_tile {
                Some(bt) => {
                    if !self.match_tiles.contains(bt) {
                        return false;
                    }
                }
                None => return false,
            }
        }
        true
    }

    /// Serializes this CTM rule to a JSON string.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Deserializes a CTM rule from a JSON string.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

/// Deterministic 3D spatial pseudorandom number generator matching standard Minecraft / OptiFine.
#[inline]
pub(crate) fn coordinate_random(x: i32, y: i32, z: i32) -> f32 {
    let mut l = (x as i64).wrapping_mul(3129871) ^ (z as i64).wrapping_mul(116129781) ^ (y as i64);
    l = l
        .wrapping_mul(l)
        .wrapping_mul(42317861)
        .wrapping_add(l.wrapping_mul(11));
    let hash = (l >> 16) as u32;
    (hash & 0x00ff_ffff) as f32 / 16777216.0
}
