mod rule_eval;

use std::borrow::Cow;
use std::collections::HashMap;

use glam::IVec3;
use mtk_core::Direction;

use crate::ctm::algorithms::solve_standard_overlay_tiles;
use crate::ctm::model::{extract_block_name, CtmMethod, CtmResolvedFace, CtmRule, CtmTileRef};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};

/// Maximum number of chained CTM passes per face (mirrors Continuity `CtmBlockStateModel.PASSES`).
const MAX_CTM_PASSES: usize = 4;

/// Optional callback returning the base atlas sprite of a neighboring block on `face`, used for
/// `connect=tile` (`ConnectLogic::SameTile`) and `connectTiles=` (`ConnectLogic::Textures`).
pub type NeighborTileLookup<'a> = &'a dyn Fn(IVec3, Direction) -> Option<ResourceLocation>;

/// Optional callback returning `(is_full_cube, is_solid_render)` for a neighboring block position,
/// used by `method=overlay` (`StandardOverlayQuadProcessor`) to match Continuity's full-block and
/// front-occlusion checks.
pub type NeighborSolidLookup<'a> = &'a dyn Fn(IVec3) -> (bool, bool);

/// High-performance CTM Rule Solver indexed for fast per-face resolution during chunk meshing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CtmSolver {
    pub rules: Vec<CtmRule>,
    pub rules_by_block: HashMap<String, Vec<usize>>,
    pub rules_by_tile: HashMap<ResourceLocation, Vec<usize>>,
    has_overlay_rules: bool,
}

impl CtmSolver {
    /// Creates a new `CtmSolver` from an array of loaded `CtmRule`s, sorting by Continuity
    /// precedence (`prioritized` -> `pack_priority` -> `weight` -> `source_path`).
    pub fn new(mut rules: Vec<CtmRule>) -> Self {
        rules.sort_by(|a, b| a.cmp_precedence(b));

        let mut rules_by_block: HashMap<String, Vec<usize>> = HashMap::new();
        let mut rules_by_tile: HashMap<ResourceLocation, Vec<usize>> = HashMap::new();
        let mut has_overlay_rules = false;

        for (idx, rule) in rules.iter().enumerate() {
            if rule.is_overlay {
                has_overlay_rules = true;
            }
            for mb in &rule.match_blocks {
                rules_by_block
                    .entry(mb.block.clone())
                    .or_default()
                    .push(idx);
            }
            for mt in &rule.match_tiles {
                rules_by_tile.entry(mt.clone()).or_default().push(idx);
            }
        }

        Self {
            rules,
            rules_by_block,
            rules_by_tile,
            has_overlay_rules,
        }
    }

    /// Returns `true` if the solver contains at least one overlay CTM rule.
    #[inline]
    pub fn has_overlay_rules(&self) -> bool {
        self.has_overlay_rules
    }

    /// Returns `true` if any overlay CTM rule directly matches `state` (by block name or
    /// unit-cube base tile), or if any base CTM rule matching `state` can output a tile targeted
    /// by an overlay rule.
    pub fn overlay_applies_to_state(&self, state: &str) -> bool {
        if !self.has_overlay_rules {
            return false;
        }
        let block_name = extract_block_name(state);
        let canonical = canonical_block_cow(block_name);
        if let Some(indices) = self.rules_by_block.get(canonical.as_ref()) {
            if self.indices_can_trigger_overlay(indices) {
                return true;
            }
        }
        let clean_block = block_name.strip_prefix("minecraft:").unwrap_or(block_name);
        let base_tile = ResourceLocation::new("minecraft", format!("block/{clean_block}"));
        self.overlay_applies_to_tile(&base_tile)
    }

    /// Returns `true` if any overlay CTM rule matches `tile`, or if a base CTM rule matching
    /// `tile` can output a tile targeted by an overlay rule.
    pub fn overlay_applies_to_tile(&self, tile: &ResourceLocation) -> bool {
        if !self.has_overlay_rules {
            return false;
        }
        self.rules_by_tile
            .get(tile)
            .is_some_and(|indices| self.indices_can_trigger_overlay(indices))
    }

    fn indices_can_trigger_overlay(&self, indices: &[usize]) -> bool {
        for &idx in indices {
            let rule = &self.rules[idx];
            if rule.is_overlay {
                return true;
            }
            for out_tile in rule.tiles.iter().flatten() {
                if let Some(ov_indices) = self.rules_by_tile.get(out_tile) {
                    if ov_indices.iter().any(|&oi| self.rules[oi].is_overlay) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Whether any rule can match `state`, by block name or by the base tile the mesher derives
    /// from it.
    pub fn applies_to_state(&self, state: &str) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let block_name = extract_block_name(state);
        if block_name.contains(':') {
            if self.rules_by_block.contains_key(block_name) {
                return true;
            }
        } else {
            let canonical = format!("{}:{}", DEFAULT_NAMESPACE, block_name);
            if self.rules_by_block.contains_key(&canonical) {
                return true;
            }
        }

        let clean_block = block_name.strip_prefix("minecraft:").unwrap_or(block_name);
        let base_tile = ResourceLocation::new("minecraft", format!("block/{clean_block}"));
        self.rules_by_tile.contains_key(&base_tile)
    }

    /// Resolves the final CTM face output for a block face using canonical face tangents.
    pub fn resolve_face<F, S>(
        &self,
        state: &str,
        face: Direction,
        world_pos: IVec3,
        base_tile: Option<&ResourceLocation>,
        biome: Option<&str>,
        get_block: F,
    ) -> Option<CtmResolvedFace>
    where
        F: Fn(IVec3) -> Option<S>,
        S: AsRef<str>,
    {
        self.resolve_face_with_tangents(
            state,
            face,
            face.canonical_face_tangents(),
            world_pos,
            base_tile,
            biome,
            get_block,
            None,
        )
    }

    /// Resolves the final CTM face output for a block face with explicit 2D face tangents
    /// `(up, left)`, Continuity multipass chaining (up to 4 passes), and optional neighbor tile
    /// lookup for `connect=tile` / `connectTiles`.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_face_with_tangents<F, S>(
        &self,
        state: &str,
        face: Direction,
        tangents: (Direction, Direction),
        world_pos: IVec3,
        base_tile: Option<&ResourceLocation>,
        biome: Option<&str>,
        get_block: F,
        get_neighbor_tile: Option<NeighborTileLookup<'_>>,
    ) -> Option<CtmResolvedFace>
    where
        F: Fn(IVec3) -> Option<S>,
        S: AsRef<str>,
    {
        if self.rules.is_empty() {
            return None;
        }

        let (block_candidates, tile_candidates) = self.candidate_slices(state, base_tile);

        let mut applied_rules = [usize::MAX; MAX_CTM_PASSES];
        let mut applied_count = 0usize;
        let mut current: Option<CtmResolvedFace> = None;

        for_each_merged_index(block_candidates, tile_candidates, |idx| {
            let rule = &self.rules[idx];
            if rule.is_overlay || !rule.matches_block(state, face, world_pos, base_tile, biome) {
                return false;
            }
            if let Some(resolved) = rule.solve_face_inner(
                state,
                face,
                tangents,
                world_pos,
                base_tile,
                &get_block,
                get_neighbor_tile,
            ) {
                applied_rules[applied_count] = idx;
                applied_count += 1;
                current = Some(resolved);
                return true;
            }
            false
        });

        let mut resolved = current?;

        for _pass in 1..MAX_CTM_PASSES {
            let prev_tile: CtmTileRef = match &resolved {
                CtmResolvedFace::Single(t) => t.clone(),
                CtmResolvedFace::Quadrants(_) => break,
            };
            let Some(next_candidates) = self.rules_by_tile.get(&prev_tile.location) else {
                break;
            };
            let mut advanced = false;
            for &idx in next_candidates {
                if applied_rules[..applied_count].contains(&idx) {
                    continue;
                }
                let rule = &self.rules[idx];
                if rule.is_overlay
                    || !rule.matches_block(state, face, world_pos, Some(&prev_tile.location), biome)
                {
                    continue;
                }
                if let Some(mut next_resolved) = rule.solve_face_inner(
                    state,
                    face,
                    tangents,
                    world_pos,
                    Some(&prev_tile.location),
                    &get_block,
                    get_neighbor_tile,
                ) {
                    inherit_tint_override(&mut next_resolved, &prev_tile);
                    applied_rules[applied_count] = idx;
                    applied_count += 1;
                    resolved = next_resolved;
                    advanced = true;
                    break;
                }
            }
            if !advanced {
                break;
            }
        }

        Some(resolved)
    }

    /// Resolves all matching overlay CTM layers (`method=overlay` and `overlay_*`) to be emitted
    /// on top of the base face (in Continuity precedence order, without replacing the base quad).
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_overlays_with_tangents<F, S>(
        &self,
        state: &str,
        face: Direction,
        tangents: (Direction, Direction),
        world_pos: IVec3,
        base_tile: Option<&ResourceLocation>,
        biome: Option<&str>,
        get_block: F,
        get_neighbor_tile: Option<NeighborTileLookup<'_>>,
        get_neighbor_solid: Option<NeighborSolidLookup<'_>>,
    ) -> Vec<CtmTileRef>
    where
        F: Fn(IVec3) -> Option<S>,
        S: AsRef<str>,
    {
        if !self.has_overlay_rules {
            return Vec::new();
        }

        let (block_candidates, tile_candidates) = self.candidate_slices(state, base_tile);
        let mut overlays = Vec::new();

        for_each_merged_index(block_candidates, tile_candidates, |idx| {
            let rule = &self.rules[idx];
            if !rule.is_overlay || !rule.matches_block(state, face, world_pos, base_tile, biome) {
                return false;
            }

            if matches!(rule.method, CtmMethod::Overlay) {
                for tile_idx in solve_standard_overlay_tiles(
                    rule,
                    state,
                    face,
                    tangents,
                    world_pos,
                    base_tile,
                    &get_block,
                    get_neighbor_tile,
                    get_neighbor_solid,
                ) {
                    if let Some(tile_ref) = rule.tile_ref(tile_idx) {
                        overlays.push(tile_ref);
                    }
                }
            } else if let Some(CtmResolvedFace::Single(tile_ref)) = rule.solve_face_inner(
                state,
                face,
                tangents,
                world_pos,
                base_tile,
                &get_block,
                get_neighbor_tile,
            ) {
                overlays.push(tile_ref);
            }
            false
        });

        overlays
    }

    fn candidate_slices(
        &self,
        state: &str,
        base_tile: Option<&ResourceLocation>,
    ) -> (&[usize], &[usize]) {
        let block_name = extract_block_name(state);
        let canonical_name = canonical_block_cow(block_name);
        let block_candidates: &[usize] = self
            .rules_by_block
            .get(canonical_name.as_ref())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let tile_candidates: &[usize] = base_tile
            .and_then(|t| self.rules_by_tile.get(t))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        (block_candidates, tile_candidates)
    }

    /// Serializes internal rules list to a JSON string.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.rules)
    }

    /// Deserializes a `CtmSolver` from a JSON string of rules.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        let rules: Vec<CtmRule> = serde_json::from_str(json)?;
        Ok(Self::new(rules))
    }
}

fn canonical_block_cow(block_name: &str) -> Cow<'_, str> {
    if block_name.contains(':') {
        Cow::Borrowed(block_name)
    } else {
        Cow::Owned(format!("{}:{}", DEFAULT_NAMESPACE, block_name))
    }
}

/// Iterates merged ascending rule indices from two sorted index lists without duplicates.
/// Stops early when `visit` returns `true`.
fn for_each_merged_index(a: &[usize], b: &[usize], mut visit: impl FnMut(usize) -> bool) {
    let mut ai = 0usize;
    let mut bi = 0usize;
    while ai < a.len() || bi < b.len() {
        let idx = match (a.get(ai), b.get(bi)) {
            (Some(&x), Some(&y)) if x < y => {
                ai += 1;
                x
            }
            (Some(&x), Some(&y)) if y < x => {
                bi += 1;
                y
            }
            (Some(&x), Some(_)) => {
                ai += 1;
                bi += 1;
                x
            }
            (Some(&x), None) => {
                ai += 1;
                x
            }
            (None, Some(&y)) => {
                bi += 1;
                y
            }
            (None, None) => break,
        };
        if visit(idx) {
            break;
        }
    }
}

fn inherit_tint_override(resolved: &mut CtmResolvedFace, prev: &CtmTileRef) {
    let apply = |tile: &mut CtmTileRef| {
        if tile.tint_index.is_none() {
            tile.tint_index = prev.tint_index;
        }
        if tile.tint_block.is_none() {
            tile.tint_block = prev.tint_block.clone();
        }
    };
    match resolved {
        CtmResolvedFace::Single(tile) => apply(tile),
        CtmResolvedFace::Quadrants(quads) => {
            for tile in quads.iter_mut().flatten() {
                apply(tile);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solver(properties: &str) -> CtmSolver {
        let rule =
            CtmRule::parse_properties("optifine/ctm/test.properties", "minecraft", properties)
                .expect("rule must parse");
        CtmSolver::new(vec![rule])
    }

    #[test]
    fn applies_to_state_matches_block_rules_with_and_without_properties() {
        let solver = solver("matchBlocks=minecraft:bookshelf\nmethod=horizontal\ntiles=0-3\n");
        assert!(solver.applies_to_state("minecraft:bookshelf"));
        assert!(solver.applies_to_state("minecraft:bookshelf[waterlogged=false]"));
        assert!(solver.applies_to_state("bookshelf"));
        assert!(!solver.applies_to_state("minecraft:stone"));
        assert!(!solver.applies_to_state("minecraft:oak_bookshelf"));
    }

    #[test]
    fn applies_to_state_matches_tile_rules_through_the_mesher_base_tile() {
        let solver = solver("matchTiles=glass\nmethod=ctm\ntiles=0-46\n");
        assert!(solver.applies_to_state("minecraft:glass"));
        assert!(!solver.applies_to_state("minecraft:black_stained_glass"));
        assert!(!solver.applies_to_state("minecraft:oak_door"));
    }

    #[test]
    fn empty_solver_never_applies() {
        let solver = CtmSolver::new(Vec::new());
        assert!(!solver.applies_to_state("minecraft:glass"));
    }
}
