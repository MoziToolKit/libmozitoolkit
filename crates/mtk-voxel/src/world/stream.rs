//! # Bounded-Backpressure Region Streamer
//!
//! Streams assembled `(rx, rz)` region meshes (and optional companion point clouds) from a
//! background worker thread through a bounded `std::sync::mpsc::sync_channel`, capping peak
//! memory to `buffer_capacity` regions in flight while allowing DCC hosts (e.g. Blender) to
//! ingest regions progressively within a per-frame time budget.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use glam::IVec3;
use mtk_core::MeshData;

use crate::storage::{VoxelPointCloud, VoxelStorage};
use crate::types::{MesherConfig, VoxelError};

use super::assembly::assemble_section_meshes;
use super::region::region_coord_for_section;
use super::VoxelWorld;

/// Single streamed region payload produced by [`RegionStreamTask`].
#[derive(Debug, Clone)]
pub struct RegionStreamItem {
    /// Macro-chunk region coordinate `(rx, rz)`.
    pub coord: (i32, i32),
    /// Assembled region surface mesh, or `None` if the region has no visible faces.
    pub mesh: Option<MeshData>,
    /// Optional companion unculled voxel point cloud for this region.
    pub point_cloud: Option<VoxelPointCloud>,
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

fn assemble_region_from_snapshot(
    section_cache: &HashMap<IVec3, Arc<MeshData>>,
    config: &MesherConfig,
    rx: i32,
    rz: i32,
    region_chunks: i32,
) -> Option<MeshData> {
    let mut entries: Vec<(&IVec3, &MeshData)> = section_cache
        .iter()
        .filter(|(coord, _)| region_coord_for_section(**coord, region_chunks) == (rx, rz))
        .map(|(coord, mesh)| (coord, mesh.as_ref()))
        .collect();
    if entries.is_empty() {
        return None;
    }
    entries.sort_unstable_by_key(|(c, _)| (c.x, c.y, c.z));
    let meshes: Vec<&MeshData> = entries.into_iter().map(|(_, m)| m).collect();
    assemble_section_meshes(&meshes, config)
}

impl VoxelWorld {
    /// Starts a bounded-backpressure background stream of `(rx, rz)` region meshes (and optional
    /// companion point clouds) ordered outward from `center_chunk`.
    ///
    /// Call `rebuild_sections_only()` before starting if `section_mesh_cache` is not yet built.
    pub fn start_region_stream(
        &self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
        include_point_cloud: bool,
        buffer_capacity: usize,
    ) -> Result<RegionStreamTask, VoxelError> {
        let coords = self.active_regions(region_chunks, center_chunk)?;
        let total = coords.len();
        let cap = buffer_capacity.clamp(1, 16);
        let (tx, rx) = sync_channel::<RegionStreamItem>(cap);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let worker_done = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));

        if total == 0 {
            worker_done.store(true, Ordering::Release);
            return Ok(RegionStreamTask {
                receiver: Mutex::new(Some(rx)),
                cancel_flag,
                worker_done,
                total: 0,
                popped: AtomicUsize::new(0),
                error,
                _worker: None,
            });
        }

        // Clones only `Arc` handles — zero mesh geometry bytes duplicated.
        let section_cache: HashMap<IVec3, Arc<MeshData>> = self.section_mesh_cache.clone();
        let config = self.config.clone();
        let storage_opt: Option<VoxelStorage> = if include_point_cloud {
            Some(self.storage.clone())
        } else {
            None
        };
        let cancel_worker = Arc::clone(&cancel_flag);
        let done_worker = Arc::clone(&worker_done);

        let handle = std::thread::Builder::new()
            .name("mtk-region-stream".to_string())
            .spawn(move || {
                let storage_sections: Vec<IVec3> = storage_opt
                    .as_ref()
                    .map(|s| s.get_all_non_empty_sections())
                    .unwrap_or_default();

                for (rx_coord, rz_coord) in coords {
                    if cancel_worker.load(Ordering::Relaxed) {
                        break;
                    }
                    let mesh = assemble_region_from_snapshot(
                        &section_cache,
                        &config,
                        rx_coord,
                        rz_coord,
                        region_chunks,
                    );
                    let point_cloud = storage_opt.as_ref().map(|storage| {
                        let region_secs: Vec<IVec3> = storage_sections
                            .iter()
                            .copied()
                            .filter(|&c| {
                                region_coord_for_section(c, region_chunks) == (rx_coord, rz_coord)
                            })
                            .collect();
                        VoxelPointCloud::extract_sections_from_storage(
                            storage,
                            &config,
                            &region_secs,
                        )
                    });
                    if tx
                        .send(RegionStreamItem {
                            coord: (rx_coord, rz_coord),
                            mesh,
                            point_cloud,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                done_worker.store(true, Ordering::Release);
            })
            .map_err(|e| VoxelError::ThreadPoolError(e.to_string()))?;

        Ok(RegionStreamTask {
            receiver: Mutex::new(Some(rx)),
            cancel_flag,
            worker_done,
            total,
            popped: AtomicUsize::new(0),
            error,
            _worker: Some(handle),
        })
    }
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
            origin_centered: false,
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
}
