// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]
//! # libmtk
//!
//! **Application layer** of the libmozitoolkit core engine. This crate owns the
//! headless orchestration pipelines:
//!
//! - [`prebake`]: end-to-end headless asset precompilation into `.mtkcache` containers
//!   and cache-directory locking/readiness resolution;
//! - [`save`]: Anvil save loading and rolling region meshing;
//! - [`scene`]: `.mtkscene` loading and meshing;
//! - [`render`]: GPU-ready render batch conversion.
//!
//! Binary container, schema (`PackageManifest`, `PackageContents`, `AssetBundle`, `chunks`),
//! `AssetCacheReader`, `ScenePackageReader`, and `.mtkscene` export live in `mtk-package`.
//! Domain primitives live in individual `mtk-*` crates. This crate deliberately does **not**
//! re-export them: bindings and tools depend on the crate matching the layer they use, so the
//! dependency graph stays honest. See `docs/ARCHITECTURE.md` for the layering contract.

use thiserror::Error;

mod prebake;
mod render;
#[cfg(feature = "save")]
mod save;
mod scene;

pub use prebake::{
    acquire_cache_lock, cache_dir_stats, cache_lock_status, clear_cache_dir,
    evaluate_stack_readiness, newest_cache_package, prebake_all_models, precompile_all_assets,
    precompile_all_assets_with_progress, prune_cache_dir, resolve_active_cache_package,
    touch_cache_package, CacheDirStats, CacheLockGuard, CacheLockMode, CacheLockStatus,
    CachePruneStats, PrecompileConfig, PrecompileResult, StackReadiness, DEFAULT_MAX_CACHE_SIZE_MB,
};
pub use render::{build_render_scene, RenderBatch, RenderLayer, RenderScene};
#[cfg(feature = "save")]
pub use save::{
    load_and_mesh_save, start_save_region_stream, SaveMeshRequest, SaveMeshResult, SaveRegionStream,
};
pub use scene::{load_and_mesh_scene_package, LoadedScene, SceneLoadOptions};

/// Unified error type for all `libmtk` application-layer operations.
///
/// The Python/C bindings do not consume this type directly — each binding maps the domain error
/// to its own host-native exception at the boundary.
#[derive(Debug, Error)]
pub enum MtkError {
    #[error("Model error: {0}")]
    Model(#[from] mtk_model::ModelError),

    #[error("Voxel error: {0}")]
    Voxel(#[from] mtk_voxel_storage::VoxelError),

    #[error("Texture error: {0}")]
    Texture(#[from] mtk_texture::TextureError),

    #[error("Resource error: {0}")]
    Resource(#[from] mtk_resource::ResourceError),

    #[error("Material error: {0}")]
    Material(#[from] mtk_material::MaterialError),

    #[cfg(feature = "save")]
    #[error("Save error: {0}")]
    Save(#[from] mtk_save::SaveError),

    #[error("Package error: {0}")]
    Package(#[from] mtk_package::PackageError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Postcard error: {0}")]
    Postcard(#[from] postcard::Error),

    #[error("Thread pool error: {0}")]
    ThreadPool(String),

    #[error("Asset cache at '{path}' is locked ({reason})")]
    CacheLocked { path: String, reason: String },

    #[error("{0}")]
    Validation(String),
}
