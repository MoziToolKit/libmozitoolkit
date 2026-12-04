use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};
use glam::IVec3;
use mtk_core::{DirMask, Direction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Symmetry modes for `random` and `repeat` CTM (mirrors Continuity `Symmetry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CtmSymmetry {
    #[default]
    None,
    Opposite,
    All,
}

impl CtmSymmetry {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "opposite" => CtmSymmetry::Opposite,
            "all" => CtmSymmetry::All,
            _ => CtmSymmetry::None,
        }
    }

    /// Maps a face direction according to Continuity `Symmetry.apply(Direction)`.
    #[inline]
    pub fn apply(self, face: Direction) -> Direction {
        match self {
            CtmSymmetry::None => face,
            CtmSymmetry::Opposite => match face {
                Direction::East => Direction::West,
                Direction::Up => Direction::Down,
                Direction::South => Direction::North,
                other => other,
            },
            CtmSymmetry::All => Direction::Down,
        }
    }
}

/// Orientation mode controlling how face-local 2D directions are derived
/// (mirrors Continuity `OrientationMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CtmOrientationMode {
    None,
    StateAxis,
    #[default]
    Texture,
}

impl CtmOrientationMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "state_axis" => Some(Self::StateAxis),
            "texture" => Some(Self::Texture),
            _ => None,
        }
    }

    /// Resolves effective `(up, left)` tangents for a face given the quad's texture tangents and
    /// blockstate string (mirrors Continuity `OrientationMode.getOrientation` + `DirectionMaps`).
    pub fn resolve_tangents(
        self,
        face: Direction,
        state: &str,
        quad_tangents: (Direction, Direction),
    ) -> (Direction, Direction) {
        match self {
            Self::None => face.canonical_face_tangents(),
            Self::Texture => quad_tangents,
            Self::StateAxis => {
                let (up, left) = face.canonical_face_tangents();
                let rot = state_axis_orientation_index(face, state);
                rotate_tangents_cw(up, left, rot)
            }
        }
    }
}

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

/// Extracts `axis=x|y|z` from a serialized blockstate string (e.g. `minecraft:oak_log[axis=x]`).
#[inline]
pub fn extract_state_axis(state: &str) -> Option<char> {
    let start = state.find('[')?;
    let body = state[start + 1..]
        .strip_suffix(']')
        .unwrap_or(&state[start + 1..]);
    for part in body.split(',') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == "axis" {
                return v.trim().chars().next().map(|c| c.to_ascii_lowercase());
            }
        }
    }
    None
}

/// Continuity `OrientationMode.AXIS_ORIENTATIONS` (indexed by `[axis][Direction.ordinal()]`):
/// Java Direction ordinal order is `[DOWN, UP, NORTH, SOUTH, WEST, EAST]`.
fn state_axis_orientation_index(face: Direction, state: &str) -> u8 {
    const AXIS_ORIENTATIONS: [[u8; 6]; 3] = [
        [3, 3, 1, 3, 0, 2], // X
        [0, 0, 0, 0, 0, 0], // Y
        [2, 0, 2, 0, 1, 3], // Z
    ];
    let axis_idx = match extract_state_axis(state) {
        Some('x') => 0,
        Some('y') => 1,
        Some('z') => 2,
        _ => return 0,
    };
    let face_ord = match face {
        Direction::Down => 0,
        Direction::Up => 1,
        Direction::North => 2,
        Direction::South => 3,
        Direction::West => 4,
        Direction::East => 5,
    };
    AXIS_ORIENTATIONS[axis_idx][face_ord]
}

/// Rotates `(up, left)` by `steps` quarter-turns matching Continuity `DirectionMaps`:
/// `map[0] = [l, d, r, u]`, `map[1] = [d, r, u, l]`, `map[2] = [r, u, l, d]`, `map[3] = [u, l, d, r]`.
#[inline]
fn rotate_tangents_cw(up: Direction, left: Direction, steps: u8) -> (Direction, Direction) {
    let down = up.opposite();
    let right = left.opposite();
    match steps & 3 {
        0 => (up, left),
        1 => (left, down),
        2 => (down, right),
        _ => (right, up),
    }
}

/// Continuity `BaseProcessingPredicate.java:48-55`: rotates `lightFace` for `axis=x|z` blocks
/// before checking `faces=`.
#[inline]
fn rotate_face_for_axis(face: Direction, state: &str) -> Direction {
    match extract_state_axis(state) {
        Some('x') => match face {
            // face.getClockWise(Axis.Z): UP->EAST->DOWN->WEST->UP
            Direction::Up => Direction::East,
            Direction::East => Direction::Down,
            Direction::Down => Direction::West,
            Direction::West => Direction::Up,
            other => other,
        },
        Some('z') => match face {
            // face.getCounterClockWise(Axis.X): UP->SOUTH->DOWN->NORTH->UP
            Direction::Up => Direction::South,
            Direction::South => Direction::Down,
            Direction::Down => Direction::North,
            Direction::North => Direction::Up,
            other => other,
        },
        _ => face,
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

/// Composable neighbor connection predicate tree (used by Fusion `connections` JSON and
/// Chisel `extra.connect_to`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CtmConnectPredicate {
    True,
    False,
    IsSameBlock,
    IsSameState,
    /// True when the neighbor's face is not occluded by the block in front of it.
    IsFaceVisible,
    MatchBlocks(Vec<BlockMatch>),
    And(Vec<CtmConnectPredicate>),
    Or(Vec<CtmConnectPredicate>),
    Not(Box<CtmConnectPredicate>),
}

impl CtmConnectPredicate {
    /// Evaluates this predicate for a neighbor at `neighbor_pos` with `neighbor_state`,
    /// given the center block `self_state` and the block `front_state` at `neighbor_pos + face`.
    pub fn evaluate(
        &self,
        self_state: &str,
        neighbor_state: &str,
        front_state: Option<&str>,
    ) -> bool {
        match self {
            Self::True => true,
            Self::False => false,
            Self::IsSameBlock => {
                extract_block_name(self_state) == extract_block_name(neighbor_state)
            }
            Self::IsSameState => self_state == neighbor_state,
            Self::IsFaceVisible => match front_state {
                None => true,
                Some(front) => {
                    let fname = extract_block_name(front);
                    if matches!(
                        fname,
                        "" | "air"
                            | "minecraft:air"
                            | "minecraft:cave_air"
                            | "minecraft:void_air"
                            | "cave_air"
                            | "void_air"
                    ) {
                        true
                    } else {
                        extract_block_name(front) != extract_block_name(neighbor_state)
                    }
                }
            },
            Self::MatchBlocks(list) => list.iter().any(|m| m.matches(neighbor_state)),
            Self::And(items) => items
                .iter()
                .all(|p| p.evaluate(self_state, neighbor_state, front_state)),
            Self::Or(items) => items
                .iter()
                .any(|p| p.evaluate(self_state, neighbor_state, front_state)),
            Self::Not(inner) => !inner.evaluate(self_state, neighbor_state, front_state),
        }
    }
}

/// Connection logic determining which neighboring blocks connect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ConnectLogic {
    SameBlock,
    SameTile,
    SameState,
    BlockNames(Vec<String>),
    Textures(Vec<ResourceLocation>),
    Predicate(CtmConnectPredicate),
}

/// A block pattern match with optional BlockState property constraints (e.g. `grass_block:snowy=false`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockMatch {
    pub block: String,
    pub properties: HashMap<String, Vec<String>>,
}

impl BlockMatch {
    /// Parse a block match token, preserving context namespace if not explicitly prefixed.
    pub fn parse(token: &str) -> Self {
        Self::parse_with_namespace(token, DEFAULT_NAMESPACE)
    }

    /// Parse a block match token with explicit fallback context namespace.
    pub fn parse_with_namespace(token: &str, default_ns: &str) -> Self {
        let parts: Vec<&str> = token.split(':').collect();
        let mut block_ns = default_ns;
        let mut block_name = parts[0];
        let mut prop_start = 1;

        if parts.len() > 1 && !parts[1].contains('=') {
            block_ns = parts[0];
            block_name = parts[1];
            prop_start = 2;
        }

        let canonical_name = format!("{}:{}", block_ns, block_name);
        let mut properties = HashMap::new();

        for &prop_token in &parts[prop_start..] {
            if let Some((k, v)) = prop_token.split_once('=') {
                let values: Vec<String> = v.split(',').map(|s| s.trim().to_string()).collect();
                properties.insert(k.trim().to_string(), values);
            }
        }

        Self {
            block: canonical_name,
            properties,
        }
    }

    /// Tests if a block state string (e.g. `minecraft:grass_block[snowy=false]`) satisfies this match condition.
    pub fn matches(&self, state: &str) -> bool {
        let block_name = extract_block_name(state);
        let name_matches = if block_name.contains(':') {
            self.block == block_name
        } else {
            self.block
                .strip_prefix(DEFAULT_NAMESPACE)
                .and_then(|rest| rest.strip_prefix(':'))
                == Some(block_name)
        };
        if !name_matches {
            return false;
        }
        if self.properties.is_empty() {
            return true;
        }
        let Some(prop_start) = state.find('[') else {
            return false;
        };
        let prop_str = state[prop_start + 1..]
            .strip_suffix(']')
            .unwrap_or(&state[prop_start + 1..]);
        let mut matched_keys = 0usize;
        for part in prop_str.split(',') {
            if let Some((k, v)) = part.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                if let Some(allowed_vals) = self.properties.get(k) {
                    if !allowed_vals.iter().any(|val| val == v) {
                        return false;
                    }
                    matched_keys += 1;
                }
            }
        }
        matched_keys == self.properties.len()
    }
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

/// Fully parsed OptiFine / Continuity / Chisel CTM rule definition.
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
    /// populated for Chisel/CTM Mod sprite-sheet rules (`CTM`, `pillar`, `pattern`, `random`).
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
    ///
    /// Continuity: `if shouldConnect(other) { if innerSeams { move(other, face); return
    /// !shouldConnect(other) } return true } return false` (`ConnectionPredicate`).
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
            // `biomes=!a b` excludes the listed biomes; a plain list selects them.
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

/// Helper to extract the block identifier before any property brackets `[...]`.
#[inline]
pub fn extract_block_name(state: &str) -> &str {
    if let Some(idx) = state.find('[') {
        &state[..idx]
    } else {
        state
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
