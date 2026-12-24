// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! # `mtk-py` (Python Bindings for libmozitoolkit)
//!
//! Exposes `libmtk` data structures and high-performance algorithms to Python via PyO3.

mod attributes;
mod ctm;
mod extrude;
mod ipc;
mod material;
mod mesh;
mod model;
mod point_cloud;
mod protocol;
mod resource;
mod save;
mod scene;
mod subdivide;
mod sync;
mod texture;
mod uv;
mod voxel;

mod buffer;
mod profile;
mod progress;
mod threading;
mod unstable;

use pyo3::prelude::*;

/// Integer API version understood by this native extension.
///
/// v3: dropped the continuous visual entity surface (`build_entity_render_plan`,
///     `supported_visual_entity_ids`, visual-entity palette methods), tightened
///     `add_attribute_from_buffer` dtype/itemsize checks, and added
///     `set_thread_count` / `threading_info` / `newest_cache_package` /
///     `MeshData.materials_are_slots`.
/// v4: added `MesherConfig.allow_network` to gate outbound HTTP skin requests.
/// v5: replaced `MesherConfig.weld_vertices` with `weld_mode` ("manifold" | "per_vertex" | "none").
/// v6: removed external-OBJ material replacement APIs (`MaterialResolver`, `GridAtlasSpec`,
///     `build_material_palette`, `clean_material_identifier`, `builtin_biome_suffixes`,
///     `precompile_all_assets(..., resolver_overrides_json)`).
/// v7: removed `FaceCuller` public class (internally shared in Rust), removed 6 single-face UV
///     wrappers in favor of batch `scale_mesh_uvs_inplace`, added `load_and_mesh_scene_package`,
///     `normalize_dimension`/`resolve_world_directory`/`load_yefira_selection`,
///     `scan_minecraft_instances`/`scan_custom_instance_dir`/`probe_packs_batch`,
///     `evaluate_stack_readiness`/`cache_dir_stats`/`clear_cache_dir`, and `RegionStreamTask.drain_all`.
/// v8: replaced `export_scene_package(..., options=None, **kwargs)` with explicit typed parameters
///     after sinking scene/save/gallery/biome/cache/launcher orchestration into core crates.
/// v9: removed redundant `evaluate_cache_status` in favor of canonical `evaluate_stack_readiness`.
/// v10: added `CacheLockGuard`, `acquire_cache_lock`, and `cache_lock_status`; `clear_cache_dir`
///      and `precompile_all_assets` now reject locked cache directories.
/// v11: added `prune_cache_dir` and `max_cache_size_mb` LRU cache capacity enforcement on
///      `precompile_all_assets` (`PrecompileResult` gains `pruned_packages` / `pruned_bytes`).
/// v12: added `get_dynamic_entity_slots()` on `VoxelWorld` and `LiveSyncSession`.
/// v13: added `MesherConfig.deduplicate_coplanar_faces` (default `True` for DCC hosts) after
///      moving coplanar/zero-thickness face deduplication from prebake to meshing time.
/// v14: replaced `origin_centered: bool` with explicit `origin_anchor: Optional[tuple[float, float, float]]`
///      (`None` = bounds bottom-center, `(x, y, z)` = fixed Minecraft world coordinate) across
///      `MesherConfig`, `VoxelWorld`, `ScenePackageReader`, `load_and_mesh_scene_package`,
///      `export_scene_package`, and `SceneMetadata`; added `inverse_transform_position`,
///      `inverse_transform_direction`, `resolved_origin_anchor`, and `VoxelWorld.set_origin_anchor`.
/// v15: added zero-decompression save source hash-skip (`existing_region_hashes` on
///      `start_save_region_stream`, `expected_content_hash` on `load_and_mesh_minecraft_save`,
///      `RegionStreamTask.{skipped_regions,region_hashes}`, and `LevelData.{content_hash,skipped}`).
/// v16: added `LocalIpcServer` (OS local UDS / Windows Named Pipe framed byte-channel server)
///      backed by shared `mtk-ipc` for zero-network sidecar control-plane IPC.
pub const API_VERSION: u32 = 16;

pub(crate) use ctm::PyCtmSolver;
pub(crate) use ipc::PyLocalIpcServer;
pub(crate) use material::{
    compute_biome_tint_attributes_paletted, compute_mesh_biome_attributes_from_storage,
    get_all_biomes, get_biome_meta, reapply_uniform_biome_tint, PyBiomeResolver,
    PyVanillaColormaps,
};
pub(crate) use mesh::PyMeshData;
pub(crate) use model::PyBakedModelDatabase;
pub(crate) use point_cloud::PyVoxelPointCloud;
pub(crate) use resource::{
    acquire_cache_lock, cache_dir_stats, cache_lock_status, clear_cache_dir,
    compute_stack_fingerprint_from_paths, evaluate_stack_readiness, newest_cache_package,
    path_provides_vanilla_client, precompile_all_assets, probe_pack, probe_packs_batch,
    prune_cache_dir, resolve_active_cache_package, scan_custom_instance_dir,
    scan_minecraft_instances, PyAssetCache, PyCacheLockGuard, PyResourcePackStack,
};
pub(crate) use sync::{discover_local_sync_instances, PyLiveSyncServer, PyLiveSyncSession};
pub(crate) use texture::PyBakedAtlas;
pub(crate) use voxel::{PyMesherConfig, PyRegionStreamTask, PyVoxelStorage, PyVoxelWorld};

pub(crate) fn shared_face_culler() -> mtk_cull::FaceCuller {
    static SHARED_FACE_CULLER: std::sync::OnceLock<mtk_cull::FaceCuller> =
        std::sync::OnceLock::new();
    SHARED_FACE_CULLER
        .get_or_init(mtk_cull::FaceCuller::default)
        .clone()
}

/// Package version string injected at build time from `MTK_PACKAGE_VERSION` or `pyproject.toml`.
pub const PKG_VERSION: &str = env!("MTK_PACKAGE_VERSION");

/// Returns the native core package version string.
#[pyfunction]
pub fn version() -> &'static str {
    PKG_VERSION
}

/// Returns the integer API contract version expected by the Blender glue layer.
#[pyfunction]
pub fn api_version() -> u32 {
    API_VERSION
}

/// Normalizes a legacy banner pattern short-code or identifier to standard pattern stem.
#[pyfunction]
pub fn normalize_banner_pattern(code_or_name: &str) -> &'static str {
    mtk_resource::banner::normalize_banner_pattern(code_or_name)
}

/// Main entrypoint for Python module `libmtk_py`.
#[pymodule]
fn libmtk_py(m: &Bound<'_, PyModule>) -> PyResult<()> {
    // 1. Mesh & Core
    m.add_class::<PyMeshData>()?;
    m.add_function(wrap_pyfunction!(subdivide::adaptive_pixel_split_mesh, m)?)?;
    m.add_function(wrap_pyfunction!(mesh::analyze_mesh_hard_edges, m)?)?;

    // 2. Voxel Storage & Config & World & Point Cloud
    m.add_class::<PyVoxelStorage>()?;
    m.add_class::<PyMesherConfig>()?;
    m.add_class::<PyVoxelWorld>()?;
    m.add_class::<PyRegionStreamTask>()?;
    m.add_class::<PyVoxelPointCloud>()?;

    // 4. Live Sync, Local IPC & Protocol
    m.add_class::<PyLiveSyncSession>()?;
    m.add_class::<PyLiveSyncServer>()?;
    m.add_class::<PyLocalIpcServer>()?;
    m.add_function(wrap_pyfunction!(discover_local_sync_instances, m)?)?;

    // 5. Resource Pack & Textures
    m.add_class::<PyResourcePackStack>()?;
    m.add_class::<PyCtmSolver>()?;
    m.add_class::<PyBakedAtlas>()?;
    m.add_class::<PyAssetCache>()?;
    m.add_class::<PyCacheLockGuard>()?;
    m.add_function(wrap_pyfunction!(acquire_cache_lock, m)?)?;
    m.add_function(wrap_pyfunction!(cache_lock_status, m)?)?;
    m.add_function(wrap_pyfunction!(precompile_all_assets, m)?)?;
    m.add_function(wrap_pyfunction!(normalize_banner_pattern, m)?)?;
    m.add_function(wrap_pyfunction!(resolve_active_cache_package, m)?)?;
    m.add_function(wrap_pyfunction!(compute_stack_fingerprint_from_paths, m)?)?;
    m.add_function(wrap_pyfunction!(newest_cache_package, m)?)?;
    m.add_function(wrap_pyfunction!(probe_pack, m)?)?;
    m.add_function(wrap_pyfunction!(probe_packs_batch, m)?)?;
    m.add_function(wrap_pyfunction!(scan_minecraft_instances, m)?)?;
    m.add_function(wrap_pyfunction!(scan_custom_instance_dir, m)?)?;
    m.add_function(wrap_pyfunction!(path_provides_vanilla_client, m)?)?;
    m.add_function(wrap_pyfunction!(evaluate_stack_readiness, m)?)?;
    m.add_function(wrap_pyfunction!(cache_dir_stats, m)?)?;
    m.add_function(wrap_pyfunction!(clear_cache_dir, m)?)?;
    m.add_function(wrap_pyfunction!(prune_cache_dir, m)?)?;
    m.add_function(wrap_pyfunction!(threading::set_thread_count, m)?)?;
    m.add_function(wrap_pyfunction!(threading::threading_info, m)?)?;
    m.add_function(wrap_pyfunction!(
        texture::batch_analyze_transparent_faces_f32,
        m
    )?)?;

    // 6. Biome & Colormap
    m.add_class::<PyBiomeResolver>()?;
    m.add_class::<PyVanillaColormaps>()?;
    m.add_function(wrap_pyfunction!(compute_biome_tint_attributes_paletted, m)?)?;
    m.add_function(wrap_pyfunction!(
        compute_mesh_biome_attributes_from_storage,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(reapply_uniform_biome_tint, m)?)?;
    m.add_function(wrap_pyfunction!(get_biome_meta, m)?)?;
    m.add_function(wrap_pyfunction!(get_all_biomes, m)?)?;
    m.add_function(wrap_pyfunction!(material::sample_colormap_colors, m)?)?;
    m.add("TINT_TYPE_NONE", mtk_material::TINT_TYPE_NONE)?;
    m.add("TINT_TYPE_GRASS", mtk_material::TINT_TYPE_GRASS)?;
    m.add("TINT_TYPE_FOLIAGE", mtk_material::TINT_TYPE_FOLIAGE)?;
    m.add("TINT_TYPE_WATER", mtk_material::TINT_TYPE_WATER)?;
    m.add("TINT_TYPE_HARDCODED", mtk_material::TINT_TYPE_HARDCODED)?;
    m.add("TINT_TYPE_DRY_FOLIAGE", mtk_material::TINT_TYPE_DRY_FOLIAGE)?;

    // 7. Model Baker
    m.add_class::<PyBakedModelDatabase>()?;

    // 8. UV Geometry Algorithms & Extrude
    m.add_function(wrap_pyfunction!(uv::scale_mesh_uvs_inplace, m)?)?;
    m.add_function(wrap_pyfunction!(uv::repair_mesh_fluid_uv_inplace, m)?)?;
    m.add_function(wrap_pyfunction!(uv::generate_random_extrude_heights, m)?)?;
    m.add_function(wrap_pyfunction!(
        extrude::process_flat_mesh_extrude_repair,
        m
    )?)?;

    // 9. Minecraft Save Loader
    m.add_function(wrap_pyfunction!(save::inspect_minecraft_save, m)?)?;
    m.add_function(wrap_pyfunction!(save::load_and_mesh_minecraft_save, m)?)?;
    m.add_function(wrap_pyfunction!(save::start_save_region_stream, m)?)?;
    m.add_function(wrap_pyfunction!(save::normalize_dimension, m)?)?;
    m.add_function(wrap_pyfunction!(save::resolve_world_directory, m)?)?;
    m.add_function(wrap_pyfunction!(save::load_yefira_selection, m)?)?;

    // 10. Visual Entities & Entity Render Plan

    // 11. Scene Interchange (.mtkscene)
    m.add_class::<scene::PyScenePackageReader>()?;
    m.add_function(wrap_pyfunction!(scene::export_scene_package, m)?)?;
    m.add_function(wrap_pyfunction!(scene::load_and_mesh_scene_package, m)?)?;

    // 12. Metadata
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add("__version__", PKG_VERSION)?;
    m.add_function(wrap_pyfunction!(api_version, m)?)?;

    // 12. Unstable and experimental APIs
    {
        let py = m.py();
        unstable::register_submodule(py, m)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests;
