use crate::ctm::algorithms::{
    solve_compact_quadrants_with_tangents, solve_full_ctm_with_tangents,
    solve_horizontal_vertical_with_tangents, solve_horizontal_with_tangents,
    solve_overlay_with_tangents, solve_random, solve_repeat_with_tangents,
    solve_standard_overlay_tiles, solve_top_with_tangents, solve_vertical_horizontal_with_tangents,
    solve_vertical_with_tangents,
};
use crate::ctm::types::{
    extract_block_name, ConnectLogic, CtmMethod, CtmResolvedFace, CtmRule, CtmTileRef,
};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};
use glam::IVec3;
use mtk_core::Direction;
use std::borrow::Cow;
use std::collections::HashMap;

/// Maximum number of chained CTM passes per face (mirrors Continuity `CtmBlockStateModel.PASSES`).
const MAX_CTM_PASSES: usize = 4;

/// Optional callback returning the base atlas sprite of a neighboring block on `face`, used for
/// `connect=tile` (`ConnectLogic::SameTile`) and `connectTiles=` (`ConnectLogic::Textures`).
pub type NeighborTileLookup<'a> = &'a dyn Fn(IVec3, Direction) -> Option<ResourceLocation>;

/// Optional callback returning `(is_full_cube, is_solid_render)` for a neighboring block position,
/// used by `method=overlay` (`StandardOverlayQuadProcessor`) to match Continuity's full-block and
/// front-occlusion checks.
pub type NeighborSolidLookup<'a> = &'a dyn Fn(IVec3) -> (bool, bool);

impl CtmRule {
    /// Solves the final CTM face output (single tile or 4-quadrant compact split) with explicit
    /// 2D face tangents `(up, left)`.
    pub fn solve_face_with_tangents<F, S>(
        &self,
        state: &str,
        face: Direction,
        tangents: (Direction, Direction),
        world_pos: IVec3,
        get_block: &F,
    ) -> Option<CtmResolvedFace>
    where
        F: Fn(IVec3) -> Option<S>,
        S: AsRef<str>,
    {
        self.solve_face_inner(state, face, tangents, world_pos, None, get_block, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn solve_face_inner<F, S>(
        &self,
        state: &str,
        face: Direction,
        tangents: (Direction, Direction),
        world_pos: IVec3,
        base_tile: Option<&ResourceLocation>,
        get_block: &F,
        get_neighbor_tile: Option<NeighborTileLookup<'_>>,
    ) -> Option<CtmResolvedFace>
    where
        F: Fn(IVec3) -> Option<S>,
        S: AsRef<str>,
    {
        let inner_seams = self.inner_seams;
        let face_offset = face.offset();
        let check_neighbor = |offset: IVec3| -> bool {
            let n_pos = world_pos + offset;
            if let Some(neighbor_state) = get_block(n_pos) {
                let n_str = neighbor_state.as_ref();
                match &self.connect_logic {
                    ConnectLogic::SameBlock => {
                        extract_block_name(state) == extract_block_name(n_str)
                    }
                    ConnectLogic::SameState => state == n_str,
                    ConnectLogic::BlockNames(names) => {
                        let n_name = extract_block_name(n_str);
                        if n_name.contains(':') {
                            names.iter().any(|entry| entry == n_name)
                        } else {
                            names.iter().any(|entry| {
                                entry
                                    .strip_prefix(DEFAULT_NAMESPACE)
                                    .and_then(|rest| rest.strip_prefix(':'))
                                    == Some(n_name)
                            })
                        }
                    }
                    ConnectLogic::SameTile => {
                        if let (Some(tile_fn), Some(bt)) = (get_neighbor_tile, base_tile) {
                            tile_fn(n_pos, face).as_ref() == Some(bt)
                        } else {
                            extract_block_name(state) == extract_block_name(n_str)
                        }
                    }
                    ConnectLogic::Textures(allowed) => {
                        if let Some(tile_fn) = get_neighbor_tile {
                            tile_fn(n_pos, face).is_some_and(|nt| allowed.contains(&nt))
                        } else {
                            extract_block_name(state) == extract_block_name(n_str)
                        }
                    }
                    ConnectLogic::Predicate(pred) => {
                        let front_opt = get_block(n_pos + face_offset);
                        pred.evaluate(state, n_str, front_opt.as_ref().map(|s| s.as_ref()))
                    }
                }
            } else {
                false
            }
        };

        // `innerSeams=true`: a neighbour connects only when the block behind it does not, so the
        // seam is interior to a thick wall rather than on its surface (Continuity
        // `ConnectionPredicate.shouldConnect`).
        let check_connect = |offset: IVec3| -> bool {
            if !check_neighbor(offset) {
                return false;
            }
            if inner_seams {
                !check_neighbor(offset + face_offset)
            } else {
                true
            }
        };

        let effective_tangents = self
            .orientation_mode
            .resolve_tangents(face, state, tangents);

        match &self.method {
            CtmMethod::Full => {
                let tile_idx =
                    solve_full_ctm_with_tangents(face, effective_tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Compact { tile_replacements } => {
                if !tile_replacements.is_empty() {
                    let ctm_idx =
                        solve_full_ctm_with_tangents(face, effective_tangents, &check_connect)
                            as u8;
                    if let Some(&rep_tile) = tile_replacements.get(&ctm_idx) {
                        return self.tile_ref(rep_tile).map(CtmResolvedFace::Single);
                    }
                }
                let [q0, q1, q2, q3] =
                    solve_compact_quadrants_with_tangents(face, effective_tangents, &check_connect);
                if q0 == q1 && q1 == q2 && q2 == q3 {
                    self.tile_ref(q0).map(CtmResolvedFace::Single)
                } else {
                    let resolved = [
                        self.tile_ref(q0),
                        self.tile_ref(q1),
                        self.tile_ref(q2),
                        self.tile_ref(q3),
                    ];
                    if resolved.iter().all(Option::is_none) {
                        None
                    } else {
                        Some(CtmResolvedFace::Quadrants(resolved))
                    }
                }
            }
            CtmMethod::Horizontal => {
                let tile_idx =
                    solve_horizontal_with_tangents(face, effective_tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Vertical => {
                let tile_idx =
                    solve_vertical_with_tangents(face, effective_tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::HorizontalVertical => {
                let tile_idx = solve_horizontal_vertical_with_tangents(
                    face,
                    effective_tangents,
                    &check_connect,
                );
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::VerticalHorizontal => {
                let tile_idx = solve_vertical_horizontal_with_tangents(
                    face,
                    effective_tangents,
                    &check_connect,
                );
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Top => {
                if solve_top_with_tangents(face, state, effective_tangents, &check_connect) {
                    self.tile_ref(0).map(CtmResolvedFace::Single)
                } else {
                    None
                }
            }
            CtmMethod::Repeat {
                width,
                height,
                symmetry,
            } => {
                let tile_idx = solve_repeat_with_tangents(
                    face,
                    state,
                    tangents,
                    self.orientation_mode,
                    *symmetry,
                    world_pos,
                    *width,
                    *height,
                )?;
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Random {
                weights,
                total_weight,
                symmetry,
                linked,
                random_loops,
            } => {
                if self.tiles.is_empty() {
                    return None;
                }
                let chosen_idx = solve_random(
                    state,
                    face,
                    world_pos,
                    weights,
                    *total_weight,
                    *symmetry,
                    *linked,
                    *random_loops,
                    self.tiles.len(),
                    get_block,
                );
                self.tile_ref(chosen_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Fixed => self.tile_ref(0).map(CtmResolvedFace::Single),
            CtmMethod::Overlay => {
                let tile_idx =
                    solve_overlay_with_tangents(face, effective_tangents, &check_connect)?;
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
        }
    }
}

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
        let canonical: Cow<'_, str> = if block_name.contains(':') {
            Cow::Borrowed(block_name)
        } else {
            Cow::Owned(format!("{}:{}", DEFAULT_NAMESPACE, block_name))
        };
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
            // A base CTM rule can swap the face tile to one of `rule.tiles`, which an overlay
            // rule may match via `matchTiles`.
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

        let block_name = extract_block_name(state);
        let canonical_name: Cow<'_, str> = if block_name.contains(':') {
            Cow::Borrowed(block_name)
        } else {
            Cow::Owned(format!("{}:{}", DEFAULT_NAMESPACE, block_name))
        };

        let block_candidates: &[usize] = self
            .rules_by_block
            .get(canonical_name.as_ref())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let tile_candidates: &[usize] = base_tile
            .and_then(|t| self.rules_by_tile.get(t))
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        // Pass 0: walk merged (block_candidates, tile_candidates) in ascending rule index order
        // so Continuity's `(prioritized, pack_priority, weight, source_path)` order is strictly
        // respected regardless of whether a rule matched by block or by tile.
        let mut applied_rules = [usize::MAX; MAX_CTM_PASSES];
        let mut applied_count = 0usize;
        let mut current: Option<CtmResolvedFace> = None;

        let mut bi = 0usize;
        let mut ti = 0usize;
        while bi < block_candidates.len() || ti < tile_candidates.len() {
            let idx = match (block_candidates.get(bi), tile_candidates.get(ti)) {
                (Some(&b), Some(&t)) if b < t => {
                    bi += 1;
                    b
                }
                (Some(&b), Some(&t)) if t < b => {
                    ti += 1;
                    t
                }
                (Some(&b), Some(_)) => {
                    bi += 1;
                    ti += 1;
                    b
                }
                (Some(&b), None) => {
                    bi += 1;
                    b
                }
                (None, Some(&t)) => {
                    ti += 1;
                    t
                }
                (None, None) => break,
            };

            let rule = &self.rules[idx];
            if rule.is_overlay {
                continue;
            }
            if rule.matches_block(state, face, world_pos, base_tile, biome) {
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
                    break;
                }
            }
        }

        let mut resolved = current?;

        // Passes 1..MAX_CTM_PASSES: Continuity multipass chaining. Only `Single` outputs feed
        // subsequent passes (`ctm_compact` quadrants are not valid for multipass), and only
        // `matchTiles` rules targeting the newly produced sprite participate.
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
                if rule.is_overlay {
                    continue;
                }
                if !rule.matches_block(state, face, world_pos, Some(&prev_tile.location), biome) {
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

        let block_name = extract_block_name(state);
        let canonical_name: Cow<'_, str> = if block_name.contains(':') {
            Cow::Borrowed(block_name)
        } else {
            Cow::Owned(format!("{}:{}", DEFAULT_NAMESPACE, block_name))
        };

        let block_candidates: &[usize] = self
            .rules_by_block
            .get(canonical_name.as_ref())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let tile_candidates: &[usize] = base_tile
            .and_then(|t| self.rules_by_tile.get(t))
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut overlays = Vec::new();
        let mut bi = 0usize;
        let mut ti = 0usize;
        while bi < block_candidates.len() || ti < tile_candidates.len() {
            let idx = match (block_candidates.get(bi), tile_candidates.get(ti)) {
                (Some(&b), Some(&t)) if b < t => {
                    bi += 1;
                    b
                }
                (Some(&b), Some(&t)) if t < b => {
                    ti += 1;
                    t
                }
                (Some(&b), Some(_)) => {
                    bi += 1;
                    ti += 1;
                    b
                }
                (Some(&b), None) => {
                    bi += 1;
                    b
                }
                (None, Some(&t)) => {
                    ti += 1;
                    t
                }
                (None, None) => break,
            };

            let rule = &self.rules[idx];
            if !rule.is_overlay || !rule.matches_block(state, face, world_pos, base_tile, biome) {
                continue;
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
        }

        overlays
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
