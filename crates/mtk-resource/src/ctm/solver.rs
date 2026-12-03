use crate::ctm::algorithms::{
    solve_compact_quadrants_with_tangents, solve_full_ctm_with_tangents,
    solve_horizontal_vertical_with_tangents, solve_horizontal_with_tangents,
    solve_overlay_with_tangents, solve_random, solve_repeat_with_tangents, solve_top_with_tangents,
    solve_vertical_horizontal_with_tangents, solve_vertical_with_tangents,
};
use crate::ctm::types::{extract_block_name, ConnectLogic, CtmMethod, CtmResolvedFace, CtmRule};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};
use glam::IVec3;
use mtk_core::Direction;
use std::collections::HashMap;

impl CtmRule {
    /// Solves the final CTM face output (single tile or 4-quadrant compact split) with explicit 2D face tangents `(up, left)`.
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
                        let canonical = if n_name.contains(':') {
                            n_name.to_string()
                        } else {
                            format!("{}:{}", DEFAULT_NAMESPACE, n_name)
                        };
                        names.contains(&canonical)
                    }
                    ConnectLogic::SameTile | ConnectLogic::Textures(_) => {
                        extract_block_name(state) == extract_block_name(n_str)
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

        match &self.method {
            CtmMethod::Full => {
                let tile_idx = solve_full_ctm_with_tangents(face, tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Compact => {
                let [q0, q1, q2, q3] =
                    solve_compact_quadrants_with_tangents(face, tangents, &check_connect);
                if q0 == q1 && q1 == q2 && q2 == q3 {
                    self.tile_ref(q0).map(CtmResolvedFace::Single)
                } else {
                    Some(CtmResolvedFace::Quadrants([
                        self.tile_ref(q0)?,
                        self.tile_ref(q1)?,
                        self.tile_ref(q2)?,
                        self.tile_ref(q3)?,
                    ]))
                }
            }
            CtmMethod::Horizontal => {
                let tile_idx = solve_horizontal_with_tangents(face, tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Vertical => {
                let tile_idx = solve_vertical_with_tangents(face, tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::HorizontalVertical => {
                let tile_idx =
                    solve_horizontal_vertical_with_tangents(face, tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::VerticalHorizontal => {
                let tile_idx =
                    solve_vertical_horizontal_with_tangents(face, tangents, &check_connect);
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Top => {
                if solve_top_with_tangents(face, tangents, &check_connect) {
                    self.tile_ref(0).map(CtmResolvedFace::Single)
                } else {
                    None
                }
            }
            CtmMethod::Repeat { width, height } => {
                let tile_idx =
                    solve_repeat_with_tangents(face, tangents, world_pos, *width, *height)?;
                self.tile_ref(tile_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Random {
                weights,
                total_weight,
                symmetry,
                linked,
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
                    self.tiles.len(),
                    get_block,
                );
                self.tile_ref(chosen_idx).map(CtmResolvedFace::Single)
            }
            CtmMethod::Fixed => self.tile_ref(0).map(CtmResolvedFace::Single),
            CtmMethod::Overlay => {
                let tile_idx = solve_overlay_with_tangents(face, tangents, &check_connect)?;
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
}

impl CtmSolver {
    /// Creates a new `CtmSolver` from an array of loaded `CtmRule`s, sorting by priority.
    pub fn new(mut rules: Vec<CtmRule>) -> Self {
        rules.sort_by_key(|r| std::cmp::Reverse(r.priority));

        let mut rules_by_block: HashMap<String, Vec<usize>> = HashMap::new();
        let mut rules_by_tile: HashMap<ResourceLocation, Vec<usize>> = HashMap::new();

        for (idx, rule) in rules.iter().enumerate() {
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
        }
    }

    /// Whether any rule can match `state`, by block name or by the base tile the mesher derives
    /// from it.
    ///
    /// Exact by construction: [`Self::resolve_face`] only looks up these two keys, so `false`
    /// means it would return `None` and the caller's pre-resolved fallback would be used
    /// unchanged. The voxel mesher resolves this once per blockstate instead of paying a
    /// `ResourceLocation` + `String` allocation on every one of millions of faces.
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

        // Mirror the base tile the mesher builds in `resolve_unit_cube_face_shading`.
        let clean_block = block_name.strip_prefix("minecraft:").unwrap_or(block_name);
        let base_tile = ResourceLocation::new("minecraft", format!("block/{clean_block}"));
        self.rules_by_tile.contains_key(&base_tile)
    }

    /// Resolves the final CTM face output for a block face given its state, orientation, position, and neighbor query closure.
    /// Uses canonical face tangents.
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
        )
    }

    /// Resolves the final CTM face output for a block face with explicit 2D face tangents `(up, left)`.
    pub fn resolve_face_with_tangents<F, S>(
        &self,
        state: &str,
        face: Direction,
        tangents: (Direction, Direction),
        world_pos: IVec3,
        base_tile: Option<&ResourceLocation>,
        biome: Option<&str>,
        get_block: F,
    ) -> Option<CtmResolvedFace>
    where
        F: Fn(IVec3) -> Option<S>,
        S: AsRef<str>,
    {
        if self.rules.is_empty() {
            return None;
        }

        let block_name = extract_block_name(state);
        let canonical_name = if block_name.contains(':') {
            block_name.to_string()
        } else {
            format!("{}:{}", DEFAULT_NAMESPACE, block_name)
        };

        // 1. Try match by block
        if let Some(rule_indices) = self.rules_by_block.get(&canonical_name) {
            for &idx in rule_indices {
                let rule = &self.rules[idx];
                if rule.matches_block(state, face, world_pos, base_tile, biome) {
                    if let Some(resolved) =
                        rule.solve_face_with_tangents(state, face, tangents, world_pos, &get_block)
                    {
                        return Some(resolved);
                    }
                }
            }
        }

        // 2. Try match by base tile
        if let Some(tile_loc) = base_tile {
            if let Some(rule_indices) = self.rules_by_tile.get(tile_loc) {
                for &idx in rule_indices {
                    let rule = &self.rules[idx];
                    if rule.matches_block(state, face, world_pos, base_tile, biome) {
                        if let Some(resolved) = rule
                            .solve_face_with_tangents(state, face, tangents, world_pos, &get_block)
                        {
                            return Some(resolved);
                        }
                    }
                }
            }
        }

        None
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
        // Un-namespaced states canonicalize exactly like `resolve_face` does.
        assert!(solver.applies_to_state("bookshelf"));
        assert!(!solver.applies_to_state("minecraft:stone"));
        assert!(!solver.applies_to_state("minecraft:oak_bookshelf"));
    }

    #[test]
    fn applies_to_state_matches_tile_rules_through_the_mesher_base_tile() {
        let solver = solver("matchTiles=glass\nmethod=ctm\ntiles=0-46\n");
        assert!(solver.applies_to_state("minecraft:glass"));
        assert!(!solver.applies_to_state("minecraft:black_stained_glass"));
        // The mesher derives `block/<clean block id>`, not the real texture of every model, so a
        // rule keyed on a model's own texture must not be reported as matching here...
        assert!(!solver.applies_to_state("minecraft:oak_door"));
    }

    #[test]
    fn empty_solver_never_applies() {
        let solver = CtmSolver::new(Vec::new());
        assert!(!solver.applies_to_state("minecraft:glass"));
    }
}
