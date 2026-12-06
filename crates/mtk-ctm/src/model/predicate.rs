use serde::{Deserialize, Serialize};

use super::matcher::{extract_block_name, BlockMatch};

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
