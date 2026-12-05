mod algorithms;
pub(crate) mod formats;
mod model;
mod solver;
mod tables;

#[cfg(test)]
mod tests;

use formats::optifine::parse_ctm_properties;

pub use model::{
    extract_block_name, extract_state_axis, BlockMatch, ConnectLogic, CtmConnectPredicate,
    CtmMethod, CtmOrientationMode, CtmOverlayLayer, CtmResolvedFace, CtmRule, CtmSymmetry,
    CtmTileRef,
};
pub use solver::{CtmSolver, NeighborSolidLookup, NeighborTileLookup};

impl CtmRule {
    /// Parse an OptiFine / Continuity `.properties` file into a `CtmRule`.
    #[inline]
    pub fn parse_properties(source_path: &str, namespace: &str, content: &str) -> Option<Self> {
        parse_ctm_properties(source_path, namespace, content)
    }
}
