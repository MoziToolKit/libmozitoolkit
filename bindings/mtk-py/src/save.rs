//! # `mtk-py` Minecraft Save Loader Bindings
//!
//! Exposes `mtk-save` level metadata, spatial chunk querying, and direct
//! world meshing pipelines to Python.

use glam::IVec3;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use std::collections::HashMap;
use std::path::Path;

use mtk_save::{LevelData, SaveLoader};
use mtk_voxel_storage::FingerprintHasher;

use crate::mesh::PyMeshData;
use crate::model::PyBakedModelDatabase;
use crate::progress::PyProgressCallback;
use crate::threading::run_detached;
use crate::voxel::{PyMesherConfig, PyVoxelStorage};

/// Python wrapper for Minecraft world metadata from `level.dat`.
#[pyclass(name = "LevelData")]
#[derive(Debug, Clone)]
pub struct PyLevelData {
    pub(crate) inner: LevelData,
    pub(crate) dimensions: Vec<String>,
    pub(crate) content_hash: Option<String>,
    pub(crate) skipped: bool,
}

#[pymethods]
impl PyLevelData {
    #[getter]
    pub fn level_name(&self) -> &str {
        &self.inner.level_name
    }

    #[getter]
    pub fn version_name(&self) -> &str {
        &self.inner.version_name
    }

    #[getter]
    pub fn data_version(&self) -> i32 {
        self.inner.data_version
    }

    #[getter]
    pub fn spawn(&self) -> (i32, i32, i32) {
        (self.inner.spawn.x, self.inner.spawn.y, self.inner.spawn.z)
    }

    #[getter]
    pub fn time(&self) -> i64 {
        self.inner.time
    }

    #[getter]
    pub fn day_time(&self) -> i64 {
        self.inner.day_time
    }

    #[getter]
    pub fn hardcore(&self) -> bool {
        self.inner.hardcore
    }

    #[getter]
    pub fn game_type(&self) -> i32 {
        self.inner.game_type
    }

    #[getter]
    pub fn dimensions(&self) -> Vec<String> {
        self.dimensions.clone()
    }

    #[getter]
    pub fn is_pre_flattening(&self) -> bool {
        self.inner.is_pre_flattening()
    }

    #[getter]
    pub fn content_hash(&self) -> Option<String> {
        self.content_hash.clone()
    }

    #[getter]
    pub fn skipped(&self) -> bool {
        self.skipped
    }

    /// Converts metadata into a Python dictionary.
    pub fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        dict.set_item("level_name", &self.inner.level_name)?;
        dict.set_item("version_name", &self.inner.version_name)?;
        dict.set_item("data_version", self.inner.data_version)?;
        dict.set_item(
            "spawn",
            (self.inner.spawn.x, self.inner.spawn.y, self.inner.spawn.z),
        )?;
        dict.set_item("time", self.inner.time)?;
        dict.set_item("day_time", self.inner.day_time)?;
        dict.set_item("hardcore", self.inner.hardcore)?;
        dict.set_item("game_type", self.inner.game_type)?;
        dict.set_item("dimensions", self.dimensions.clone())?;
        dict.set_item("is_pre_flattening", self.inner.is_pre_flattening())?;
        dict.set_item("content_hash", self.content_hash.clone())?;
        dict.set_item("skipped", self.skipped)?;
        Ok(dict)
    }

    fn __repr__(&self) -> String {
        format!(
            "<LevelData name=\"{}\" ver=\"{}\" dv={} spawn=({}, {}, {}) dims={:?}>",
            self.inner.level_name,
            self.inner.version_name,
            self.inner.data_version,
            self.inner.spawn.x,
            self.inner.spawn.y,
            self.inner.spawn.z,
            self.dimensions
        )
    }
}

/// Inspects a Minecraft save folder, reading `level.dat` and discovering available dimensions.
#[pyfunction]
pub fn inspect_minecraft_save(world_dir: &str) -> PyResult<PyLevelData> {
    let path = Path::new(world_dir);
    let level_data = SaveLoader::read_level_data(path)
        .map_err(|e| pyo3::exceptions::PyIOError::new_err(e.to_string()))?;
    let dimensions = SaveLoader::discover_dimensions(path);

    Ok(PyLevelData {
        inner: level_data,
        dimensions,
        content_hash: None,
        skipped: false,
    })
}

fn parse_optional_hash_str(raw: Option<&str>) -> Option<u64> {
    raw.and_then(FingerprintHasher::parse_hex)
}

fn parse_region_hashes(
    raw: Option<HashMap<(i32, i32), String>>,
) -> Option<HashMap<(i32, i32), u64>> {
    let map = raw?;
    let mut parsed = HashMap::with_capacity(map.len());
    for (coord, hex_str) in map {
        if let Some(digest) = FingerprintHasher::parse_hex(&hex_str) {
            parsed.insert(coord, digest);
        }
    }
    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_save_mesh_request<'a>(
    world_dir: &'a str,
    dimension: &'a str,
    min_block: (i32, i32, i32),
    max_block: (i32, i32, i32),
    config: Option<&PyMesherConfig>,
    model_db: Option<&PyBakedModelDatabase>,
    num_threads: Option<usize>,
    skin_cache_dir: Option<String>,
    cache_package_path: Option<&'a str>,
    force: Option<bool>,
    expected_content_hash: Option<u64>,
    existing_region_hashes: Option<HashMap<(i32, i32), u64>>,
) -> libmtk::SaveMeshRequest<'a> {
    libmtk::SaveMeshRequest {
        world_dir: Path::new(world_dir),
        dimension,
        min_coord: IVec3::new(min_block.0, min_block.1, min_block.2),
        max_coord: IVec3::new(max_block.0, max_block.1, max_block.2),
        config: config.map(|c| c.inner.clone()),
        culler: Some(crate::shared_face_culler()),
        model_db: model_db.map(|db| db.inner.clone()),
        num_threads: num_threads.or_else(|| config.and_then(|c| c.num_threads)),
        skin_cache_dir: skin_cache_dir.map(std::path::PathBuf::from),
        cache_package_path: cache_package_path.map(Path::new),
        force: force.unwrap_or(false),
        progress: None,
        block_entity_textures: Some(crate::voxel::world::build_block_entity_textures(config)),
        expected_content_hash,
        existing_region_hashes,
    }
}

fn map_save_error(err: libmtk::MtkError) -> PyErr {
    match err {
        libmtk::MtkError::Io(e) => pyo3::exceptions::PyIOError::new_err(e.to_string()),
        libmtk::MtkError::Validation(msg) => pyo3::exceptions::PyValueError::new_err(msg),
        other => pyo3::exceptions::PyRuntimeError::new_err(other.to_string()),
    }
}

/// End-to-end pipeline: Loads bounded 3D world selection from save, feeds into `VoxelWorld`,
/// and meshes into `PyMeshData` with Atlas UVs and Ambient Occlusion.
#[pyfunction]
#[pyo3(signature = (
    world_dir,
    dimension="overworld",
    min_block=(-64, -64, -64),
    max_block=(64, 320, 64),
    config=None,
    model_db=None,
    num_threads=None,
    callback=None,
    skin_cache_dir=None,
    cache_package_path=None,
    force=false,
    expected_content_hash=None
))]
#[allow(clippy::too_many_arguments)]
pub fn load_and_mesh_minecraft_save(
    py: Python<'_>,
    world_dir: &str,
    dimension: &str,
    min_block: (i32, i32, i32),
    max_block: (i32, i32, i32),
    config: Option<&PyMesherConfig>,
    model_db: Option<&PyBakedModelDatabase>,
    num_threads: Option<usize>,
    callback: Option<Py<PyAny>>,
    skin_cache_dir: Option<String>,
    cache_package_path: Option<String>,
    force: Option<bool>,
    expected_content_hash: Option<String>,
) -> PyResult<(Option<PyMeshData>, PyLevelData, Option<PyVoxelStorage>)> {
    let progress_cb = callback.as_ref().map(PyProgressCallback::new);
    let on_progress = progress_cb
        .as_ref()
        .map(PyProgressCallback::as_core_callback);
    let progress_ref: Option<mtk_core::ProgressCallback<'_>> = on_progress.as_deref();

    let mut req = build_save_mesh_request(
        world_dir,
        dimension,
        min_block,
        max_block,
        config,
        model_db,
        num_threads,
        skin_cache_dir,
        cache_package_path.as_deref(),
        force,
        parse_optional_hash_str(expected_content_hash.as_deref()),
        None,
    );

    // Must detach: the loader decodes regions and meshes sections on rayon workers, and any
    // progress callback re-attaches to Python. Holding the GIL here would deadlock.
    let res = run_detached(py, || {
        req.progress = progress_ref;
        libmtk::load_and_mesh_save(req)
    })
    .map_err(map_save_error)?;

    let hash_hex = FingerprintHasher::format_hex(res.content_hash);
    let level_meta = PyLevelData {
        inner: res.level_data,
        dimensions: res.dimensions,
        content_hash: Some(hash_hex),
        skipped: res.skipped,
    };

    if res.skipped {
        return Ok((None, level_meta, None));
    }

    Ok((
        Some(PyMeshData {
            inner: res.mesh,
            profile: Some(res.profile),
            dynamic_entity_atlases: res.dynamic_entity_atlases,
            dynamic_entity_slots: res.dynamic_entity_slots,
            materials_are_slots: false,
            views: Default::default(),
        }),
        level_meta,
        Some(PyVoxelStorage { inner: res.storage }),
    ))
}

/// Starts a rolling-context region stream directly from a Minecraft save without loading or
/// caching the entire selection's section meshes upfront.
#[pyfunction]
#[pyo3(signature = (
    world_dir,
    dimension="overworld",
    min_block=(-64, -64, -64),
    max_block=(64, 320, 64),
    region_chunks=4,
    center_chunk=None,
    include_point_cloud=true,
    buffer_capacity=4,
    config=None,
    model_db=None,
    num_threads=None,
    skin_cache_dir=None,
    cache_package_path=None,
    force=false,
    existing_region_hashes=None
))]
#[allow(clippy::too_many_arguments)]
pub fn start_save_region_stream(
    py: Python<'_>,
    world_dir: &str,
    dimension: &str,
    min_block: (i32, i32, i32),
    max_block: (i32, i32, i32),
    region_chunks: i32,
    center_chunk: Option<(i32, i32)>,
    include_point_cloud: bool,
    buffer_capacity: usize,
    config: Option<&PyMesherConfig>,
    model_db: Option<&PyBakedModelDatabase>,
    num_threads: Option<usize>,
    skin_cache_dir: Option<String>,
    cache_package_path: Option<String>,
    force: Option<bool>,
    existing_region_hashes: Option<HashMap<(i32, i32), String>>,
) -> PyResult<(crate::voxel::world::PyRegionStreamTask, PyLevelData)> {
    let req = build_save_mesh_request(
        world_dir,
        dimension,
        min_block,
        max_block,
        config,
        model_db,
        num_threads,
        skin_cache_dir,
        cache_package_path.as_deref(),
        force,
        None,
        parse_region_hashes(existing_region_hashes),
    );
    let stream = py
        .detach(|| {
            libmtk::start_save_region_stream(
                req,
                region_chunks,
                center_chunk,
                include_point_cloud,
                buffer_capacity,
            )
        })
        .map_err(map_save_error)?;

    let hex_hashes: HashMap<(i32, i32), String> = stream
        .region_hashes
        .into_iter()
        .map(|(coord, digest)| (coord, FingerprintHasher::format_hex(digest)))
        .collect();
    let all_skipped = !stream.skipped_regions.is_empty() && stream.task.total_regions() == 0;

    Ok((
        crate::voxel::world::PyRegionStreamTask::from_task(stream.task, None, None)
            .with_fingerprint_metadata(stream.skipped_regions, hex_hashes),
        PyLevelData {
            inner: stream.level_data,
            dimensions: stream.dimensions,
            content_hash: None,
            skipped: all_skipped,
        },
    ))
}

/// Normalizes a Minecraft dimension identifier to canonical form.
#[pyfunction]
#[pyo3(signature = (raw_dim=None))]
pub fn normalize_dimension(raw_dim: Option<&str>) -> String {
    mtk_save::normalize_dimension(raw_dim)
}

/// Resolves the root directory of a Minecraft save from a folder or file path.
#[pyfunction]
pub fn resolve_world_directory(path: &str) -> Option<String> {
    mtk_save::resolve_world_directory(Path::new(path)).map(|p| p.to_string_lossy().into_owned())
}

/// Loads and normalizes `yefira_selection.json` from a save directory or file path.
#[pyfunction]
pub fn load_yefira_selection<'py>(
    py: Python<'py>,
    path: &str,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let Some(sel) = mtk_save::load_yefira_selection(Path::new(path)) else {
        return Ok(None);
    };
    let d = PyDict::new(py);
    d.set_item("pos1", (sel.pos1[0], sel.pos1[1], sel.pos1[2]))?;
    d.set_item("pos2", (sel.pos2[0], sel.pos2[1], sel.pos2[2]))?;
    d.set_item(
        "min_coord",
        (sel.min_coord[0], sel.min_coord[1], sel.min_coord[2]),
    )?;
    d.set_item(
        "max_coord",
        (sel.max_coord[0], sel.max_coord[1], sel.max_coord[2]),
    )?;
    d.set_item("dimension", sel.dimension)?;
    d.set_item("raw_dimension", sel.raw_dimension)?;
    d.set_item("size", (sel.size[0], sel.size[1], sel.size[2]))?;
    d.set_item("volume", sel.volume)?;
    Ok(Some(d))
}
