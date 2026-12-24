// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![deny(unsafe_code)]

//! # mtk-package
//!
//! Unified binary package container, shared payload schema, `.mtkcache` reader,
//! and `.mtkscene` interchange codec/exporter for MoziToolKit.

mod cache;
mod container;
mod error;
mod scene;
mod schema;

pub use cache::{fingerprint_str_to_bytes16, AssetCacheReader};
pub use container::{
    ChunkWriteOptions, MtkPackageFileWriter, MtkPackageReader, MtkPackageWriter, PackageHeader,
    PackageProfile, CURRENT_VERSION_MAJOR,
};
pub use error::{PackageError, PackageResult};
pub use scene::{
    export_scene_package, export_scene_package_from_cache, AtlasLayerSource, BiomeAssetSource,
    CtmAssetSource, CtmMode, EntityAssetSource, SceneAtlasSource, SceneBundle,
    SceneCacheExportOptions, SceneExportRequest, SceneExportResult, SceneExporterConfig,
    ScenePackageReader, SceneSourceCapabilities, ValidationReport,
};
pub use schema::{
    chunks, AssetBundle, PackageContents, PackageManifest, SceneCapabilities,
    ASSET_CACHE_FORMAT_VERSION, MIN_SUPPORTED_SCENE_FORMAT_VERSION, SCENE_PACKAGE_FORMAT_VERSION,
};
