//! VoxelWorld Python bindings.

mod stream_task;
pub use stream_task::PyRegionStreamTask;

use super::config::PyMesherConfig;
use super::map_voxel_err;
use super::storage::PyVoxelStorage;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

/// Python wrapper for `VoxelWorld` 3D scene engine.
#[pyclass(name = "VoxelWorld")]
pub struct PyVoxelWorld {
    pub(crate) inner: mtk_voxel::VoxelWorld,
}

/// Installs the runtime block-entity texture provider (skulls, banners) on a new world.
///
/// The provider owns the network access, disk cache and banner baking; `mtk-voxel` only sees the
/// resulting sprites. Python callers never construct it.
pub(crate) fn build_block_entity_textures(
    config: Option<&PyMesherConfig>,
) -> Box<dyn mtk_voxel::BlockEntityTextureProvider> {
    let mut textures = mtk_block_entity_textures::BlockEntityTextures::default();
    textures.set_allow_network(config.map(|cfg| cfg.allow_network).unwrap_or(true));
    if let Some(baker) = config.and_then(|cfg| cfg.banner_baker.as_ref()) {
        textures.set_banner_baker((**baker).clone());
    }
    Box::new(textures)
}

pub(crate) fn attach_block_entity_textures(
    world: &mut mtk_voxel::VoxelWorld,
    config: Option<&PyMesherConfig>,
) {
    world.set_block_entity_textures(Some(build_block_entity_textures(config)));
}

impl PyVoxelWorld {
    fn wrap_region_mesh(
        &self,
        mesh: mtk_core::MeshData,
        profile: Option<mtk_core::ExecutionProfile>,
    ) -> crate::mesh::PyMeshData {
        let (dyn_atlases, dyn_slots) = self.inner.dynamic_entity_atlases_if_used();
        crate::mesh::PyMeshData::from_world_mesh(
            mesh,
            profile,
            dyn_atlases.as_ref(),
            dyn_slots.as_ref(),
        )
    }
}

#[pymethods]
impl PyVoxelWorld {
    #[new]
    #[pyo3(signature = (config=None, model_db=None))]
    pub fn new(
        config: Option<&PyMesherConfig>,
        model_db: Option<&crate::model::PyBakedModelDatabase>,
    ) -> Self {
        let cfg = config.map(|c| c.inner.clone());
        let cul = Some(crate::shared_face_culler());
        let mdb = model_db.map(|db| db.inner.clone());
        let mut inner = mtk_voxel::VoxelWorld::new(cfg, cul, mdb);
        attach_block_entity_textures(&mut inner, config);
        Self { inner }
    }

    /// Creates a `VoxelWorld` taking initial data from an existing `VoxelStorage`.
    #[staticmethod]
    #[pyo3(signature = (storage, config=None, model_db=None, num_threads=None))]
    pub fn from_storage(
        storage: &PyVoxelStorage,
        config: Option<&PyMesherConfig>,
        model_db: Option<&crate::model::PyBakedModelDatabase>,
        num_threads: Option<usize>,
    ) -> Self {
        let cfg = config.map(|c| c.inner.clone());
        let cul = Some(crate::shared_face_culler());
        let mdb = model_db.map(|db| db.inner.clone());
        let threads = num_threads.or_else(|| config.and_then(|c| c.num_threads));
        let mut inner = mtk_voxel::VoxelWorld::from_storage(storage.inner.clone(), cfg, cul, mdb);
        inner.num_threads = threads;
        attach_block_entity_textures(&mut inner, config);
        Self { inner }
    }

    /// Loads or generates the canonical Minecraft debug world into a new `VoxelWorld`.
    #[staticmethod]
    #[pyo3(signature = (config=None, model_db=None, num_threads=None, states=None, stack=None))]
    pub fn create_debug_world(
        config: Option<&PyMesherConfig>,
        model_db: Option<&crate::model::PyBakedModelDatabase>,
        num_threads: Option<usize>,
        states: Option<Vec<String>>,
        stack: Option<&crate::resource::PyResourcePackStack>,
    ) -> PyResult<Self> {
        let cfg = config.map(|c| c.inner.clone());
        let cul = Some(crate::shared_face_culler());
        let mdb = model_db.map(|db| db.inner.clone());
        let threads = num_threads.or_else(|| config.and_then(|c| c.num_threads));

        let world = if let Some(st) = states {
            mtk_voxel::VoxelWorld::create_debug_world_from_states(&st, cfg, cul, mdb, threads)
        } else if let Some(s) = stack {
            mtk_voxel::VoxelWorld::create_debug_world_from_pack_stack(
                &s.inner, cfg, cul, mdb, threads,
            )
        } else if let Some(ref db) = mdb {
            mtk_voxel::VoxelWorld::create_debug_world_from_model_db(db, cfg, cul, threads)
        } else {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "create_debug_world needs states, stack or model_db; the core no longer probes the \
                 host environment",
            ));
        }
        .map_err(map_voxel_err)?;

        let mut world = world;
        attach_block_entity_textures(&mut world, config);
        Ok(Self { inner: world })
    }

    /// Gets the number of worker threads configured for meshing.
    #[getter]
    pub fn num_threads(&self) -> Option<usize> {
        self.inner.num_threads()
    }

    /// Returns the configured fixed world-space origin anchor `(x, y, z)`, or `None` for
    /// dynamic bounds bottom-center.
    #[getter]
    pub fn origin_anchor(&self) -> Option<(f32, f32, f32)> {
        self.inner
            .origin_anchor()
            .fixed_world()
            .map(|a| (a[0], a[1], a[2]))
    }

    /// Updates the world's origin anchor (`None` = bounds bottom-center, `(x, y, z)` = fixed MC
    /// world coordinate). Returns `True` if the resolved anchor coordinate changed.
    pub fn set_origin_anchor(&mut self, anchor: Option<[f32; 3]>) -> bool {
        self.inner
            .set_origin_anchor(mtk_voxel_storage::OriginAnchor::from_fixed_option(anchor))
    }

    /// Resolves the active origin anchor in Minecraft world coordinates `(x, y, z)`.
    pub fn resolved_origin_anchor(&self) -> (f64, f64, f64) {
        let a = self.inner.resolved_origin_anchor();
        (a[0] as f64, a[1] as f64, a[2] as f64)
    }

    /// Re-meshes all non-empty sections in parallel and returns the unified `MeshData`.
    #[pyo3(signature = (callback=None))]
    pub fn rebuild_all(
        &mut self,
        py: Python<'_>,
        callback: Option<Py<PyAny>>,
    ) -> PyResult<crate::mesh::PyMeshData> {
        let mesh = if let Some(cb) = callback {
            let cb_ref = &cb;
            py.detach(|| {
                self.inner
                    .rebuild_all_with_progress(Some(&|prog| {
                        Python::attach(|py| {
                            let dict = pyo3::types::PyDict::new(py);
                            let _ = dict.set_item("stage", prog.stage);
                            let _ = dict.set_item("current", prog.current);
                            let _ = dict.set_item("total", prog.total);
                            let _ = dict.set_item("message", &prog.message);
                            let _ = dict.set_item("percent", prog.percent());
                            let _ = cb_ref.call1(py, (dict,));
                        });
                    }))
                    .cloned()
            })
        } else {
            py.detach(|| self.inner.rebuild_all().cloned())
        }
        .map_err(map_voxel_err)?;
        let profile = self.inner.last_profile.clone();
        let (dynamic_entity_atlases, dynamic_entity_slots) =
            self.inner.dynamic_entity_atlases_if_used();
        Ok(crate::mesh::PyMeshData {
            inner: mesh,
            profile,
            dynamic_entity_atlases,
            dynamic_entity_slots,
            materials_are_slots: false,

            views: Default::default(),
        })
    }

    /// Re-meshes all non-empty sections in parallel into the section cache without assembling a
    /// unified world mesh. Returns the number of non-empty sections processed.
    #[pyo3(signature = (callback=None))]
    pub fn rebuild_sections_only(
        &mut self,
        py: Python<'_>,
        callback: Option<Py<PyAny>>,
    ) -> PyResult<usize> {
        let count = if let Some(cb) = callback {
            let cb_ref = &cb;
            py.detach(|| {
                self.inner.rebuild_sections_only(Some(&|prog| {
                    Python::attach(|py| {
                        let dict = pyo3::types::PyDict::new(py);
                        let _ = dict.set_item("stage", prog.stage);
                        let _ = dict.set_item("current", prog.current);
                        let _ = dict.set_item("total", prog.total);
                        let _ = dict.set_item("message", &prog.message);
                        let _ = dict.set_item("percent", prog.percent());
                        let _ = cb_ref.call1(py, (dict,));
                    });
                }))
            })
        } else {
            py.detach(|| self.inner.rebuild_sections_only(None))
        }
        .map_err(map_voxel_err)?;
        Ok(count)
    }

    /// Releases cached section meshes so subsequent `start_region_stream` calls run in rolling cache-free mode.
    pub fn clear_section_mesh_cache(&mut self) {
        self.inner.clear_section_mesh_cache();
    }

    /// Lists all active `(rx, rz)` region coordinates containing non-empty sections.
    ///
    /// When `center_chunk=(cx, cz)` is provided, regions are ordered outward from the center
    /// region for progressive streaming.
    #[pyo3(signature = (region_chunks, center_chunk=None))]
    pub fn active_regions(
        &self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
    ) -> PyResult<Vec<(i32, i32)>> {
        self.inner
            .active_regions(region_chunks, center_chunk)
            .map_err(map_voxel_err)
    }

    /// Assembles and seam-welds a single `(rx, rz)` region from the cached section meshes.
    /// Returns `None` if the region has no visible geometry.
    pub fn assemble_region(
        &self,
        py: Python<'_>,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> PyResult<Option<crate::mesh::PyMeshData>> {
        let mesh_opt = py
            .detach(|| self.inner.assemble_region(rx, rz, region_chunks))
            .map_err(map_voxel_err)?;
        Ok(mesh_opt.map(|mesh| self.wrap_region_mesh(mesh, None)))
    }

    /// Incrementally rebuilds only dirty sections and re-assembles only the affected `(rx, rz)`
    /// regions, returning a dict mapping `(rx, rz)` to `MeshData` (or `None` when emptied).
    pub fn rebuild_dirty_regions<'py>(
        &mut self,
        py: Python<'py>,
        region_chunks: i32,
    ) -> PyResult<Bound<'py, pyo3::types::PyDict>> {
        let updated = py
            .detach(|| self.inner.rebuild_dirty_regions(region_chunks))
            .map_err(map_voxel_err)?;
        let dict = pyo3::types::PyDict::new(py);
        let profile = self.inner.last_profile.clone();
        for (coord, mesh_opt) in updated {
            match mesh_opt {
                Some(mesh) => {
                    let py_mesh = self.wrap_region_mesh(mesh, profile.clone());
                    dict.set_item(coord, py_mesh)?;
                }
                None => {
                    dict.set_item(coord, py.None())?;
                }
            }
        }
        Ok(dict)
    }

    /// Starts a bounded-backpressure background stream of `(rx, rz)` region meshes (and optional
    /// companion point clouds) ordered outward from `center_chunk`.
    #[pyo3(signature = (region_chunks, center_chunk=None, include_point_cloud=true, buffer_capacity=4))]
    pub fn start_region_stream(
        &mut self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
        include_point_cloud: bool,
        buffer_capacity: usize,
    ) -> PyResult<PyRegionStreamTask> {
        let task = self
            .inner
            .start_region_stream(
                region_chunks,
                center_chunk,
                include_point_cloud,
                buffer_capacity,
            )
            .map_err(map_voxel_err)?;
        let (dynamic_entity_atlases, dynamic_entity_slots) =
            self.inner.dynamic_entity_atlases_if_used();
        Ok(PyRegionStreamTask::from_task(
            task,
            dynamic_entity_atlases,
            dynamic_entity_slots,
        ))
    }

    /// Extracts the unculled `VoxelPointCloud` for a single `(rx, rz)` region.
    pub fn extract_region_point_cloud(
        &self,
        py: Python<'_>,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> PyResult<crate::point_cloud::PyVoxelPointCloud> {
        let cloud = py
            .detach(|| self.inner.extract_region_point_cloud(rx, rz, region_chunks))
            .map_err(map_voxel_err)?;
        Ok(crate::point_cloud::PyVoxelPointCloud {
            inner: cloud,
            views: Default::default(),
        })
    }

    /// Replaces region `(rx, rz)` voxels from an edited `VoxelPointCloud`, automatically merging
    /// cross-boundary edits and marking affected sections (plus 26-neighbors) dirty.
    ///
    /// Returns `{"dirty_sections": int, "rebalance_regions": List[Tuple[int, int]]}`.
    pub fn replace_region_from_point_cloud<'py>(
        &mut self,
        py: Python<'py>,
        rx: i32,
        rz: i32,
        region_chunks: i32,
        cloud: &crate::point_cloud::PyVoxelPointCloud,
    ) -> PyResult<Bound<'py, pyo3::types::PyDict>> {
        let cloud_clone = cloud.inner.clone();
        let report = py
            .detach(|| {
                self.inner
                    .replace_region_from_point_cloud(rx, rz, region_chunks, &cloud_clone)
            })
            .map_err(map_voxel_err)?;
        let dict = pyo3::types::PyDict::new(py);
        dict.set_item("dirty_sections", report.dirty_sections)?;
        dict.set_item("rebalance_regions", report.rebalance_cloud_regions)?;
        Ok(dict)
    }

    /// Returns `True` if all geometry- and shading-affecting meshing options match `config` (and
    /// optionally `enable_ctm`), meaning incremental dirty-region rebuilds can safely reuse cached
    /// sections.
    #[pyo3(signature = (config, enable_ctm=None))]
    pub fn matches_config(&self, config: &PyMesherConfig, enable_ctm: Option<bool>) -> bool {
        self.inner.matches_meshing_config(&config.inner, enable_ctm)
    }

    /// Incrementally rebuilds only the modified/dirty sections and returns a dict mapping (sx, sy, sz) to PyMeshData.
    pub fn rebuild_dirty<'py>(
        &mut self,
        py: Python<'py>,
    ) -> PyResult<Bound<'py, pyo3::types::PyDict>> {
        let rebuilt = py
            .detach(|| self.inner.rebuild_dirty())
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let dict = pyo3::types::PyDict::new(py);
        let (dyn_atlases, dyn_slots) = self.inner.dynamic_entity_atlases_if_used();
        for (coord, mesh) in rebuilt {
            let py_mesh = crate::mesh::PyMeshData::from_world_mesh(
                mesh,
                None,
                dyn_atlases.as_ref(),
                dyn_slots.as_ref(),
            );
            dict.set_item((coord.x, coord.y, coord.z), py_mesh)?;
        }
        Ok(dict)
    }

    /// Returns the current full merged world geometry directly as a PyMeshData buffer.
    pub fn get_world_mesh(&self) -> crate::mesh::PyMeshData {
        let mesh = self.inner.get_world_mesh().cloned().unwrap_or_default();
        let profile = self.inner.last_profile.clone();
        let (dynamic_entity_atlases, dynamic_entity_slots) =
            self.inner.dynamic_entity_atlases_if_used();
        crate::mesh::PyMeshData {
            inner: mesh,
            profile,
            dynamic_entity_atlases,
            dynamic_entity_slots,
            materials_are_slots: false,

            views: Default::default(),
        }
    }

    /// Returns a copy of the underlying VoxelStorage.
    pub fn get_storage(&self) -> PyVoxelStorage {
        PyVoxelStorage {
            inner: self.inner.storage.clone(),
        }
    }

    /// Extracts an unculled point cloud representation of the current world geometry.
    pub fn to_point_cloud(&self) -> crate::point_cloud::PyVoxelPointCloud {
        crate::point_cloud::PyVoxelPointCloud {
            inner: self.inner.to_point_cloud(),
            views: Default::default(),
        }
    }

    /// Syncs world storage with updated storage (e.g. from carved point cloud)
    /// and marks only sections with storage differences as dirty.
    pub fn sync_from_storage(&mut self, new_storage: &PyVoxelStorage) -> usize {
        self.inner.sync_from_storage(&new_storage.inner)
    }

    /// Clears the cached section meshes and unified world mesh, marking all storage sections as dirty.
    pub fn clear_cache(&mut self) {
        self.inner.clear_cache();
    }

    /// Hot-reloads mesher configuration and model database, clearing all cached section meshes.
    #[pyo3(signature = (config=None, model_db=None))]
    pub fn hot_reload(
        &mut self,
        config: Option<&PyMesherConfig>,
        model_db: Option<&crate::model::PyBakedModelDatabase>,
    ) {
        if let Some(cfg) = config {
            self.inner.set_config(cfg.inner.clone());
            self.inner.set_allow_network(cfg.allow_network);
        }
        if let Some(mdb) = model_db {
            self.inner.set_model_db(Some(mdb.inner.clone()));
        }
        if let Some(baker) = config.and_then(|cfg| cfg.banner_baker.as_ref()) {
            self.inner.set_banner_baker((**baker).clone());
        }
        self.inner.clear_cache();
    }

    /// Returns a dict mapping Chunk ID (e.g. 0xFFF0, 0xFFF1) to dynamic entity atlas RGBA bytes (1024x1024x4).
    pub fn get_dynamic_entity_atlases<'py>(
        &self,
        py: Python<'py>,
    ) -> Bound<'py, pyo3::types::PyDict> {
        let dict = pyo3::types::PyDict::new(py);
        for (chunk_id, buf) in self.inner.dynamic_entity_atlases() {
            let _ = dict.set_item(chunk_id, PyBytes::new(py, buf));
        }
        dict
    }

    /// Returns `{key: (chunk_id, slot_idx)}` mapping for resolved dynamic entity & filled-map textures.
    pub fn get_dynamic_entity_slots(&self) -> std::collections::HashMap<String, (u16, u16)> {
        self.inner.dynamic_entity_slots()
    }

    /// Sets the on-disk cache directory for downloaded player skins.
    pub fn set_skin_cache_dir(&mut self, cache_dir: Option<String>) {
        self.inner
            .set_skin_cache_dir(cache_dir.map(std::path::PathBuf::from));
    }
}
