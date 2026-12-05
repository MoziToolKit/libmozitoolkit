//! # `mtk-py` Process-Wide Shared Face Culling Engine
//!
//! `FaceCuller` owns a blockstate-keyed metadata cache. Keeping a single
//! process-wide instance inside Rust avoids exposing a 1-method handle across FFI
//! while sharing the warm cache automatically across all `VoxelWorld`,
//! `LiveSyncSession`, and save-meshing calls.

use std::sync::OnceLock;

use mtk_cull::FaceCuller;

static SHARED_FACE_CULLER: OnceLock<FaceCuller> = OnceLock::new();

pub(crate) fn shared_face_culler() -> FaceCuller {
    SHARED_FACE_CULLER.get_or_init(FaceCuller::default).clone()
}
