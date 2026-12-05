//! Unified CTM intermediate representation (IR) shared across all format parsers and the solver.

mod matcher;
mod orientation;
mod predicate;
mod rule;

pub use matcher::{extract_block_name, BlockMatch, ConnectLogic};
pub use orientation::{extract_state_axis, CtmOrientationMode, CtmSymmetry};
pub use predicate::CtmConnectPredicate;
pub use rule::{CtmMethod, CtmOverlayLayer, CtmResolvedFace, CtmRule, CtmTileRef};

pub(crate) use rule::coordinate_random;
