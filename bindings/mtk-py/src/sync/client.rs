use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList};

use mtk_sync::{normalize_stream_progress, LiveSyncSession, SyncEvent};

use crate::mesh::PyMeshData;
use crate::model::PyBakedModelDatabase;
use crate::voxel::{PyMesherConfig, PyVoxelStorage};

use super::parse_uuid_hex;

/// Python wrapper for `LiveSyncSession` real-time WebSocket synchronization engine (RFC v3.1).
#[pyclass(name = "LiveSyncSession")]
pub struct PyLiveSyncSession {
    inner: LiveSyncSession,
}

#[pymethods]
impl PyLiveSyncSession {
    #[new]
    #[pyo3(signature = (config=None, model_db=None))]
    pub fn new(
        config: Option<&PyMesherConfig>,
        model_db: Option<&PyBakedModelDatabase>,
    ) -> Self {
        let cfg = config.map(|c| c.inner.clone());
        let cul = Some(crate::cull::shared_face_culler());
        let mdb = model_db.map(|db| db.inner.clone());
        let session = LiveSyncSession::new(cfg, cul, mdb);
        if let Some(cfg) = config {
            session.set_allow_network(cfg.allow_network);
            if let Some(ref baker) = cfg.banner_baker {
                let mut w = match session.world.write() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                w.set_banner_baker((**baker).clone());
            }
        }
        Self { inner: session }
    }

    /// Clears the cached section meshes and unified world mesh on the underlying VoxelWorld.
    pub fn clear_cache(&self) {
        self.inner.clear_cache();
    }

    /// Hot-reloads mesher configuration and model database on the underlying VoxelWorld.
    #[pyo3(signature = (config=None, model_db=None))]
    pub fn hot_reload(
        &self,
        config: Option<&PyMesherConfig>,
        model_db: Option<&PyBakedModelDatabase>,
    ) {
        if let Some(cfg) = config {
            self.inner.set_allow_network(cfg.allow_network);
        }
        self.inner.hot_reload(
            config.map(|c| c.inner.clone()),
            model_db.map(|db| db.inner.clone()),
        );
        if let Some(baker) = config.and_then(|cfg| cfg.banner_baker.as_ref()) {
            let mut w = match self.inner.world.write() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            w.set_banner_baker((**baker).clone());
        }
    }

    /// Sets the active macro-chunk region granularity (`0` = Unified single mesh, `>= 1` = R x R chunks).
    pub fn set_region_chunks(&self, region_chunks: i32) {
        self.inner.set_region_chunks(region_chunks);
    }

    /// Returns the active macro-chunk region granularity (`0` = Unified single mesh).
    #[getter]
    pub fn region_chunks(&self) -> i32 {
        self.inner.region_chunks()
    }

    /// Re-meshes all non-empty sections into the section cache without assembling a unified mesh.
    pub fn rebuild_sections_only(&self, py: Python<'_>) -> usize {
        py.detach(|| self.inner.rebuild_sections_only())
    }

    /// Lists all active `(rx, rz)` region coordinates in the current Live Sync world.
    #[pyo3(signature = (region_chunks, center_chunk=None))]
    pub fn active_regions(
        &self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
    ) -> PyResult<Vec<(i32, i32)>> {
        self.inner
            .active_regions(region_chunks, center_chunk)
            .map_err(crate::voxel::map_voxel_err)
    }

    /// Assembles a single `(rx, rz)` region mesh from the Live Sync section cache.
    pub fn assemble_region(
        &self,
        py: Python<'_>,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> PyResult<Option<PyMeshData>> {
        let mesh_opt = py
            .detach(|| self.inner.assemble_region(rx, rz, region_chunks))
            .map_err(crate::voxel::map_voxel_err)?;
        Ok(mesh_opt.map(|mesh| {
            let (dyn_atlases, dyn_slots) = if mesh.has_dynamic_entity_chunks() {
                (
                    Some(self.inner.dynamic_entity_atlases()),
                    Some(self.inner.dynamic_entity_slots()),
                )
            } else {
                (None, None)
            };
            PyMeshData {
                inner: mesh,
                profile: None,
                dynamic_entity_atlases: dyn_atlases,
                dynamic_entity_slots: dyn_slots,
                materials_are_slots: false,
                views: Default::default(),
            }
        }))
    }

    /// Extracts the companion `VoxelPointCloud` for a single `(rx, rz)` region.
    pub fn extract_region_point_cloud(
        &self,
        py: Python<'_>,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> PyResult<crate::point_cloud::PyVoxelPointCloud> {
        let cloud = py
            .detach(|| self.inner.extract_region_point_cloud(rx, rz, region_chunks))
            .map_err(crate::voxel::map_voxel_err)?;
        Ok(crate::point_cloud::PyVoxelPointCloud {
            inner: cloud,
            views: Default::default(),
        })
    }

    /// Starts a bounded-backpressure progressive region stream over the current Live Sync world.
    #[pyo3(signature = (region_chunks, center_chunk=None, include_point_cloud=true, buffer_capacity=4))]
    pub fn start_region_stream(
        &self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
        include_point_cloud: bool,
        buffer_capacity: usize,
    ) -> PyResult<crate::voxel::PyRegionStreamTask> {
        let task = self
            .inner
            .start_region_stream(
                region_chunks,
                center_chunk,
                include_point_cloud,
                buffer_capacity,
            )
            .map_err(crate::voxel::map_voxel_err)?;
        let (dynamic_entity_atlases, dynamic_entity_slots) =
            self.inner.dynamic_entity_atlases_and_slots_if_used();
        Ok(crate::voxel::PyRegionStreamTask::from_task(
            task,
            dynamic_entity_atlases,
            dynamic_entity_slots,
        ))
    }

    /// Meshes the entire active VoxelStorage volume and returns a unified `MeshData`.
    pub fn get_world_mesh(&self) -> PyMeshData {
        let mesh = self.inner.get_world_mesh();
        let profile = self.inner.last_profile();
        let (dynamic_entity_atlases, dynamic_entity_slots) =
            self.inner.dynamic_entity_atlases_and_slots_if_used();
        PyMeshData {
            inner: mesh,
            profile,
            dynamic_entity_atlases,
            dynamic_entity_slots,
            materials_are_slots: false,

            views: Default::default(),
        }
    }

    /// Returns a dict mapping Chunk ID (e.g. 0xFFF0, 0xFFF1) to dynamic entity atlas RGBA bytes (1024x1024x4).
    pub fn get_dynamic_entity_atlases<'py>(
        &self,
        py: Python<'py>,
    ) -> Bound<'py, pyo3::types::PyDict> {
        let dict = pyo3::types::PyDict::new(py);
        for (chunk_id, buf) in self.inner.dynamic_entity_atlases() {
            let _ = dict.set_item(chunk_id, PyBytes::new(py, &buf));
        }
        dict
    }

    /// Sets the on-disk cache directory for downloaded player skins.
    pub fn set_skin_cache_dir(&mut self, cache_dir: Option<String>) {
        self.inner
            .set_skin_cache_dir(cache_dir.map(std::path::PathBuf::from));
    }

    /// Starts the background sync client thread connecting to Minecraft at `url`
    /// (`ws://...`, `wss://...`, or `ipc://...`), authenticating the HELLO with
    /// the shared session token (RFC v3.1 §4.1).
    #[pyo3(signature = (
        url="ws://127.0.0.1:21924",
        auto_reconnect=true,
        max_reconnect_attempts=5,
        auth_token=None
    ))]
    pub fn start(
        &mut self,
        url: &str,
        auto_reconnect: bool,
        max_reconnect_attempts: usize,
        auth_token: Option<&str>,
    ) -> PyResult<()> {
        self.inner.set_auth_token(auth_token.unwrap_or(""));
        self.inner
            .start(url, auto_reconnect, max_reconnect_attempts)
            .map_err(pyo3::exceptions::PyRuntimeError::new_err)
    }

    /// Stops the live sync session cleanly and disconnects from server.
    pub fn stop(&mut self) {
        self.inner.stop();
    }

    /// Sends a RESYNC_REQUEST to the server.
    pub fn request_resync(&self) -> PyResult<()> {
        self.inner
            .request_resync()
            .map_err(pyo3::exceptions::PyRuntimeError::new_err)
    }

    /// Whether the background synchronization session worker is currently active.
    #[getter]
    pub fn is_active(&self) -> bool {
        self.inner.is_active()
    }

    /// Whether the session is actively connected to the server.
    #[getter]
    pub fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }

    /// Current connection status string ("CONNECTED", "CONNECTING...", "DISCONNECTED", etc.).
    #[getter]
    pub fn status(&self) -> String {
        self.inner.status()
    }

    /// Returns current client generation ID.
    #[getter]
    pub fn client_generation(&self) -> u64 {
        self.inner.client_generation()
    }

    /// Returns current session sequence ID.
    #[getter]
    pub fn current_sequence(&self) -> u64 {
        self.inner.current_sequence()
    }

    /// Returns current session epoch ID.
    #[getter]
    pub fn current_epoch(&self) -> u64 {
        self.inner.current_epoch()
    }

    /// Returns the last server-confirmed canonical world state hash.
    #[getter]
    pub fn state_hash(&self) -> u64 {
        self.inner.current_state_hash()
    }

    /// Returns the server instance UUID as a 32-character lowercase hex string.
    #[getter]
    pub fn server_uuid(&self) -> String {
        self.inner.server_uuid_hex()
    }

    /// Polls all pending synchronization events from the background Rust engine (non-blocking).
    ///
    /// `coalesce_meshes=True` keeps only the newest `WORLD_MESH_READY` generation.
    #[pyo3(signature = (coalesce_meshes=false))]
    pub fn poll_events<'py>(
        &self,
        py: Python<'py>,
        coalesce_meshes: bool,
    ) -> PyResult<Bound<'py, PyList>> {
        let events = if coalesce_meshes {
            self.inner.poll_events_coalesced()
        } else {
            self.inner.poll_events()
        };
        let list = PyList::empty(py);

        for evt in events {
            let dict = PyDict::new(py);
            match evt {
                SyncEvent::StatusChange(status) => {
                    dict.set_item("type", "STATUS_CHANGE")?;
                    dict.set_item("status", status)?;
                }
                SyncEvent::SelectionUpdated { min_pos, size } => {
                    dict.set_item("type", "SELECTION_UPDATED")?;
                    dict.set_item("min_x", min_pos.x)?;
                    dict.set_item("min_y", min_pos.y)?;
                    dict.set_item("min_z", min_pos.z)?;
                    dict.set_item("size_x", size.x)?;
                    dict.set_item("size_y", size.y)?;
                    dict.set_item("size_z", size.z)?;
                }
                SyncEvent::Handshake {
                    epoch,
                    sequence,
                    decision,
                    decision_code,
                    dimension,
                } => {
                    dict.set_item("type", "HANDSHAKE")?;
                    dict.set_item("epoch", epoch)?;
                    dict.set_item("sequence", sequence)?;
                    dict.set_item("decision", decision)?;
                    dict.set_item("decision_code", decision_code)?;
                    dict.set_item("dimension", dimension)?;
                }
                SyncEvent::WorldMeshReady {
                    mesh,
                    generation,
                    profile,
                } => {
                    dict.set_item("type", "WORLD_MESH_READY")?;
                    let (dyn_atlases, dyn_slots) = if mesh.has_dynamic_entity_chunks() {
                        (
                            Some(self.inner.dynamic_entity_atlases()),
                            Some(self.inner.dynamic_entity_slots()),
                        )
                    } else {
                        (None, None)
                    };
                    let py_mesh = PyMeshData {
                        inner: mesh,
                        profile,
                        dynamic_entity_atlases: dyn_atlases,
                        dynamic_entity_slots: dyn_slots,
                        materials_are_slots: false,

                        views: Default::default(),
                    };
                    dict.set_item("mesh", py_mesh)?;
                    dict.set_item("generation", generation)?;
                }
                SyncEvent::RegionMeshesReady {
                    region_chunks,
                    regions,
                    is_full_sync,
                    generation,
                    profile,
                } => {
                    dict.set_item("type", "REGION_MESHES_READY")?;
                    dict.set_item("region_chunks", region_chunks)?;
                    dict.set_item("is_full_sync", is_full_sync)?;
                    dict.set_item("generation", generation)?;
                    let any_dynamic = regions
                        .iter()
                        .any(|(_, m)| m.as_ref().is_some_and(|x| x.has_dynamic_entity_chunks()));
                    let (shared_atlases, shared_slots) = if any_dynamic {
                        (
                            Some(self.inner.dynamic_entity_atlases()),
                            Some(self.inner.dynamic_entity_slots()),
                        )
                    } else {
                        (None, None)
                    };
                    let regions_dict = PyDict::new(py);
                    let mut profile_opt = profile;
                    for (coord, mesh_opt) in regions {
                        match mesh_opt {
                            Some(mesh) => {
                                let uses_dyn = mesh.has_dynamic_entity_chunks();
                                let py_mesh = PyMeshData {
                                    inner: mesh,
                                    profile: profile_opt.take(),
                                    dynamic_entity_atlases: if uses_dyn {
                                        shared_atlases.clone()
                                    } else {
                                        None
                                    },
                                    dynamic_entity_slots: if uses_dyn {
                                        shared_slots.clone()
                                    } else {
                                        None
                                    },
                                    materials_are_slots: false,
                                    views: Default::default(),
                                };
                                regions_dict.set_item(coord, py_mesh)?;
                            }
                            None => {
                                regions_dict.set_item(coord, py.None())?;
                            }
                        }
                    }
                    dict.set_item("regions", regions_dict)?;
                }
                SyncEvent::StreamProgress {
                    stage,
                    current,
                    total,
                    message,
                } => {
                    dict.set_item("type", "STREAM_PROGRESS")?;
                    dict.set_item("stage", &stage)?;
                    dict.set_item("current", current)?;
                    dict.set_item("total", total)?;
                    dict.set_item("message", message)?;
                    let pct = normalize_stream_progress(&stage, current, total);
                    dict.set_item("percent", pct)?;
                    dict.set_item("overall_percent", pct)?;
                }
                SyncEvent::StreamFinished { built_sections } => {
                    dict.set_item("type", "STREAM_FINISHED")?;
                    dict.set_item("built_sections", built_sections)?;
                }
                SyncEvent::DeltaApplied {
                    change_count,
                    affected_sections,
                } => {
                    dict.set_item("type", "DELTA_APPLIED")?;
                    dict.set_item("change_count", change_count)?;
                    let aff_list = PyList::empty(py);
                    for c in affected_sections {
                        let _ = aff_list.append((c.x, c.y, c.z));
                    }
                    dict.set_item("affected_sections", aff_list)?;
                }
                SyncEvent::Verified {
                    is_verified,
                    message,
                } => {
                    dict.set_item("type", "VERIFIED")?;
                    dict.set_item("is_verified", is_verified)?;
                    dict.set_item("message", message)?;
                }
                SyncEvent::Warning(msg) => {
                    dict.set_item("type", "WARNING")?;
                    dict.set_item("message", msg)?;
                }
                SyncEvent::Error(msg) => {
                    dict.set_item("type", "ERROR")?;
                    dict.set_item("message", msg)?;
                }
            }
            list.append(dict)?;
        }

        Ok(list)
    }

    /// Returns a copy of the underlying `VoxelStorage`.
    pub fn get_storage(&self) -> PyResult<PyVoxelStorage> {
        let w = self.inner.world.read().map_err(|e| {
            pyo3::exceptions::PyRuntimeError::new_err(format!("World lock poisoned: {}", e))
        })?;
        Ok(PyVoxelStorage {
            inner: w.storage.clone(),
        })
    }

    /// Restores voxel storage from an existing point cloud without re-meshing.
    pub fn load_from_point_cloud(&self, point_cloud: &crate::point_cloud::PyVoxelPointCloud) {
        self.inner.load_from_point_cloud(&point_cloud.inner);
    }

    /// Starts live sync using cached handshake parameters for 0ms zero-rebuild reconnect.
    #[pyo3(signature = (
        url="ws://127.0.0.1:21924",
        auto_reconnect=true,
        max_reconnect_attempts=5,
        server_uuid="",
        epoch=0,
        sequence=0,
        min_pos=(0, 0, 0),
        size=(0, 0, 0),
        state_hash=0,
        dimension="minecraft:overworld",
        auth_token=None
    ))]
    pub fn start_with_cache(
        &mut self,
        url: &str,
        auto_reconnect: bool,
        max_reconnect_attempts: usize,
        server_uuid: &str,
        epoch: u64,
        sequence: u64,
        min_pos: (i32, i32, i32),
        size: (i32, i32, i32),
        state_hash: u64,
        dimension: &str,
        auth_token: Option<&str>,
    ) -> PyResult<()> {
        let uuid_bytes = parse_uuid_hex(server_uuid);
        self.inner.set_auth_token(auth_token.unwrap_or(""));
        self.inner
            .start_with_cache(
                url,
                auto_reconnect,
                max_reconnect_attempts,
                uuid_bytes,
                epoch,
                sequence,
                glam::IVec3::new(min_pos.0, min_pos.1, min_pos.2),
                glam::IVec3::new(size.0, size.1, size.2),
                state_hash,
                dimension.to_string(),
            )
            .map_err(pyo3::exceptions::PyRuntimeError::new_err)
    }

    /// Unified Data-In / Data-Out connect entrypoint.
    ///
    /// Automatically parses cached metadata (`cached_state_hash` hex string or int,
    /// 6-int `cached_bounds`), verifies the companion `point_cloud` sparse state hash
    /// natively in Rust, and chooses 0ms `start_with_cache` vs full-baseline `start`.
    /// Returns `True` if 0ms fast-reconnect was verified and used, `False` for full baseline.
    #[pyo3(signature = (
        url="ws://127.0.0.1:21924",
        auto_reconnect=true,
        max_reconnect_attempts=5,
        auth_token=None,
        cached_uuid=None,
        cached_epoch=0,
        cached_sequence=0,
        cached_state_hash=None,
        cached_dimension="minecraft:overworld",
        cached_bounds=None,
        point_cloud=None
    ))]
    #[allow(clippy::too_many_arguments)]
    pub fn connect_auto(
        &mut self,
        py: Python<'_>,
        url: &str,
        auto_reconnect: bool,
        max_reconnect_attempts: usize,
        auth_token: Option<&str>,
        cached_uuid: Option<&str>,
        cached_epoch: u64,
        cached_sequence: u64,
        cached_state_hash: Option<&Bound<'_, PyAny>>,
        cached_dimension: &str,
        cached_bounds: Option<[i32; 6]>,
        point_cloud: Option<&crate::point_cloud::PyVoxelPointCloud>,
    ) -> PyResult<bool> {
        let parsed_hash: u64 = match cached_state_hash {
            None => 0,
            Some(obj) => {
                if let Ok(v) = obj.extract::<u64>() {
                    v
                } else if let Ok(s) = obj.extract::<String>() {
                    let trimmed = s.trim();
                    if let Some(hex) = trimmed
                        .strip_prefix("0x")
                        .or_else(|| trimmed.strip_prefix("0X"))
                    {
                        u64::from_str_radix(hex, 16).unwrap_or(0)
                    } else {
                        trimmed.parse::<u64>().unwrap_or(0)
                    }
                } else {
                    0
                }
            }
        };

        let mut can_fast = false;
        let mut min_pos = glam::IVec3::ZERO;
        let mut size = glam::IVec3::ZERO;
        let dim = if cached_dimension.trim().is_empty() {
            "minecraft:overworld"
        } else {
            cached_dimension
        };

        if let (Some(uuid_str), Some(bounds), Some(pc)) = (cached_uuid, cached_bounds, point_cloud)
        {
            if !uuid_str.is_empty()
                && parsed_hash != 0
                && bounds[3] > 0
                && bounds[4] > 0
                && bounds[5] > 0
            {
                min_pos = glam::IVec3::new(bounds[0], bounds[1], bounds[2]);
                size = glam::IVec3::new(bounds[3], bounds[4], bounds[5]);
                let computed = py.detach(|| {
                    pc.compute_sparse_state_hash(
                        (min_pos.x, min_pos.y, min_pos.z),
                        (size.x, size.y, size.z),
                        dim,
                    )
                });
                if computed == parsed_hash {
                    can_fast = true;
                }
            }
        }

        self.inner.set_auth_token(auth_token.unwrap_or(""));
        if can_fast {
            if let Some(pc) = point_cloud {
                self.inner.load_from_point_cloud(&pc.inner);
            }
            let uuid_bytes = parse_uuid_hex(cached_uuid.unwrap_or(""));
            self.inner
                .start_with_cache(
                    url,
                    auto_reconnect,
                    max_reconnect_attempts,
                    uuid_bytes,
                    cached_epoch,
                    cached_sequence,
                    min_pos,
                    size,
                    parsed_hash,
                    dim.to_string(),
                )
                .map_err(pyo3::exceptions::PyRuntimeError::new_err)?;
            Ok(true)
        } else {
            self.inner
                .start(url, auto_reconnect, max_reconnect_attempts)
                .map_err(pyo3::exceptions::PyRuntimeError::new_err)?;
            Ok(false)
        }
    }
}
