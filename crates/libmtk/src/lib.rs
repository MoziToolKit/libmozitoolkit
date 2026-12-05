#![forbid(unsafe_code)]
//! # libmtk
//!
//! **Application layer** of the libmozitoolkit core engine. This crate owns the
//! headless asset precompilation pipeline:
//!
//! - [`prebake`]: end-to-end headless asset precompilation into a single `.mtkcache` container
//!   (atlas stitching, biome resolver extraction, model database baking, manifest).
//!
//! Domain primitives (`MeshData`, `BakedModel`, `FaceCuller`, `SectionMesher`, ...) live in the
//! individual `mtk-*` crates. This crate deliberately does **not** re-export them: bindings and
//! tools depend on the domain crate matching the layer they use, so the dependency graph stays
//! honest. See `docs/ARCHITECTURE.md` for the layering contract.

use thiserror::Error;

mod package;
mod prebake;
mod render;
#[cfg(feature = "save")]
mod save;
mod scene;

pub use package::{chunks, PackageContents};
pub use package::{
    AssetBundle, PackageManifest, SceneCapabilities,
    ASSET_CACHE_FORMAT_VERSION as CACHE_FORMAT_VERSION, SCENE_PACKAGE_FORMAT_VERSION,
};
pub use prebake::{
    acquire_cache_lock, cache_dir_stats, cache_lock_status, clear_cache_dir,
    evaluate_stack_readiness, fingerprint_str_to_bytes16, newest_cache_package, prebake_all_models,
    precompile_all_assets, precompile_all_assets_with_progress, resolve_active_cache_package,
    AssetCacheReader, CacheDirStats, CacheLockGuard, CacheLockMode, CacheLockStatus,
    PrecompileConfig, PrecompileResult, StackReadiness, ASSET_CACHE_FORMAT_VERSION,
};
pub use render::{build_render_scene, RenderBatch, RenderScene};
#[cfg(feature = "save")]
pub use save::{
    load_and_mesh_save, start_save_region_stream, SaveMeshRequest, SaveMeshResult, SaveRegionStream,
};
pub use scene::{
    export_scene_package, export_scene_package_from_cache, load_and_mesh_scene_package, CtmMode,
    LoadedScene, SceneAtlasSource, SceneBundle, SceneCacheExportOptions, SceneExportRequest,
    SceneExportResult, SceneExporterConfig, SceneLoadOptions, ScenePackageReader, ValidationReport,
};

/// Unified error type for all `libmtk` application-layer operations.
///
/// The Python/C bindings do not consume this type directly — each binding maps the domain error
/// to its own host-native exception at the boundary.
#[derive(Debug, Error)]
pub enum MtkError {
    #[error("Model error: {0}")]
    Model(#[from] mtk_model::ModelError),

    #[error("Voxel error: {0}")]
    Voxel(#[from] mtk_voxel::VoxelError),

    #[error("Texture error: {0}")]
    Texture(#[from] mtk_texture::TextureError),

    #[error("Resource error: {0}")]
    Resource(#[from] mtk_resource::ResourceError),

    #[error("Material error: {0}")]
    Material(#[from] mtk_material::MaterialError),

    #[cfg(feature = "save")]
    #[error("Save error: {0}")]
    Save(#[from] mtk_save::SaveError),

    #[error("Package container error: {0}")]
    Package(#[from] mtk_package::PackageError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Postcard error: {0}")]
    Postcard(#[from] postcard::Error),

    #[error("Invalid package profile for scene: expected SceneInterchange, found {0:?}")]
    InvalidSceneProfile(mtk_package::PackageProfile),

    #[error("Unsupported scene package format version: found {found}")]
    UnsupportedSceneFormatVersion { found: u32 },

    #[error("Unsupported asset cache format version: found {found}")]
    UnsupportedCacheFormatVersion { found: u32 },

    #[error("Thread pool error: {0}")]
    ThreadPool(String),

    #[error("Asset cache at '{path}' is locked ({reason})")]
    CacheLocked { path: String, reason: String },

    #[error("{0}")]
    Validation(String),
}
