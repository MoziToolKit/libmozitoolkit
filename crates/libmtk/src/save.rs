//! End-to-end Minecraft Java save loading, validation, and meshing pipeline.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::IVec3;
use mtk_core::{ExecutionProfile, ExecutionProfiler, MeshData, ProgressCallback};
use mtk_cull::FaceCuller;
use mtk_model::BakedModelDatabase;
use mtk_save::{LevelData, SaveBoxStreamLoader, SaveLoader};
use mtk_voxel::{
    BlockEntityTextureProvider, MesherConfig, RegionChunkEvictor, RegionStreamTask,
    TextureResolveMode, VoxelWorld,
};
use mtk_voxel_storage::{VoxelStorage, VoxelWriter};

use crate::MtkError;
use mtk_package::AssetCacheReader;

/// Request parameters for [`load_and_mesh_save`] and [`start_save_region_stream`].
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
    /// Optional prior unified selection source hash (`rc == 0`). When matched, `load_and_mesh_save`
    /// skips chunk decompression and meshing and returns `skipped: true`.
    pub expected_content_hash: Option<u64>,
    /// Optional prior per-region source hashes `(rx, rz) -> hash` (`rc >= 1`). Matching regions
    /// are skipped without `.mca` decompression, meshing, or point-cloud extraction.
    pub existing_region_hashes: Option<HashMap<(i32, i32), u64>>,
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
    pub resolved_origin_anchor: [f32; 3],
    /// Deterministic 64-bit source + meshing content fingerprint for the entire selection.
    pub content_hash: u64,
    /// `true` when `expected_content_hash` matched `content_hash` and meshing was skipped.
    pub skipped: bool,
}

/// Handle returned by [`start_save_region_stream`] for progressive, rolling-context save import.
pub struct SaveRegionStream {
    pub level_data: LevelData,
    pub dimensions: Vec<String>,
    pub selection_bounds: [i32; 6],
    pub resolved_origin_anchor: [f32; 3],
    pub task: RegionStreamTask,
    /// Regions whose source + meshing fingerprint matched `existing_region_hashes` and were skipped.
    pub skipped_regions: Vec<(i32, i32)>,
    /// Complete `(rx, rz) -> 64-bit fingerprint` map for all regions intersecting the selection.
    pub region_hashes: HashMap<(i32, i32), u64>,
}

fn require_save_assets(
    model_db: Option<Arc<BakedModelDatabase>>,
    config: Option<&MesherConfig>,
) -> Result<(Arc<BakedModelDatabase>, Arc<mtk_texture::AtlasAddressMap>), MtkError> {
    let model_db = model_db.ok_or_else(|| {
        MtkError::Validation(
            "Active asset cache (model_db) is strictly required to mesh Minecraft save geometry"
                .to_string(),
        )
    })?;
    let atlas_map = config
        .and_then(|c| c.atlas_address_map.clone())
        .ok_or_else(|| {
            MtkError::Validation(
                "Active asset cache (atlas) is strictly required to mesh Minecraft save geometry"
                    .to_string(),
            )
        })?;
    Ok((model_db, atlas_map))
}

fn configure_save_world(
    world: &mut VoxelWorld,
    num_threads: Option<usize>,
    block_entity_textures: Option<Box<dyn BlockEntityTextureProvider>>,
    skin_cache_dir: Option<PathBuf>,
    cache_reader: Option<&AssetCacheReader>,
) {
    world.num_threads = num_threads;
    if let Some(textures) = block_entity_textures {
        world.set_block_entity_textures(Some(textures));
    }
    if let Some(dir) = skin_cache_dir {
        world.set_skin_cache_dir(Some(dir));
    }
    if let Some(reader) = cache_reader {
        if let Ok(baker) = reader.load_banner_baker() {
            world.set_banner_baker(baker);
        }
        if world.config.painting_variants.is_none() {
            if let Ok(Some(variants)) = reader.load_painting_variants() {
                world.config.painting_variants = Some(Arc::new(variants));
            }
        }
    }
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
    let manifest_opt = cache_reader.as_ref().and_then(|r| r.manifest().ok());
    let target_data_version = manifest_opt
        .as_ref()
        .and_then(|m| m.base_world_version)
        .map(|v| v as i32);
    let asset_fp = manifest_opt.as_ref().map(|m| m.fingerprint.clone());

    let (model_db, atlas_map) = require_save_assets(req.model_db, req.config.as_ref())?;

    // Compute zero-decompression selection fingerprint up front so unchanged unified refreshes
    // can skip `.mca` decompression, NBT decoding, and full meshing altogether.
    let (content_hash, resolved_origin_anchor) =
        profiler.measure("fingerprint_selection", "io", |_| -> Result<_, MtkError> {
            let mut fp_loader = SaveBoxStreamLoader::open(
                req.world_dir,
                req.dimension,
                req.min_coord,
                req.max_coord,
                target_data_version,
            )?;
            let (min_x, min_y, min_z, size_x, size_y, size_z) = fp_loader.selection_bounds();
            let mut fp_cfg = req.config.clone().unwrap_or_default();
            fp_cfg.selection_bounds = Some(([min_x, min_y, min_z], [size_x, size_y, size_z]));
            let resolved_anchor = fp_cfg.resolved_anchor();
            let meshing_fp = fp_cfg.meshing_fingerprint(asset_fp.as_deref(), 0);
            let hash = fp_loader.selection_source_fingerprint(meshing_fp)?;
            Ok((hash, resolved_anchor))
        })?;

    if req.expected_content_hash == Some(content_hash) {
        let profile = profiler.finish();
        return Ok(SaveMeshResult {
            mesh: MeshData::new(),
            level_data,
            dimensions,
            storage: VoxelStorage::new(),
            profile,
            dynamic_entity_atlases: None,
            dynamic_entity_slots: None,
            resolved_origin_anchor,
            content_hash,
            skipped: true,
        });
    }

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

    if !req.force {
        let unknown = mtk_voxel::scan_unknown_blocks_in_storage(
            &storage,
            Some(model_db.as_ref()),
            Some(&atlas_map),
            None,
        );
        if !unknown.is_empty() {
            return Err(MtkError::Validation(format!(
                "Found {} unknown block(s) without models or textures: {}. To proceed with fallback cubes, set force=True.",
                unknown.len(),
                unknown.join(", ")
            )));
        }
    }

    let mut world = VoxelWorld::from_storage(storage, req.config, req.culler, Some(model_db));
    configure_save_world(
        &mut world,
        req.num_threads,
        req.block_entity_textures,
        req.skin_cache_dir,
        cache_reader.as_ref(),
    );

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

    let resolved_origin_anchor = world.resolved_origin_anchor();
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
        resolved_origin_anchor,
        content_hash,
        skipped: false,
    })
}

/// Streams a bounded 3D region from a Minecraft Anvil save using a **rolling chunk context**.
///
/// Instead of loading every chunk in `[min_coord, max_coord]` into `VoxelStorage`, caching all
/// `PaddedVoxelArray`s / `section_mesh_cache`, and assembling a monolithic `world_mesh`, this
/// worker decodes `.mca` chunks on demand in small rolling region batches, extracts region meshes
/// and companion point clouds through a bounded backpressure channel, and immediately evicts
/// chunk columns whose 1-chunk culling/biome halo has completed.
pub fn start_save_region_stream(
    req: SaveMeshRequest<'_>,
    region_chunks: i32,
    center_chunk: Option<(i32, i32)>,
    include_point_cloud: bool,
    buffer_capacity: usize,
) -> Result<SaveRegionStream, MtkError> {
    if region_chunks < 1 {
        return Err(MtkError::Voxel(
            mtk_voxel_storage::VoxelError::InvalidRegionSize(region_chunks),
        ));
    }

    let level_data = SaveLoader::read_level_data(req.world_dir)?;
    let dimensions = SaveLoader::discover_dimensions(req.world_dir);

    let cache_reader = req
        .cache_package_path
        .and_then(|pkg_path| AssetCacheReader::open(pkg_path).ok());
    let manifest_opt = cache_reader.as_ref().and_then(|r| r.manifest().ok());
    let target_data_version = manifest_opt
        .as_ref()
        .and_then(|m| m.base_world_version)
        .map(|v| v as i32);
    let asset_fp = manifest_opt.as_ref().map(|m| m.fingerprint.clone());

    let (model_db, atlas_map) = require_save_assets(req.model_db, req.config.as_ref())?;

    let mut loader = SaveBoxStreamLoader::open(
        req.world_dir,
        req.dimension,
        req.min_coord,
        req.max_coord,
        target_data_version,
    )?;

    let (min_x, min_y, min_z, size_x, size_y, size_z) = loader.selection_bounds();
    let (min_cx, max_cx, min_cz, max_cz) = loader.chunk_range();
    let (min_rx, max_rx, min_rz, max_rz) = loader.region_range(region_chunks);

    let mut region_coords: Vec<(i32, i32)> = Vec::new();
    for rz in min_rz..=max_rz {
        for rx in min_rx..=max_rx {
            region_coords.push((rx, rz));
        }
    }
    if let Some((cx, cz)) = center_chunk {
        let center_rx = cx.div_euclid(region_chunks) as i64;
        let center_rz = cz.div_euclid(region_chunks) as i64;
        region_coords.sort_unstable_by_key(|&(rx, rz)| {
            let dx = rx as i64 - center_rx;
            let dz = rz as i64 - center_rz;
            (dx * dx + dz * dz, rx, rz)
        });
    }

    let mut storage = VoxelStorage::new();
    storage.set_bounds(min_x, min_y, min_z, size_x, size_y, size_z);

    let mut world =
        VoxelWorld::from_storage(storage, req.config, req.culler, Some(model_db.clone()));
    configure_save_world(
        &mut world,
        req.num_threads,
        req.block_entity_textures,
        req.skin_cache_dir,
        cache_reader.as_ref(),
    );
    world.set_bounds(min_x, min_y, min_z, size_x, size_y, size_z);
    let resolved_origin_anchor = world.resolved_origin_anchor();

    // Pre-compute zero-decompression per-region source fingerprints and skip regions whose
    // hash matches the host's existing region objects.
    let meshing_fp = world
        .config
        .meshing_fingerprint(asset_fp.as_deref(), region_chunks);
    let existing_hashes = req.existing_region_hashes.as_ref();
    let mut region_hashes: HashMap<(i32, i32), u64> = HashMap::with_capacity(region_coords.len());
    let mut skipped_regions: Vec<(i32, i32)> = Vec::new();
    let mut regions_to_build: Vec<(i32, i32)> = Vec::with_capacity(region_coords.len());
    for &(rx, rz) in &region_coords {
        let fp = loader.region_source_fingerprint(rx, rz, region_chunks, meshing_fp)?;
        region_hashes.insert((rx, rz), fp);
        if existing_hashes.and_then(|m| m.get(&(rx, rz))).copied() == Some(fp) {
            skipped_regions.push((rx, rz));
        } else {
            regions_to_build.push((rx, rz));
        }
    }

    let force = req.force;
    let total_regions = regions_to_build.len();

    let task = RegionStreamTask::spawn(
        total_regions,
        buffer_capacity,
        "mtk-save-rolling-stream",
        move |ctrl| {
            let mut loader = loader;
            let mut evictor = RegionChunkEvictor::new_for_regions(
                &regions_to_build,
                region_chunks,
                Some((min_cx, max_cx, min_cz, max_cz)),
            );
            let mut loaded_chunks: HashSet<(i32, i32)> = HashSet::new();
            let mut non_empty_by_chunk: HashMap<(i32, i32), Vec<IVec3>> = HashMap::new();

            let regions_per_batch = if region_chunks == 1 {
                4
            } else if region_chunks == 2 {
                2
            } else {
                1
            };

            let max_x = min_x + size_x - 1;
            let max_z = min_z + size_z - 1;

            for batch in regions_to_build.chunks(regions_per_batch) {
                if ctrl.is_cancelled() {
                    break;
                }

                // 1. Determine chunk columns needed for this batch + its 1-chunk halo.
                let mut missing_chunks: Vec<(i32, i32)> = Vec::new();
                let mut missing_seen: HashSet<(i32, i32)> = HashSet::new();
                for &(rx, rz) in batch {
                    let cx0 = (rx * region_chunks - 1).max(min_cx);
                    let cx1 = ((rx + 1) * region_chunks).min(max_cx);
                    let cz0 = (rz * region_chunks - 1).max(min_cz);
                    let cz1 = ((rz + 1) * region_chunks).min(max_cz);
                    for cx in cx0..=cx1 {
                        for cz in cz0..=cz1 {
                            if !loaded_chunks.contains(&(cx, cz)) && missing_seen.insert((cx, cz)) {
                                missing_chunks.push((cx, cz));
                            }
                        }
                    }
                }

                // 2. Load only missing chunks from `.mca` files.
                if !missing_chunks.is_empty() {
                    let window = match loader.load_chunks(&missing_chunks) {
                        Ok(w) => w,
                        Err(err) => {
                            ctrl.set_error(err.to_string());
                            break;
                        }
                    };
                    for &c in &missing_chunks {
                        loaded_chunks.insert(c);
                    }

                    if !force {
                        let unknown = mtk_voxel::scan_unknown_blocks_in_sections(
                            window.sections.iter().map(|(_, s)| s),
                            Some(model_db.as_ref()),
                            Some(&atlas_map),
                            None,
                        );
                        if !unknown.is_empty() {
                            ctrl.set_error(format!(
                                "Found {} unknown block(s) without models or textures: {}. To proceed with fallback cubes, set force=True.",
                                unknown.len(),
                                unknown.join(", ")
                            ));
                            break;
                        }
                    }

                    // Derive per-chunk surface `biome_column_map` entries matching
                    // `finalize_biome_metadata()` so air sections / clamped borders stay identical,
                    // while `evictor` removes these entries as soon as the chunk leaves the window.
                    let mut highest_biome_sec: HashMap<(i32, i32), (i32, usize)> = HashMap::new();
                    for (idx, (coord, sec)) in window.sections.iter().enumerate() {
                        if sec.biomes.as_ref().is_some_and(|b| !b.palette.is_empty()) {
                            let c_key = (coord.x, coord.z);
                            match highest_biome_sec.get(&c_key) {
                                Some(&(best_y, _)) if best_y >= coord.y => {}
                                _ => {
                                    highest_biome_sec.insert(c_key, (coord.y, idx));
                                }
                            }
                        }
                    }
                    for ((cx, cz), (_, sec_idx)) in highest_biome_sec {
                        if let Some(ref biomes) = window.sections[sec_idx].1.biomes {
                            let base_x = cx * 16;
                            let base_z = cz * 16;
                            for qx in 0..4usize {
                                let x0 = base_x + (qx as i32) * 4;
                                for qz in 0..4usize {
                                    let z0 = base_z + (qz as i32) * 4;
                                    let Some(biome) = biomes.get_quart_biome(qx, 3, qz) else {
                                        continue;
                                    };
                                    for wx in x0.max(min_x)..=(x0 + 3).min(max_x) {
                                        for wz in z0.max(min_z)..=(z0 + 3).min(max_z) {
                                            world
                                                .storage
                                                .biome_column_map
                                                .insert([wx, wz], biome.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }

                    let mut added_coords = Vec::with_capacity(window.sections.len());
                    for (coord, section) in window.sections {
                        let non_empty = !section.is_empty();
                        world
                            .storage
                            .set_section(coord.x, coord.y, coord.z, section);
                        added_coords.push(coord);
                        if non_empty {
                            non_empty_by_chunk
                                .entry((coord.x, coord.z))
                                .or_default()
                                .push(coord);
                        }
                    }
                    evictor.track_sections(added_coords);

                    for se in window.static_entities {
                        let sec_coord = IVec3::new(
                            se.block_pos[0].div_euclid(16),
                            se.block_pos[1].div_euclid(16),
                            se.block_pos[2].div_euclid(16),
                        );
                        let is_new = !world.storage.sections.contains_key(&sec_coord);
                        let was_empty = world
                            .storage
                            .sections
                            .get(&sec_coord)
                            .is_none_or(|s| s.is_empty());
                        world.storage.add_static_entity(se);
                        if is_new {
                            evictor.track_sections([sec_coord]);
                        }
                        if was_empty {
                            non_empty_by_chunk
                                .entry((sec_coord.x, sec_coord.z))
                                .or_default()
                                .push(sec_coord);
                        }
                    }

                    for (map_id, rgba8) in window.filled_maps {
                        world.storage.set_filled_map(map_id, rgba8);
                    }
                }

                // 3. Collect non-empty sections owned by this batch's regions.
                let mut batch_region_sections: HashMap<(i32, i32), Vec<IVec3>> =
                    HashMap::with_capacity(batch.len());
                let mut batch_sec_coords: Vec<IVec3> = Vec::new();
                for &(rx, rz) in batch {
                    let cx0 = (rx * region_chunks).max(min_cx);
                    let cx1 = ((rx + 1) * region_chunks - 1).min(max_cx);
                    let cz0 = (rz * region_chunks).max(min_cz);
                    let cz1 = ((rz + 1) * region_chunks - 1).min(max_cz);
                    let mut secs = Vec::new();
                    for cx in cx0..=cx1 {
                        for cz in cz0..=cz1 {
                            if let Some(chunk_secs) = non_empty_by_chunk.get(&(cx, cz)) {
                                secs.extend_from_slice(chunk_secs);
                            }
                        }
                    }
                    secs.sort_unstable_by_key(|c| (c.x, c.y, c.z));
                    batch_sec_coords.extend_from_slice(&secs);
                    batch_region_sections.insert((rx, rz), secs);
                }

                // 4. Resolve dynamic entity textures (skulls, banners) for sections in this batch.
                if !batch_sec_coords.is_empty() {
                    world.prepare_block_entity_textures(
                        Some(&batch_sec_coords),
                        TextureResolveMode::Blocking,
                        None,
                    );
                }

                // 5. Mesh, assemble, extract point clouds, and immediately evict finished halo chunks.
                let items = match world.mesh_and_assemble_rolling_batch(
                    batch,
                    &batch_region_sections,
                    include_point_cloud,
                    Some(&mut evictor),
                ) {
                    Ok(items) => items,
                    Err(err) => {
                        ctrl.set_error(err.to_string());
                        break;
                    }
                };

                // Prune `non_empty_by_chunk` entries for chunks evicted from `world.storage`.
                non_empty_by_chunk.retain(|_, coords| {
                    coords
                        .first()
                        .is_some_and(|c| world.storage.sections.contains_key(c))
                });

                for item in items {
                    if !ctrl.send(item) {
                        return;
                    }
                }
            }
        },
    )?;

    Ok(SaveRegionStream {
        level_data,
        dimensions,
        selection_bounds: [min_x, min_y, min_z, size_x, size_y, size_z],
        resolved_origin_anchor,
        task,
        skipped_regions,
        region_hashes,
    })
}
