use pyo3::prelude::*;
use pyo3::types::PyDict;
use std::path::Path;

use mtk_resource::ResourcePackStack;

/// Reader and inspector for precompiled `.mtkcache` packages.
///
/// Lazily memoizes decoded models, atlas, biome resolver, colormaps, and CTM solver
/// inside Rust (`OnceLock`), so all DCC hosts get O(1) reuse without maintaining
/// per-asset global caches in Python.
#[pyclass(name = "AssetCache")]
pub struct PyAssetCache {
    pub(crate) inner: libmtk::AssetCacheReader,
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
        let reader = libmtk::AssetCacheReader::open(path)
            .map_err(|e| pyo3::exceptions::PyIOError::new_err(e.to_string()))?;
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

/// Evaluates asset cache readiness status against active configuration.
#[pyfunction]
pub fn evaluate_cache_status(
    py: Python<'_>,
    cache_dir: &str,
    stack_pack_count: usize,
    has_vanilla: bool,
    expected_fingerprint: &str,
) -> &'static str {
    let cdir = Path::new(cache_dir);
    py.detach(|| {
        libmtk::evaluate_cache_status(cdir, stack_pack_count, has_vanilla, expected_fingerprint)
    })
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
    let (has_vanilla, fingerprint, status, package_path) = py.detach(|| {
        let has_vanilla = pack_paths
            .iter()
            .any(|p| mtk_resource::path_provides_vanilla_client(Path::new(p)));
        let path_refs: Vec<&str> = pack_paths.iter().map(|s| s.as_str()).collect();
        let fp = ResourcePackStack::compute_fingerprint_from_paths(path_refs);
        let status = libmtk::evaluate_cache_status(&cdir, pack_paths.len(), has_vanilla, &fp);
        let pkg = libmtk::resolve_active_cache_package(&cdir, Some(&fp))
            .map(|p| p.to_string_lossy().into_owned());
        (has_vanilla, fp, status, pkg)
    });
    let d = PyDict::new(py);
    d.set_item("status", status)?;
    d.set_item("has_vanilla", has_vanilla)?;
    d.set_item("pack_count", pack_paths.len())?;
    d.set_item("fingerprint", fingerprint)?;
    d.set_item("package_path", package_path)?;
    Ok(d)
}

/// Returns cache directory statistics (total_bytes, file_count, package_count).
#[pyfunction]
pub fn cache_dir_stats<'py>(py: Python<'py>, cache_dir: &str) -> PyResult<Bound<'py, PyDict>> {
    let root = std::path::PathBuf::from(cache_dir);
    let (total_bytes, file_count, package_count) = py.detach(|| {
        let mut total_bytes: u64 = 0;
        let mut file_count: usize = 0;
        let mut package_count: usize = 0;
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if let Ok(meta) = entry.metadata() {
                        total_bytes = total_bytes.saturating_add(meta.len());
                        file_count += 1;
                        if path
                            .extension()
                            .map(|e| e.to_string_lossy().eq_ignore_ascii_case("mtkcache"))
                            .unwrap_or(false)
                        {
                            package_count += 1;
                        }
                    }
                }
            }
        }
        (total_bytes, file_count, package_count)
    });
    let d = PyDict::new(py);
    d.set_item("total_bytes", total_bytes)?;
    d.set_item("file_count", file_count)?;
    d.set_item("package_count", package_count)?;
    Ok(d)
}

/// Clears all files and subdirectories inside `cache_dir`, returning count of removed entries.
#[pyfunction]
pub fn clear_cache_dir(py: Python<'_>, cache_dir: &str) -> PyResult<usize> {
    let root = std::path::PathBuf::from(cache_dir);
    let removed = py.detach(|| -> usize {
        if !root.is_dir() {
            return 0;
        }
        let mut count = 0usize;
        if let Ok(rd) = std::fs::read_dir(&root) {
            for entry in rd.flatten() {
                let p = entry.path();
                let ok = if p.is_dir() {
                    std::fs::remove_dir_all(&p).is_ok()
                } else {
                    std::fs::remove_file(&p).is_ok()
                };
                if ok {
                    count += 1;
                }
            }
        }
        count
    });
    Ok(removed)
}
