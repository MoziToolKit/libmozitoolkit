//! End-to-end Minecraft Java save loading, validation, and meshing pipeline.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::IVec3;
use mtk_core::{ExecutionProfile, ExecutionProfiler, MeshData, ProgressCallback};
use mtk_cull::FaceCuller;
use mtk_model::BakedModelDatabase;
use mtk_save::{LevelData, SaveLoader};
use mtk_voxel::{BlockEntityTextureProvider, MesherConfig, VoxelStorage, VoxelWorld};

use crate::prebake::AssetCacheReader;
use crate::MtkError;

/// Request parameters for [`load_and_mesh_save`].
pub struct SaveMeshRequest<'a> {
    pub world_dir: &'a Path,
    pub dimension: &'a str,
    pub min_coord: IVec3,
    pub max_coord: IVec3,
    pub config: Option<MesherConfig>,
    pub culler: Option<FaceCuller>,
    pub model_db: Option<Arc<BakedModelDatabase>>,
    pub num_threads: Option<usize>,
    pub skin_cache_dir: Option<PathBuf>,
    pub cache_package_path: Option<&'a Path>,
    pub force: bool,
    pub progress: Option<ProgressCallback<'a>>,
    pub block_entity_textures: Option<Box<dyn BlockEntityTextureProvider>>,
}

/// Output produced by [`load_and_mesh_save`].
pub struct SaveMeshResult {
    pub mesh: MeshData,
    pub level_data: LevelData,
    pub dimensions: Vec<String>,
    pub storage: VoxelStorage,
    pub profile: ExecutionProfile,
    pub dynamic_entity_atlases: Option<HashMap<u16, Vec<u8>>>,
    pub dynamic_entity_slots: Option<HashMap<String, (u16, u16)>>,
}

/// Loads a bounded 3D region from a Minecraft Anvil save, validates asset completeness, and meshes it.
pub fn load_and_mesh_save(req: SaveMeshRequest<'_>) -> Result<SaveMeshResult, MtkError> {
    let mut profiler = ExecutionProfiler::start();

    let (level_data, dimensions) =
        profiler.measure("read_level_metadata", "io", |_| -> Result<_, MtkError> {
            let ld = SaveLoader::read_level_data(req.world_dir)?;
            let dims = SaveLoader::discover_dimensions(req.world_dir);
            Ok((ld, dims))
        })?;

    let cache_reader = req
        .cache_package_path
        .and_then(|pkg_path| AssetCacheReader::open(pkg_path).ok());
    let target_data_version = cache_reader
        .as_ref()
        .and_then(|r| r.manifest().ok())
        .and_then(|m| m.base_world_version)
        .map(|v| v as i32);

    let mut storage = VoxelStorage::new();
    let progress_ref = req.progress;
    let _loaded_sections =
        profiler.measure("load_region_chunks", "io", |_| -> Result<_, MtkError> {
            let count = SaveLoader::load_box_into_storage_with_progress(
                req.world_dir,
                req.dimension,
                req.min_coord,
                req.max_coord,
                &mut storage,
                target_data_version,
                progress_ref,
            )?;
            Ok(count)
        })?;

    let model_db = req.model_db.ok_or_else(|| {
        MtkError::Validation(
            "Active asset cache (model_db) is strictly required to mesh Minecraft save geometry"
                .to_string(),
        )
    })?;
    let atlas_map = req
        .config
        .as_ref()
        .and_then(|c| c.atlas_address_map.as_ref())
        .ok_or_else(|| {
            MtkError::Validation(
                "Active asset cache (atlas) is strictly required to mesh Minecraft save geometry"
                    .to_string(),
            )
        })?;

    if !req.force {
        let unknown = storage.scan_unknown_blocks(Some(model_db.as_ref()), Some(atlas_map), None);
        if !unknown.is_empty() {
            return Err(MtkError::Validation(format!(
                "Found {} unknown block(s) without models or textures: {}. To proceed with fallback cubes, set force=True.",
                unknown.len(),
                unknown.join(", ")
            )));
        }
    }

    let mut world = VoxelWorld::from_storage(storage, req.config, req.culler, Some(model_db));
    world.num_threads = req.num_threads;
    if let Some(textures) = req.block_entity_textures {
        world.set_block_entity_textures(Some(textures));
    }
    if let Some(dir) = req.skin_cache_dir {
        world.set_skin_cache_dir(Some(dir));
    }
    if let Some(ref reader) = cache_reader {
        if let Ok(baker) = reader.load_banner_baker() {
            world.set_banner_baker(baker);
        }
        if world.config.painting_variants.is_none() {
            if let Ok(Some(variants)) = reader.load_painting_variants() {
                world.config.painting_variants = Some(Arc::new(variants));
            }
        }
    }

    let (mesh, dynamic_entity_atlases, dynamic_entity_slots) =
        profiler.measure("mesh_voxel_world", "mesh", |p| -> Result<_, MtkError> {
            world.ensure_dynamic_entities_resolved_sync_with_progress(progress_ref);
            world.rebuild_all_with_progress(progress_ref)?;
            let mesh = world.take_world_mesh().unwrap_or_default();
            let (dyn_atlases, dyn_slots) = world.dynamic_entity_atlases_if_used();
            if let Some(wp) = world.last_profile.clone() {
                p.attach_sub_profile(wp, Some("mesh"));
            }
            Ok((mesh, dyn_atlases, dyn_slots))
        })?;

    let storage = world.storage;
    let profile = profiler.finish();

    Ok(SaveMeshResult {
        mesh,
        level_data,
        dimensions,
        storage,
        profile,
        dynamic_entity_atlases,
        dynamic_entity_slots,
    })
}
