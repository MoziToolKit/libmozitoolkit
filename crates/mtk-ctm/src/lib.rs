// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]
//! # mtk-ctm
//!
//! Connected Textures Mod (OptiFine `.properties`, Continuity, Chisel `.png.mcmeta`, and Fusion)
//! rule parsing, resource-stack rule discovery, sprite expansion, and spatial [`CtmSolver`].

mod algorithms;
pub(crate) mod formats;
mod loader;
mod model;
mod solver;
mod tables;

pub(crate) const DEFAULT_NAMESPACE: &str = "minecraft";

use formats::optifine::parse_ctm_properties;

pub use loader::{build_ctm_solver, collect_sprites_including_ctm, load_ctm_rules};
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
