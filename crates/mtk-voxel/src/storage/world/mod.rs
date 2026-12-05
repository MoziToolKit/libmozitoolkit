//! # Voxel World Storage
//!
//! Provides sparse 3D chunk-section world management, snapshot diffing,
//! boundary seam dirty tracking, known empty sections, and padded boundary extraction.

mod biome_meta;
mod bounds;
mod container;
mod debug;
mod io;
mod manifest;
mod padded;
mod snapshot;
#[cfg(test)]
mod tests;

pub use container::*;
pub use debug::DEBUG_WORLD_Y;
