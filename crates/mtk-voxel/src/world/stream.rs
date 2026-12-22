//! # Bounded-Backpressure Rolling Region Streamer
//!
//! Streams assembled `(rx, rz)` region meshes (and optional companion point clouds) from a
//! background worker thread through a bounded `std::sync::mpsc::sync_channel`.
//!
//! Supports both pre-cached `section_mesh_cache` streaming (in `O(S)` pre-bucketed passes) and
//! **rolling windowed meshing** where only a small active batch of sections is padded, meshed,
//! and assembled at any instant — optionally evicting out-of-halo `SectionStorage` chunks once
//! every surrounding region within their 1-chunk culling/biome halo has been processed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use glam::IVec3;
use mtk_core::{MeshData, ProgressCallback, ProgressThrottler};
use mtk_cull::FaceCuller;
use mtk_model::BakedModelDatabase;

use crate::mesher::SectionMesher;
use crate::padded::PaddedVoxelArray;
use crate::types::MesherConfig;
use mtk_voxel_storage::VoxelError;
use mtk_voxel_storage::{VoxelPointCloud, VoxelStorage};

use super::assembly::assemble_section_meshes;
use super::region::{
    bucket_sections_by_region, order_region_coords, region_coord_for_section,
    validate_region_chunks,
};
use super::VoxelWorld;

/// Target number of non-empty sections per rolling Rayon meshing batch.
/// Keeps Rayon worker cores saturated while capping peak `PaddedVoxelArray` and
/// temporary section `MeshData` memory to a small sliding window.
pub(crate) const ROLLING_BATCH_TARGET_SECTIONS: usize = 64;
const ROLLING_BATCH_MAX_REGIONS: usize = 8;

/// Single streamed region payload produced by [`RegionStreamTask`].
#[derive(Debug, Clone)]
pub struct RegionStreamItem {
    /// Macro-chunk region coordinate `(rx, rz)`.
    pub coord: (i32, i32),
    /// Assembled region surface mesh, or `None` if the region has no visible faces.
    pub mesh: Option<MeshData>,
    /// Optional companion unculled voxel point cloud for this region.
    pub point_cloud: Option<VoxelPointCloud>,
    /// Optional dynamic entity atlases (`chunk_id -> RGBA8`) when the region references dynamic chunks.
    pub dynamic_entity_atlases: Option<Arc<HashMap<u16, Vec<u8>>>>,
    /// Optional dynamic entity slot map (`key -> (chunk_id, slot_idx)`).
    pub dynamic_entity_slots: Option<Arc<HashMap<String, (u16, u16)>>>,
}

/// Control handles passed to a background worker driving a [`RegionStreamTask`].
pub struct RegionStreamControl {
    pub cancel_flag: Arc<AtomicBool>,
    pub worker_done: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
    pub tx: SyncSender<RegionStreamItem>,
}

impl RegionStreamControl {
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Relaxed)
    }

    pub fn set_error(&self, msg: impl Into<String>) {
        let mut guard = self.error.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(msg.into());
    }

    pub fn send(&self, item: RegionStreamItem) -> bool {
        self.tx.send(item).is_ok()
    }
}

struct WorkerDoneGuard(Arc<AtomicBool>);

impl Drop for WorkerDoneGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Handle to a background region-streaming worker with bounded channel backpressure.
pub struct RegionStreamTask {
    receiver: Mutex<Option<Receiver<RegionStreamItem>>>,
    cancel_flag: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
    total: usize,
    popped: AtomicUsize,
    error: Arc<Mutex<Option<String>>>,
    _worker: Option<JoinHandle<()>>,
}

impl RegionStreamTask {
    /// Spawns a custom background worker thread backed by a bounded `sync_channel`.
    pub fn spawn<F>(
        total: usize,
        buffer_capacity: usize,
        thread_name: &str,
        worker: F,
    ) -> Result<Self, VoxelError>
    where
        F: FnOnce(RegionStreamControl) + Send + 'static,
    {
        let cap = buffer_capacity.clamp(1, 16);
        let (tx, rx) = sync_channel::<RegionStreamItem>(cap);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let worker_done = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));

        if total == 0 {
            worker_done.store(true, Ordering::Release);
            return Ok(Self {
                receiver: Mutex::new(Some(rx)),
                cancel_flag,
                worker_done,
                total: 0,
                popped: AtomicUsize::new(0),
                error,
                _worker: None,
            });
        }

        let control = RegionStreamControl {
            cancel_flag: Arc::clone(&cancel_flag),
            worker_done: Arc::clone(&worker_done),
            error: Arc::clone(&error),
            tx,
        };

        let handle = std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                let _done_guard = WorkerDoneGuard(Arc::clone(&control.worker_done));
                worker(control);
            })
            .map_err(|e| VoxelError::ThreadPoolError(e.to_string()))?;

        Ok(Self {
            receiver: Mutex::new(Some(rx)),
            cancel_flag,
            worker_done,
            total,
            popped: AtomicUsize::new(0),
            error,
            _worker: Some(handle),
        })
    }

    /// Non-blocking pop of the next ready region item.
    ///
    /// Returns `None` if no region is ready yet or the stream has finished.
    pub fn try_next(&self) -> Option<RegionStreamItem> {
        let rx_guard = self.receiver.lock().unwrap_or_else(|e| e.into_inner());
        let rx = rx_guard.as_ref()?;
        match rx.try_recv() {
            Ok(item) => {
                self.popped.fetch_add(1, Ordering::Relaxed);
                Some(item)
            }
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Returns `true` when the background worker has exited and all buffered items have been popped
    /// (or the task was cancelled).
    pub fn is_finished(&self) -> bool {
        if self.cancel_flag.load(Ordering::Relaxed) {
            return true;
        }
        if !self.worker_done.load(Ordering::Acquire) {
            return false;
        }
        self.popped.load(Ordering::Relaxed) >= self.total
            || self
                .error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
    }

    /// Total number of regions scheduled in this stream.
    pub fn total_regions(&self) -> usize {
        self.total
    }

    /// Number of region items already popped by the consumer.
    pub fn completed_regions(&self) -> usize {
        self.popped.load(Ordering::Relaxed)
    }

    /// Requests cooperative cancellation of the background worker and immediately drops the
    /// channel receiver so a backpressure-blocked worker unblocks and exits promptly.
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
        let mut rx_guard = self.receiver.lock().unwrap_or_else(|e| e.into_inner());
        *rx_guard = None;
    }

    /// Returns `true` if cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Relaxed)
    }

    /// Returns the worker error message, if any.
    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Synchronously drains all remaining regions up to `timeout_ms`, returning `(items, timed_out)`.
    pub fn drain_all(&self, timeout_ms: u64) -> (Vec<RegionStreamItem>, bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        let mut collected = Vec::new();
        let mut did_timeout = false;
        while !self.is_finished() {
            if std::time::Instant::now() >= deadline {
                did_timeout = true;
                self.cancel();
                break;
            }
            if let Some(item) = self.try_next() {
                collected.push(item);
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        if !did_timeout {
            while let Some(item) = self.try_next() {
                collected.push(item);
            }
        }
        (collected, did_timeout)
    }
}

impl Drop for RegionStreamTask {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Immediately evicts all sections belonging to chunk column `(cx, cz)` from `storage`,
/// along with any cached `biome_column_map` entries inside that chunk column.
pub fn evict_chunk_from_storage(
    storage: &mut VoxelStorage,
    cx: i32,
    cz: i32,
    section_coords: &[IVec3],
) -> usize {
    let mut removed = 0usize;
    for coord in section_coords {
        if storage.sections.remove(coord).is_some() {
            removed += 1;
        }
        storage.dirty_sections.remove(coord);
    }
    if !storage.biome_column_map.is_empty() {
        let base_x = cx << 4;
        let base_z = cz << 4;
        for dx in 0..16 {
            for dz in 0..16 {
                storage.biome_column_map.remove(&[base_x + dx, base_z + dz]);
            }
        }
    }
    removed
}

/// Reference-counted rolling halo tracker for evicting `SectionStorage` chunk columns once
/// every active `(rx, rz)` region within their 1-chunk culling/biome halo has finished reading them.
pub struct RegionChunkEvictor {
    region_chunks: i32,
    clamp_bounds: Option<(i32, i32, i32, i32)>,
    dependents: HashMap<(i32, i32), usize>,
    chunk_sections: HashMap<(i32, i32), Vec<IVec3>>,
}

impl RegionChunkEvictor {
    /// Builds a dependency table over all `(rx, rz)` regions scheduled in a rolling stream.
    ///
    /// If `clamp_bounds` is `Some((min_cx, max_cx, min_cz, max_cz))`, halo tracking is restricted
    /// to chunk coordinates inside that rectangle.
    pub fn new_for_regions(
        coords: &[(i32, i32)],
        region_chunks: i32,
        clamp_bounds: Option<(i32, i32, i32, i32)>,
    ) -> Self {
        let mut dependents: HashMap<(i32, i32), usize> = HashMap::new();
        for &(rx, rz) in coords {
            let (x0, x1, z0, z1) = Self::region_halo_range(rx, rz, region_chunks, clamp_bounds);
            for cx in x0..=x1 {
                for cz in z0..=z1 {
                    *dependents.entry((cx, cz)).or_insert(0) += 1;
                }
            }
        }
        Self {
            region_chunks,
            clamp_bounds,
            dependents,
            chunk_sections: HashMap::new(),
        }
    }

    #[inline]
    fn region_halo_range(
        rx: i32,
        rz: i32,
        region_chunks: i32,
        clamp_bounds: Option<(i32, i32, i32, i32)>,
    ) -> (i32, i32, i32, i32) {
        let mut x0 = rx * region_chunks - 1;
        let mut x1 = (rx + 1) * region_chunks;
        let mut z0 = rz * region_chunks - 1;
        let mut z1 = (rz + 1) * region_chunks;
        if let Some((min_cx, max_cx, min_cz, max_cz)) = clamp_bounds {
            x0 = x0.max(min_cx);
            x1 = x1.min(max_cx);
            z0 = z0.max(min_cz);
            z1 = z1.min(max_cz);
        }
        (x0, x1, z0, z1)
    }

    /// Registers loaded section coordinates so chunk eviction removes them in `O(sections_in_chunk)`.
    pub fn track_sections(&mut self, coords: impl IntoIterator<Item = IVec3>) {
        for coord in coords {
            self.chunk_sections
                .entry((coord.x, coord.z))
                .or_default()
                .push(coord);
        }
    }

    /// Marks region `(rx, rz)` as having finished all storage reads (`PaddedVoxelArray` +
    /// `VoxelPointCloud`) and evicts any chunk columns whose remaining dependent count reaches 0.
    pub fn release_region(&mut self, rx: i32, rz: i32, storage: &mut VoxelStorage) -> usize {
        let (x0, x1, z0, z1) =
            Self::region_halo_range(rx, rz, self.region_chunks, self.clamp_bounds);
        let mut evicted_sections = 0usize;
        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let key = (cx, cz);
                let mut should_evict = false;
                if let Some(cnt) = self.dependents.get_mut(&key) {
                    if *cnt <= 1 {
                        should_evict = true;
                    } else {
                        *cnt -= 1;
                    }
                }
                if should_evict {
                    self.dependents.remove(&key);
                    if let Some(secs) = self.chunk_sections.remove(&key) {
                        evicted_sections += evict_chunk_from_storage(storage, cx, cz, &secs);
                    }
                }
            }
        }
        evicted_sections
    }

    /// Number of chunk columns currently tracked with `dependents > 0`.
    pub fn active_chunk_count(&self) -> usize {
        self.dependents.len()
    }
}

/// Groups ordered `(rx, rz)` region coordinates into rolling batches whose section count stays
/// bounded near [`ROLLING_BATCH_TARGET_SECTIONS`].
pub(crate) fn plan_rolling_region_batches(
    coords: &[(i32, i32)],
    region_sections: &HashMap<(i32, i32), Vec<IVec3>>,
) -> Vec<Vec<(i32, i32)>> {
    let mut batches: Vec<Vec<(i32, i32)>> = Vec::new();
    let mut cur_batch: Vec<(i32, i32)> = Vec::new();
    let mut cur_sections = 0usize;

    for &(rx, rz) in coords {
        let sec_count = region_sections.get(&(rx, rz)).map_or(0, Vec::len);
        if !cur_batch.is_empty()
            && (cur_sections + sec_count > ROLLING_BATCH_TARGET_SECTIONS
                || cur_batch.len() >= ROLLING_BATCH_MAX_REGIONS)
        {
            batches.push(std::mem::take(&mut cur_batch));
            cur_sections = 0;
        }
        cur_batch.push((rx, rz));
        cur_sections += sec_count;
        if cur_sections >= ROLLING_BATCH_TARGET_SECTIONS {
            batches.push(std::mem::take(&mut cur_batch));
            cur_sections = 0;
        }
    }
    if !cur_batch.is_empty() {
        batches.push(cur_batch);
    }
    batches
}

fn extract_padded_batch(
    storage: &VoxelStorage,
    coords: &[IVec3],
    num_threads: Option<usize>,
) -> Result<Vec<PaddedVoxelArray>, VoxelError> {
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        mtk_core::threading::execute_parallel(num_threads, || {
            coords
                .par_iter()
                .map(|&coord| crate::padded::get_section_padded_array(storage, coord))
                .collect()
        })
        .map_err(VoxelError::ThreadPoolError)
    }

    #[cfg(not(feature = "parallel"))]
    {
        let _ = num_threads;
        Ok(coords
            .iter()
            .map(|&coord| crate::padded::get_section_padded_array(storage, coord))
            .collect())
    }
}

#[allow(clippy::too_many_arguments)]
fn mesh_and_assemble_batch(
    storage: &VoxelStorage,
    batch_coords: &[(i32, i32)],
    region_sections: &HashMap<(i32, i32), Vec<IVec3>>,
    culler: &FaceCuller,
    model_db: Option<&BakedModelDatabase>,
    config: &MesherConfig,
    num_threads: Option<usize>,
    include_point_cloud: bool,
) -> Result<
    (
        Vec<((i32, i32), Option<MeshData>, Option<VoxelPointCloud>)>,
        usize,
    ),
    VoxelError,
> {
    let mut batch_sec_coords: Vec<IVec3> = Vec::new();
    for coord in batch_coords {
        if let Some(secs) = region_sections.get(coord) {
            batch_sec_coords.extend_from_slice(secs);
        }
    }
    let processed_sections = batch_sec_coords.len();

    let padded = if batch_sec_coords.is_empty() {
        Vec::new()
    } else {
        extract_padded_batch(storage, &batch_sec_coords, num_threads)?
    };

    let point_clouds: Vec<Option<VoxelPointCloud>> = if include_point_cloud {
        batch_coords
            .iter()
            .map(|coord| {
                region_sections.get(coord).map(|secs| {
                    VoxelPointCloud::extract_sections_from_storage(
                        storage,
                        &config.to_transform(),
                        secs,
                    )
                })
            })
            .collect()
    } else {
        vec![None; batch_coords.len()]
    };

    let model_lookup = |state: &str| VoxelWorld::model_source_for_state(model_db, state);
    let meshed_sections = if padded.is_empty() {
        Vec::new()
    } else {
        SectionMesher::mesh_sections_parallel_with_source_and_progress(
            &padded,
            culler,
            model_lookup,
            config,
            num_threads,
            None,
        )?
    };
    drop(padded);

    let mut sec_meshes: HashMap<IVec3, MeshData> = HashMap::with_capacity(meshed_sections.len());
    for (sec_coord, mesh) in meshed_sections {
        if !mesh.is_empty() {
            sec_meshes.insert(sec_coord, mesh);
        }
    }

    let mut out = Vec::with_capacity(batch_coords.len());
    for (idx, &r_coord) in batch_coords.iter().enumerate() {
        let mesh = region_sections.get(&r_coord).and_then(|secs| {
            let refs: Vec<&MeshData> = secs.iter().filter_map(|c| sec_meshes.get(c)).collect();
            assemble_section_meshes(&refs, config)
        });
        out.push((r_coord, mesh, point_clouds[idx].clone()));
    }
    drop(sec_meshes);

    Ok((out, processed_sections))
}

impl VoxelWorld {
    /// Streams all active `(rx, rz)` regions in small rolling batches without retaining
    /// `section_mesh_cache` or allocating `PaddedVoxelArray`s for the whole world at once.
    ///
    /// Intended for Live Sync baseline builds where `self.storage` remains resident for future
    /// incremental `DeltaMesher` updates while `section_mesh_cache` is omitted to cap peak RAM.
    pub fn stream_regions_rolling_batches<F>(
        &mut self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
        progress: Option<ProgressCallback>,
        mut emit: F,
    ) -> Result<usize, VoxelError>
    where
        F: FnMut(Vec<((i32, i32), Option<MeshData>)>) -> bool,
    {
        let rc = validate_region_chunks(region_chunks)?;
        let mut profiler = mtk_core::ExecutionProfiler::start();

        profiler.measure("prep", "mesh", |_| {
            self.sync_selection_bounds();
            self.ensure_dynamic_entities_resolved();
        });

        self.section_mesh_cache.clear();
        self.known_non_empty_sections.clear();
        self.world_mesh = None;
        self.used_chunk_ids.clear();

        let non_empty = self.storage.get_all_non_empty_sections();
        let total_sections = non_empty.len();
        if total_sections == 0 {
            if let Some(cb) = progress {
                cb(mtk_core::ProgressReport::new(
                    "meshing_sections",
                    0,
                    0,
                    "No sections to mesh",
                ));
            }
            self.storage.clear_dirty_sections();
            self.last_profile = Some(profiler.finish());
            return Ok(0);
        }

        let region_sections = bucket_sections_by_region(&non_empty, rc);
        let coords = order_region_coords(region_sections.keys().copied(), rc, center_chunk);
        let batches = plan_rolling_region_batches(&coords, &region_sections);

        let throttler = ProgressThrottler::new("meshing_sections", total_sections, progress)
            .with_prefix("Meshing chunk");

        let db_opt = self.model_db.as_deref();
        let culler = &self.culler;
        let config = &self.config;
        let num_threads = self.num_threads;

        for batch in batches {
            let (batch_items, processed) =
                profiler.measure_with_count("rolling_batch_mesh", "mesh", batch.len(), |_| {
                    mesh_and_assemble_batch(
                        &self.storage,
                        &batch,
                        &region_sections,
                        culler,
                        db_opt,
                        config,
                        num_threads,
                        false,
                    )
                })?;

            let mut emit_vec = Vec::with_capacity(batch_items.len());
            for (r_coord, mesh_opt, _) in batch_items {
                if mesh_opt.as_ref().is_some_and(|m| !m.is_empty()) {
                    if let Some(secs) = region_sections.get(&r_coord) {
                        self.known_non_empty_sections.extend(secs.iter().copied());
                    }
                }
                emit_vec.push((r_coord, mesh_opt));
            }
            throttler.inc_by(processed);

            if !emit(emit_vec) {
                break;
            }
        }

        self.storage.clear_dirty_sections();
        self.last_profile = Some(profiler.finish());
        Ok(total_sections)
    }

    /// Starts a bounded-backpressure background stream of `(rx, rz)` region meshes (and optional
    /// companion point clouds) ordered outward from `center_chunk`.
    ///
    /// - When `section_mesh_cache` is already populated (e.g. after `rebuild_sections_only()`),
    ///   pre-buckets the cache in a single `O(S)` pass and streams assembled regions directly.
    /// - When `section_mesh_cache` is empty, automatically runs **rolling windowed meshing**
    ///   without pre-allocating `PaddedVoxelArray` or `MeshData` for the whole world.
    pub fn start_region_stream(
        &mut self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
        include_point_cloud: bool,
        buffer_capacity: usize,
    ) -> Result<RegionStreamTask, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        if self.section_mesh_cache.is_empty() {
            self.ensure_dynamic_entities_resolved();
        }
        let non_empty = self.storage.get_all_non_empty_sections();
        let region_sections = bucket_sections_by_region(&non_empty, rc);
        let coords = order_region_coords(region_sections.keys().copied(), rc, center_chunk);
        let total = coords.len();

        let (dyn_atlases_raw, dyn_slots_raw) = self.dynamic_entity_atlases_and_slots_owned();
        let dyn_atlases = dyn_atlases_raw.map(Arc::new);
        let dyn_slots = dyn_slots_raw.map(Arc::new);

        if !self.section_mesh_cache.is_empty() {
            // Pre-cached O(S) path: pre-bucket `section_mesh_cache` once instead of O(R * S).
            let mut cached_by_region: HashMap<(i32, i32), Vec<(IVec3, Arc<MeshData>)>> =
                HashMap::new();
            for (&coord, mesh) in &self.section_mesh_cache {
                cached_by_region
                    .entry(region_coord_for_section(coord, rc))
                    .or_default()
                    .push((coord, Arc::clone(mesh)));
            }
            for list in cached_by_region.values_mut() {
                list.sort_unstable_by_key(|(c, _)| (c.x, c.y, c.z));
            }

            let config = self.config.clone();
            let storage_opt = include_point_cloud.then(|| self.storage.clone());

            return RegionStreamTask::spawn(
                total,
                buffer_capacity,
                "mtk-region-stream",
                move |ctrl| {
                    for (rx_coord, rz_coord) in coords {
                        if ctrl.is_cancelled() {
                            break;
                        }
                        let mesh =
                            cached_by_region
                                .get(&(rx_coord, rz_coord))
                                .and_then(|entries| {
                                    let refs: Vec<&MeshData> =
                                        entries.iter().map(|(_, m)| m.as_ref()).collect();
                                    assemble_section_meshes(&refs, &config)
                                });
                        let point_cloud = storage_opt.as_ref().map(|storage| {
                            let secs = region_sections
                                .get(&(rx_coord, rz_coord))
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            VoxelPointCloud::extract_sections_from_storage(
                                storage,
                                &config.to_transform(),
                                secs,
                            )
                        });
                        let has_dyn = mesh
                            .as_ref()
                            .is_some_and(MeshData::has_dynamic_entity_chunks);
                        if !ctrl.send(RegionStreamItem {
                            coord: (rx_coord, rz_coord),
                            mesh,
                            point_cloud,
                            dynamic_entity_atlases: has_dyn.then(|| dyn_atlases.clone()).flatten(),
                            dynamic_entity_slots: has_dyn.then(|| dyn_slots.clone()).flatten(),
                        }) {
                            break;
                        }
                    }
                },
            );
        }

        // Rolling windowed meshing path (section_mesh_cache was not prebuilt).
        let mut config = self.config.clone();
        if matches!(
            config.origin_anchor,
            mtk_voxel_storage::OriginAnchor::BoundsBottomCenter
        ) && config.selection_bounds.is_none()
        {
            let (min_x, min_y, min_z, sz_x, sz_y, sz_z) = self.storage.get_bounds();
            if sz_x > 0 && sz_y > 0 && sz_z > 0 {
                config.selection_bounds = Some(([min_x, min_y, min_z], [sz_x, sz_y, sz_z]));
            }
        }
        let storage = self.storage.clone();
        let culler = self.culler.clone();
        let model_db = self.model_db.clone();
        let num_threads = self.num_threads;

        spawn_rolling_worker(
            storage,
            config,
            culler,
            model_db,
            num_threads,
            rc,
            coords,
            region_sections,
            include_point_cloud,
            true, // evict worker's cloned storage chunks as soon as their halo finishes
            buffer_capacity,
            dyn_atlases,
            dyn_slots,
        )
    }

    /// Consumes this `VoxelWorld` into a rolling windowed region stream with zero `storage.clone()`.
    ///
    /// When `evict_storage` is `true`, chunk columns in `self.storage` are dropped immediately once
    /// every region within their 1-chunk halo has completed padded extraction and point cloud export.
    pub fn into_rolling_region_stream(
        mut self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
        include_point_cloud: bool,
        buffer_capacity: usize,
        evict_storage: bool,
    ) -> Result<RegionStreamTask, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        self.sync_selection_bounds();
        self.ensure_dynamic_entities_resolved();
        self.section_mesh_cache.clear();
        self.world_mesh = None;

        let non_empty = self.storage.get_all_non_empty_sections();
        let region_sections = bucket_sections_by_region(&non_empty, rc);
        let coords = order_region_coords(region_sections.keys().copied(), rc, center_chunk);

        let (dyn_atlases_raw, dyn_slots_raw) = self.dynamic_entity_atlases_and_slots_owned();
        let dyn_atlases = dyn_atlases_raw.map(Arc::new);
        let dyn_slots = dyn_slots_raw.map(Arc::new);

        spawn_rolling_worker(
            self.storage,
            self.config,
            self.culler,
            self.model_db,
            self.num_threads,
            rc,
            coords,
            region_sections,
            include_point_cloud,
            evict_storage,
            buffer_capacity,
            dyn_atlases,
            dyn_slots,
        )
    }

    /// Meshes and assembles a single rolling batch of `(rx, rz)` regions on `self`, optionally
    /// extracting companion point clouds and evicting completed chunks via `evictor`.
    ///
    /// Returns assembled [`RegionStreamItem`]s (with dynamic entity atlases attached whenever a
    /// region references dynamic chunks) while holding zero persistent `section_mesh_cache`.
    pub fn mesh_and_assemble_rolling_batch(
        &mut self,
        batch_coords: &[(i32, i32)],
        region_sections: &HashMap<(i32, i32), Vec<IVec3>>,
        include_point_cloud: bool,
        evictor: Option<&mut RegionChunkEvictor>,
    ) -> Result<Vec<RegionStreamItem>, VoxelError> {
        let mut batch_sec_coords: Vec<IVec3> = Vec::new();
        for r_coord in batch_coords {
            if let Some(secs) = region_sections.get(r_coord) {
                batch_sec_coords.extend_from_slice(secs);
            }
        }

        let padded = if batch_sec_coords.is_empty() {
            Vec::new()
        } else {
            extract_padded_batch(&self.storage, &batch_sec_coords, self.num_threads)?
        };

        let point_clouds: Vec<Option<VoxelPointCloud>> = if include_point_cloud {
            batch_coords
                .iter()
                .map(|r_coord| {
                    region_sections.get(r_coord).and_then(|secs| {
                        if secs.is_empty() {
                            None
                        } else {
                            Some(VoxelPointCloud::extract_sections_from_storage(
                                &self.storage,
                                &self.config.to_transform(),
                                secs,
                            ))
                        }
                    })
                })
                .collect()
        } else {
            vec![None; batch_coords.len()]
        };

        if let Some(ev) = evictor {
            for &(rx_c, rz_c) in batch_coords {
                ev.release_region(rx_c, rz_c, &mut self.storage);
            }
        }

        let db_opt = self.model_db.as_deref();
        let model_lookup = |state: &str| Self::model_source_for_state(db_opt, state);
        let meshed = if padded.is_empty() {
            Vec::new()
        } else {
            SectionMesher::mesh_sections_parallel_with_source_and_progress(
                &padded,
                &self.culler,
                model_lookup,
                &self.config,
                self.num_threads,
                None,
            )?
        };
        drop(padded);

        let mut sec_meshes: HashMap<IVec3, MeshData> = HashMap::with_capacity(meshed.len());
        for (sec_coord, mesh) in meshed {
            if !mesh.is_empty() {
                sec_meshes.insert(sec_coord, mesh);
            }
        }

        let mut raw_items: Vec<((i32, i32), Option<MeshData>, Option<VoxelPointCloud>)> =
            Vec::with_capacity(batch_coords.len());
        let mut any_dynamic = false;
        for (idx, &(rx_coord, rz_coord)) in batch_coords.iter().enumerate() {
            let mesh = region_sections.get(&(rx_coord, rz_coord)).and_then(|secs| {
                let refs: Vec<&MeshData> = secs.iter().filter_map(|c| sec_meshes.get(c)).collect();
                assemble_section_meshes(&refs, &self.config)
            });
            if mesh
                .as_ref()
                .is_some_and(MeshData::has_dynamic_entity_chunks)
            {
                any_dynamic = true;
            }
            raw_items.push(((rx_coord, rz_coord), mesh, point_clouds[idx].clone()));
        }
        drop(sec_meshes);

        let (dyn_atlases, dyn_slots) = if any_dynamic {
            let (a, s) = self.dynamic_entity_atlases_and_slots_owned();
            (a.map(Arc::new), s.map(Arc::new))
        } else {
            (None, None)
        };

        Ok(raw_items
            .into_iter()
            .map(|(coord, mesh, point_cloud)| {
                let has_dyn = mesh
                    .as_ref()
                    .is_some_and(MeshData::has_dynamic_entity_chunks);
                RegionStreamItem {
                    coord,
                    mesh,
                    point_cloud,
                    dynamic_entity_atlases: has_dyn.then(|| dyn_atlases.clone()).flatten(),
                    dynamic_entity_slots: has_dyn.then(|| dyn_slots.clone()).flatten(),
                }
            })
            .collect())
    }

    #[inline]
    fn dynamic_entity_atlases_and_slots_owned(
        &self,
    ) -> (
        Option<HashMap<u16, Vec<u8>>>,
        Option<HashMap<String, (u16, u16)>>,
    ) {
        let atlases = self.dynamic_entity_atlases_owned();
        if atlases.is_empty() {
            (None, None)
        } else {
            (Some(atlases), Some(self.dynamic_entity_slots()))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_rolling_worker(
    mut storage: VoxelStorage,
    config: MesherConfig,
    culler: FaceCuller,
    model_db: Option<Arc<BakedModelDatabase>>,
    num_threads: Option<usize>,
    region_chunks: i32,
    coords: Vec<(i32, i32)>,
    region_sections: HashMap<(i32, i32), Vec<IVec3>>,
    include_point_cloud: bool,
    evict_storage: bool,
    buffer_capacity: usize,
    dyn_atlases: Option<Arc<HashMap<u16, Vec<u8>>>>,
    dyn_slots: Option<Arc<HashMap<String, (u16, u16)>>>,
) -> Result<RegionStreamTask, VoxelError> {
    let total = coords.len();
    RegionStreamTask::spawn(total, buffer_capacity, "mtk-rolling-stream", move |ctrl| {
        let mut evictor = evict_storage.then(|| {
            let mut ev = RegionChunkEvictor::new_for_regions(&coords, region_chunks, None);
            ev.track_sections(storage.sections.keys().copied());
            ev
        });
        let batches = plan_rolling_region_batches(&coords, &region_sections);

        for batch in batches {
            if ctrl.is_cancelled() {
                break;
            }
            let mut batch_sec_coords: Vec<IVec3> = Vec::new();
            for r_coord in &batch {
                if let Some(secs) = region_sections.get(r_coord) {
                    batch_sec_coords.extend_from_slice(secs);
                }
            }

            let padded = if batch_sec_coords.is_empty() {
                Vec::new()
            } else {
                match extract_padded_batch(&storage, &batch_sec_coords, num_threads) {
                    Ok(p) => p,
                    Err(err) => {
                        ctrl.set_error(err.to_string());
                        break;
                    }
                }
            };

            let point_clouds: Vec<Option<VoxelPointCloud>> = if include_point_cloud {
                batch
                    .iter()
                    .map(|r_coord| {
                        region_sections.get(r_coord).map(|secs| {
                            VoxelPointCloud::extract_sections_from_storage(
                                &storage,
                                &config.to_transform(),
                                secs,
                            )
                        })
                    })
                    .collect()
            } else {
                vec![None; batch.len()]
            };

            // Both `PaddedVoxelArray`s and `VoxelPointCloud`s have now finished reading from
            // `storage` for this batch, so chunks whose 1-chunk halo is complete can be evicted
            // immediately — even before Rayon finishes meshing this batch.
            if let Some(ref mut ev) = evictor {
                for &(rx_c, rz_c) in &batch {
                    ev.release_region(rx_c, rz_c, &mut storage);
                }
            }

            let model_lookup =
                |state: &str| VoxelWorld::model_source_for_state(model_db.as_deref(), state);
            let meshed = if padded.is_empty() {
                Vec::new()
            } else {
                match SectionMesher::mesh_sections_parallel_with_source_and_progress(
                    &padded,
                    &culler,
                    model_lookup,
                    &config,
                    num_threads,
                    None,
                ) {
                    Ok(m) => m,
                    Err(err) => {
                        ctrl.set_error(err.to_string());
                        break;
                    }
                }
            };
            drop(padded);

            let mut sec_meshes: HashMap<IVec3, MeshData> = HashMap::with_capacity(meshed.len());
            for (sec_coord, mesh) in meshed {
                if !mesh.is_empty() {
                    sec_meshes.insert(sec_coord, mesh);
                }
            }

            for (idx, &(rx_coord, rz_coord)) in batch.iter().enumerate() {
                if ctrl.is_cancelled() {
                    break;
                }
                let mesh = region_sections.get(&(rx_coord, rz_coord)).and_then(|secs| {
                    let refs: Vec<&MeshData> =
                        secs.iter().filter_map(|c| sec_meshes.get(c)).collect();
                    assemble_section_meshes(&refs, &config)
                });
                let has_dyn = mesh
                    .as_ref()
                    .is_some_and(MeshData::has_dynamic_entity_chunks);
                if !ctrl.send(RegionStreamItem {
                    coord: (rx_coord, rz_coord),
                    mesh,
                    point_cloud: point_clouds[idx].clone(),
                    dynamic_entity_atlases: has_dyn.then(|| dyn_atlases.clone()).flatten(),
                    dynamic_entity_slots: has_dyn.then(|| dyn_slots.clone()).flatten(),
                }) {
                    return;
                }
            }
            drop(sec_meshes);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_stream_delivers_all_regions_center_outward_with_point_clouds() {
        let mut storage = VoxelStorage::new();
        storage.set_block(0, 0, 0, "minecraft:stone", None); // region (0, 0)
        storage.set_block(64, 0, 0, "minecraft:dirt", None); // region (1, 0)
        storage.set_block(128, 0, 0, "minecraft:oak_planks", None); // region (2, 0)
        let cfg = MesherConfig {
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
            ..Default::default()
        };
        let mut world = VoxelWorld::from_storage(storage, Some(cfg), None, None);
        world.rebuild_sections_only(None).unwrap();

        let task = world
            .start_region_stream(4, Some((8, 0)), true, 2)
            .expect("start stream");
        assert_eq!(task.total_regions(), 3);

        let mut received = Vec::new();
        while !task.is_finished() {
            if let Some(item) = task.try_next() {
                received.push(item);
            } else {
                std::thread::yield_now();
            }
        }
        assert_eq!(received.len(), 3);
        assert_eq!(received[0].coord, (2, 0));
        assert_eq!(received[1].coord, (1, 0));
        assert_eq!(received[2].coord, (0, 0));
        assert!(received.iter().all(|it| it.mesh.is_some()));
        assert!(received
            .iter()
            .all(|it| it.point_cloud.as_ref().is_some_and(|c| c.len() == 1)));
    }

    #[test]
    fn region_stream_cancel_unblocks_full_channel_worker() {
        let mut storage = VoxelStorage::new();
        for i in 0..8 {
            storage.set_block(i * 64, 0, 0, "minecraft:stone", None);
        }
        let mut world = VoxelWorld::from_storage(storage, None, None, None);
        world.rebuild_sections_only(None).unwrap();

        let task = world.start_region_stream(4, None, false, 1).unwrap();
        // Give worker time to fill the capacity-1 channel and block on send.
        std::thread::sleep(std::time::Duration::from_millis(10));
        task.cancel();
        assert!(task.is_cancelled());
        assert!(task.is_finished());
        assert!(task.try_next().is_none());
    }

    #[test]
    fn rolling_region_stream_matches_precached_meshes_and_evicts_storage() {
        let mut storage = VoxelStorage::new();
        storage.set_bounds(0, 0, 0, 64, 16, 64);
        // Build multi-chunk terrain spanning 4x4 chunks across region boundaries (rc=1 -> 16 regions)
        for x in 0..64 {
            for z in 0..64 {
                let state = if (x + z) % 7 == 0 {
                    "minecraft:glass"
                } else {
                    "minecraft:stone"
                };
                storage.set_block(x, 0, z, state, Some("minecraft:plains"));
                if x % 4 == 0 && z % 4 == 0 {
                    storage.set_block(x, 1, z, "minecraft:dirt", Some("minecraft:forest"));
                }
            }
        }
        let cfg = MesherConfig {
            origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
            ..Default::default()
        };

        // 1. Reference path: pre-cache all sections then stream
        let mut ref_world =
            VoxelWorld::from_storage(storage.clone(), Some(cfg.clone()), None, None);
        ref_world.rebuild_sections_only(None).unwrap();
        let ref_task = ref_world.start_region_stream(1, None, true, 4).unwrap();
        let (ref_items, timed_out) = ref_task.drain_all(10_000);
        assert!(!timed_out);
        assert_eq!(ref_items.len(), 16);

        // 2. Rolling path: zero upfront rebuild_sections_only, consumes VoxelWorld & evicts storage
        let rolling_world = VoxelWorld::from_storage(storage, Some(cfg), None, None);
        let rolling_task = rolling_world
            .into_rolling_region_stream(1, None, true, 4, true)
            .unwrap();
        let (rolling_items, timed_out) = rolling_task.drain_all(10_000);
        assert!(!timed_out);
        assert_eq!(rolling_items.len(), 16);

        for (r, l) in ref_items.iter().zip(rolling_items.iter()) {
            assert_eq!(r.coord, l.coord);
            let rm = r.mesh.as_ref().unwrap();
            let lm = l.mesh.as_ref().unwrap();
            assert_eq!(
                rm.positions, lm.positions,
                "positions mismatch at {:?}",
                r.coord
            );
            assert_eq!(rm.normals, lm.normals, "normals mismatch at {:?}", r.coord);
            assert_eq!(rm.indices, lm.indices, "indices mismatch at {:?}", r.coord);
            assert_eq!(rm.uvs, lm.uvs, "uvs mismatch at {:?}", r.coord);
            assert_eq!(rm.colors, lm.colors, "colors mismatch at {:?}", r.coord);
            assert_eq!(
                r.point_cloud.as_ref().map(|c| c.len()),
                l.point_cloud.as_ref().map(|c| c.len())
            );
        }
    }

    #[test]
    fn region_chunk_evictor_respects_one_chunk_halo_and_evicts_all_at_end() {
        let mut storage = VoxelStorage::new();
        let mut coords = Vec::new();
        for cx in 0..4 {
            for cz in 0..4 {
                storage.set_block(cx * 16, 0, cz * 16, "minecraft:stone", None);
                coords.push((cx, cz));
            }
        }
        let mut evictor = RegionChunkEvictor::new_for_regions(&coords, 1, Some((0, 3, 0, 3)));
        evictor.track_sections(storage.sections.keys().copied());
        assert_eq!(storage.sections.len(), 16);

        // Release first 15 regions: corner (3,3) must still exist until (3,3) itself is released,
        // while early corner (0,0) should already be evicted once (0,0), (1,0), (0,1), (1,1) finish!
        for &(rx, rz) in &coords[..15] {
            evictor.release_region(rx, rz, &mut storage);
            if (rx, rz) == (1, 1) {
                assert!(
                    !storage.sections.contains_key(&IVec3::new(0, 0, 0)),
                    "chunk (0,0) should be evicted immediately after its 1-chunk halo finishes"
                );
                assert!(
                    storage.sections.contains_key(&IVec3::new(3, 0, 3)),
                    "far chunk (3,3) must remain until reached"
                );
            }
        }
        assert!(!storage.sections.is_empty() && storage.sections.len() < 16);

        // Release final region -> storage must be completely empty
        let last = coords[15];
        evictor.release_region(last.0, last.1, &mut storage);
        assert_eq!(storage.sections.len(), 0);
        assert_eq!(evictor.active_chunk_count(), 0);
    }
}
