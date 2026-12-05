use glam::IVec3;
use mtk_core::Direction;

use crate::ctm::algorithms::{
    solve_compact_quadrants_with_tangents, solve_full_ctm_with_tangents,
    solve_horizontal_vertical_with_tangents, solve_horizontal_with_tangents,
    solve_overlay_with_tangents, solve_random, solve_repeat_with_tangents, solve_top_with_tangents,
    solve_vertical_horizontal_with_tangents, solve_vertical_with_tangents,
};
use crate::ctm::model::{extract_block_name, ConnectLogic, CtmMethod, CtmResolvedFace, CtmRule};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};

use super::NeighborTileLookup;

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
