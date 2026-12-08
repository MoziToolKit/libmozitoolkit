use pyo3::prelude::*;
use pyo3::types::PyDict;

/// Reader and inspector for precompiled `.mtkcache` packages.
///
/// Lazily memoizes decoded models, atlas, biome resolver, colormaps, and CTM solver
/// inside Rust (`OnceLock`), so all DCC hosts get O(1) reuse without maintaining
/// per-asset global caches in Python.
#[pyclass(name = "AssetCache")]
pub struct PyAssetCache {
    pub(crate) inner: mtk_package::AssetCacheReader,
    package_path: String,
    models_cache: std::sync::OnceLock<Py<crate::model::PyBakedModelDatabase>>,
    atlas_cache: std::sync::OnceLock<Py<crate::texture::PyBakedAtlas>>,
    biome_cache: std::sync::OnceLock<Py<crate::material::PyBiomeResolver>>,
    colormaps_cache: std::sync::OnceLock<Option<Py<crate::material::PyVanillaColormaps>>>,
    ctm_cache: std::sync::OnceLock<Option<Py<crate::ctm::PyCtmSolver>>>,
}

#[pymethods]
impl PyAssetCache {
    /// Opens an asset cache `.mtkcache` file using memory mapping.
    #[staticmethod]
    pub fn open(path: &str) -> PyResult<Self> {
        let reader = mtk_package::AssetCacheReader::open(path)
            .map_err(|e| pyo3::exceptions::PyIOError::new_err(e.to_string()))?;
        libmtk::touch_cache_package(path);
        Ok(Self {
            inner: reader,
            package_path: path.to_string(),
            models_cache: std::sync::OnceLock::new(),
            atlas_cache: std::sync::OnceLock::new(),
            biome_cache: std::sync::OnceLock::new(),
            colormaps_cache: std::sync::OnceLock::new(),
            ctm_cache: std::sync::OnceLock::new(),
        })
    }

    /// Absolute path to the opened package file.
    #[getter]
    pub fn package_path(&self) -> &str {
        &self.package_path
    }

    /// Full content fingerprint of the package.
    #[getter]
    pub fn fingerprint(&self) -> String {
        if let Ok(m) = self.inner.manifest() {
            m.fingerprint
        } else {
            let b = self.inner.fingerprint();
            format!("{:02x?}", b)
        }
    }

    /// Reads cache manifest metadata as a dictionary.
    pub fn get_manifest<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let m = self
            .inner
            .manifest()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let dict = PyDict::new(py);
        dict.set_item("format_version", m.format_version)?;
        dict.set_item("fingerprint", m.fingerprint)?;
        dict.set_item("pack_count", m.pack_count)?;
        dict.set_item("atlas_chunks", m.atlas_chunks)?;
        dict.set_item("baked_models", m.baked_models)?;
        dict.set_item("created_at_epoch_secs", m.created_at_epoch_secs)?;
        Ok(dict)
    }

    /// Loads baked model database directly from package (memoized in Rust).
    pub fn load_models(&self, py: Python<'_>) -> PyResult<Py<crate::model::PyBakedModelDatabase>> {
        if let Some(cached) = self.models_cache.get() {
            return Ok(cached.clone_ref(py));
        }
        let db = std::sync::Arc::new(
            self.inner
                .load_models()
                .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?,
        );
        let obj = Py::new(py, crate::model::PyBakedModelDatabase { inner: db })?;
        let _ = self.models_cache.set(obj.clone_ref(py));
        Ok(obj)
    }

    /// Loads baked atlas address map directly from package (memoized in Rust).
    pub fn load_atlas(&self, py: Python<'_>) -> PyResult<Py<crate::texture::PyBakedAtlas>> {
        if let Some(cached) = self.atlas_cache.get() {
            return Ok(cached.clone_ref(py));
        }
        let map = self
            .inner
            .load_atlas_mapping()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let banner_baker = self.inner.load_banner_baker().ok().map(std::sync::Arc::new);
        let painting_variants = self
            .inner
            .load_painting_variants()
            .ok()
            .flatten()
            .map(std::sync::Arc::new);
        let atlas = crate::texture::PyBakedAtlas {
            inner: mtk_texture::BakedAtlas {
                chunks: Vec::new(),
                address_map: map,
                skipped_animations: Vec::new(),
            },
            banner_baker,
            painting_variants,
        };
        let obj = Py::new(py, atlas)?;
        let _ = self.atlas_cache.set(obj.clone_ref(py));
        Ok(obj)
    }

    /// Loads biome resolver directly from package (memoized in Rust).
    pub fn load_biome_resolver(
        &self,
        py: Python<'_>,
    ) -> PyResult<Py<crate::material::PyBiomeResolver>> {
        if let Some(cached) = self.biome_cache.get() {
            return Ok(cached.clone_ref(py));
        }
        let resolver = self
            .inner
            .load_biome_resolver()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let obj = Py::new(py, crate::material::PyBiomeResolver { inner: resolver })?;
        let _ = self.biome_cache.set(obj.clone_ref(py));
        Ok(obj)
    }

    /// Loads colormaps from the asset cache package (memoized in Rust).
    pub fn load_colormaps(
        &self,
        py: Python<'_>,
    ) -> PyResult<Option<Py<crate::material::PyVanillaColormaps>>> {
        if let Some(cached) = self.colormaps_cache.get() {
            return Ok(cached.as_ref().map(|c| c.clone_ref(py)));
        }
        let cms = self
            .inner
            .load_colormaps()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let obj = match cms {
            Some(c) => Some(Py::new(
                py,
                crate::material::PyVanillaColormaps { inner: c },
            )?),
            None => None,
        };
        let _ = self
            .colormaps_cache
            .set(obj.as_ref().map(|c| c.clone_ref(py)));
        Ok(obj)
    }

    /// Returns whether this asset cache carries packaged CTM rules.
    pub fn has_ctm_rules(&self) -> bool {
        self.inner.package_reader().has_chunk("ctm/rules")
    }

    /// Loads CTM solver directly from package if CTM rules are present (memoized in Rust).
    pub fn load_ctm_solver(&self, py: Python<'_>) -> PyResult<Option<Py<crate::ctm::PyCtmSolver>>> {
        if let Some(cached) = self.ctm_cache.get() {
            return Ok(cached.as_ref().map(|s| s.clone_ref(py)));
        }
        let solver = self
            .inner
            .load_ctm_solver()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?
            .map(std::sync::Arc::new);
        let obj = match solver {
            Some(s) => Some(Py::new(py, crate::ctm::PyCtmSolver { inner: s })?),
            None => None,
        };
        let _ = self.ctm_cache.set(obj.as_ref().map(|s| s.clone_ref(py)));
        Ok(obj)
    }

    /// Loads raw atlas mapping JSON string directly from package.
    pub fn load_atlas_mapping(&self) -> PyResult<String> {
        self.inner
            .load_atlas_mapping_json()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))
    }

    /// Reads and decodes a texture chunk directly in memory into RGBA8 bytes: `(width, height, memoryview)`.
    /// `flip_v`: If True, flips rows vertically (V-axis inversion) natively in Rust. Defaults to true for Blender layout.
    #[pyo3(signature = (chunk_id, flip_v=true))]
    pub fn read_texture_rgba<'py>(
        &self,
        py: Python<'py>,
        chunk_id: &str,
        flip_v: bool,
    ) -> PyResult<(u32, u32, Bound<'py, pyo3::types::PyMemoryView>)> {
        let buf = self
            .inner
            .read_texture_rgba_with_orientation(chunk_id, flip_v)
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let width = buf.width;
        let height = buf.height;
        let py_bytes = pyo3::types::PyBytes::new(py, &buf.pixels);
        let memview = pyo3::types::PyMemoryView::from(&py_bytes)?;
        Ok((width, height, memview))
    }

    /// Reads and decodes a texture chunk directly in memory into normalized float32 pixel memoryview: `(width, height, memoryview)`.
    /// `flip_v`: If True (default True for Blender Image.pixels convention), flips rows vertically natively in Rust.
    #[pyo3(signature = (chunk_id, flip_v=true))]
    pub fn read_texture_f32<'py>(
        &self,
        py: Python<'py>,
        chunk_id: &str,
        flip_v: bool,
    ) -> PyResult<(u32, u32, Bound<'py, pyo3::types::PyMemoryView>)> {
        let (width, height, f32_pixels) = self
            .inner
            .read_texture_f32_with_orientation(chunk_id, flip_v)
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let memview = crate::buffer::create_owned_f32_memoryview(py, f32_pixels)?;
        Ok((width, height, memview))
    }
}

/// Returns the newest `.mtkcache` in a cache directory, for panel introspection only.
#[pyfunction]
pub fn newest_cache_package(cache_dir: &str) -> Option<String> {
    libmtk::newest_cache_package(cache_dir).map(|path| path.display().to_string())
}

/// Resolve the active `.mtkcache` package for a cache directory + optional stack fingerprint.
#[pyfunction]
#[pyo3(signature = (cache_dir, fingerprint=None))]
pub fn resolve_active_cache_package(cache_dir: &str, fingerprint: Option<&str>) -> Option<String> {
    libmtk::resolve_active_cache_package(cache_dir, fingerprint)
        .map(|path| path.to_string_lossy().into_owned())
}

/// Single-entrypoint Data-In / Data-Out stack readiness evaluator.
///
/// Replaces multi-call `path_provides_vanilla_client` × N + `compute_stack_fingerprint_from_paths`
/// + `evaluate_cache_status` orchestration with one native Rust call.
#[pyfunction]
pub fn evaluate_stack_readiness<'py>(
    py: Python<'py>,
    pack_paths: Vec<String>,
    cache_dir: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let cdir = std::path::PathBuf::from(cache_dir);
    let readiness = py.detach(|| {
        let path_refs: Vec<&str> = pack_paths.iter().map(|s| s.as_str()).collect();
        libmtk::evaluate_stack_readiness(&path_refs, &cdir)
    });
    let d = PyDict::new(py);
    d.set_item("status", readiness.status)?;
    d.set_item("has_vanilla", readiness.has_vanilla)?;
    d.set_item("pack_count", readiness.pack_count)?;
    d.set_item("fingerprint", readiness.fingerprint)?;
    d.set_item("package_path", readiness.package_path)?;
    Ok(d)
}

/// Returns cache directory statistics (total_bytes, file_count, package_count).
#[pyfunction]
pub fn cache_dir_stats<'py>(py: Python<'py>, cache_dir: &str) -> PyResult<Bound<'py, PyDict>> {
    let root = std::path::PathBuf::from(cache_dir);
    let stats = py.detach(|| libmtk::cache_dir_stats(&root));
    let d = PyDict::new(py);
    d.set_item("total_bytes", stats.total_bytes)?;
    d.set_item("file_count", stats.file_count)?;
    d.set_item("package_count", stats.package_count)?;
    Ok(d)
}

/// RAII lock guard holding an active reader/writer lease on an asset cache directory.
#[pyclass(name = "CacheLockGuard")]
pub struct PyCacheLockGuard {
    inner: std::sync::Mutex<Option<libmtk::CacheLockGuard>>,
    cache_dir: String,
    mode: &'static str,
    reason: String,
}

#[pymethods]
impl PyCacheLockGuard {
    /// Whether this guard is still holding the cache lock.
    #[getter]
    pub fn is_locked(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Canonical path of the locked cache directory.
    #[getter]
    pub fn cache_dir(&self) -> &str {
        &self.cache_dir
    }

    /// Lock mode: `"READING"` or `"WRITING"`.
    #[getter]
    pub fn mode(&self) -> &str {
        self.mode
    }

    /// Human-readable reason associated with this lock.
    #[getter]
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Explicitly releases the lock before garbage collection.
    pub fn release(&self) {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(guard);
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __exit__(
        &self,
        _exc_type: Option<Bound<'_, PyAny>>,
        _exc_val: Option<Bound<'_, PyAny>>,
        _exc_tb: Option<Bound<'_, PyAny>>,
    ) -> bool {
        self.release();
        false
    }

    fn __repr__(&self) -> String {
        format!(
            "<CacheLockGuard mode={} locked={} cache_dir='{}' reason='{}'>",
            self.mode,
            self.is_locked(),
            self.cache_dir,
            self.reason
        )
    }
}

/// Acquires a shared reader (`exclusive=False`) or exclusive writer (`exclusive=True`) lock on `cache_dir`.
#[pyfunction]
#[pyo3(signature = (cache_dir, exclusive=false, reason=""))]
pub fn acquire_cache_lock(
    py: Python<'_>,
    cache_dir: &str,
    exclusive: bool,
    reason: &str,
) -> PyResult<PyCacheLockGuard> {
    let dir_buf = std::path::PathBuf::from(cache_dir);
    let reason_owned = reason.to_string();
    let guard = py
        .detach(|| libmtk::acquire_cache_lock(&dir_buf, exclusive, reason_owned))
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

    let canonical = guard.cache_dir().to_string_lossy().into_owned();
    let mode = match guard.mode() {
        libmtk::CacheLockMode::Shared => "READING",
        libmtk::CacheLockMode::Exclusive => "WRITING",
    };
    let stored_reason = guard.reason().to_string();
    Ok(PyCacheLockGuard {
        inner: std::sync::Mutex::new(Some(guard)),
        cache_dir: canonical,
        mode,
        reason: stored_reason,
    })
}

/// Returns current lock state of `cache_dir` as `{"is_locked", "mode", "reason", "reader_count"}`.
#[pyfunction]
pub fn cache_lock_status<'py>(py: Python<'py>, cache_dir: &str) -> PyResult<Bound<'py, PyDict>> {
    let dir_buf = std::path::PathBuf::from(cache_dir);
    let status = py.detach(|| libmtk::cache_lock_status(&dir_buf));
    let d = PyDict::new(py);
    d.set_item("is_locked", status.is_locked)?;
    d.set_item("mode", status.mode)?;
    d.set_item("reason", status.reason)?;
    d.set_item("reader_count", status.reader_count)?;
    Ok(d)
}

/// Clears all files and subdirectories inside `cache_dir`, returning count of removed entries.
#[pyfunction]
pub fn clear_cache_dir(py: Python<'_>, cache_dir: &str) -> PyResult<usize> {
    let root = std::path::PathBuf::from(cache_dir);
    py.detach(|| libmtk::clear_cache_dir(&root))
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))
}

/// Enforces `max_bytes` disk budget on `cache_dir` using LRU (`mtime`) eviction.
#[pyfunction]
pub fn prune_cache_dir<'py>(
    py: Python<'py>,
    cache_dir: &str,
    max_bytes: u64,
) -> PyResult<Bound<'py, PyDict>> {
    let root = std::path::PathBuf::from(cache_dir);
    let stats = py
        .detach(|| libmtk::prune_cache_dir(&root, max_bytes))
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
    let d = PyDict::new(py);
    d.set_item("removed_packages", stats.removed_packages)?;
    d.set_item("removed_auxiliary_files", stats.removed_auxiliary_files)?;
    d.set_item("freed_bytes", stats.freed_bytes)?;
    d.set_item("remaining_bytes", stats.remaining_bytes)?;
    Ok(d)
}
