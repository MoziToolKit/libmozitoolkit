//! # Scene Interchange Package Pipeline (`.mtkscene`)
//!
//! Provides high-level packaging, reading, and writing of lightweight MTK scene
//! interchange bundles containing sparse voxels, tree-shaken models, and compact mini-atlases.

mod exporter;
mod loader;
mod package;

pub use exporter::{
    export_scene_package, export_scene_package_from_cache, CtmMode, SceneAtlasSource,
    SceneCacheExportOptions, SceneExportRequest, SceneExportResult, SceneExporterConfig,
};
pub use loader::{load_and_mesh_scene_package, LoadedScene, SceneLoadOptions};
pub use package::{SceneBundle, ScenePackageReader, ValidationReport};
