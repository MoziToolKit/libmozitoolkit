//! # `mtk-py` Minecraft Resource Pack Binding
//!
//! Exposes layered resource pack loading and asset discovery to Python.

use pyo3::prelude::*;
use pyo3::types::PyDict;
use std::path::Path;

#[cfg(feature = "zip")]
use mtk_resource::ZipPack;
use mtk_resource::{DirectoryPack, ResourcePackStack};

use crate::progress::PyProgressCallback;
use crate::threading::run_detached;

/// Python wrapper for layered Minecraft resource packs (`ResourcePackStack`).
#[pyclass(name = "ResourcePackStack")]
#[derive(Default)]
pub struct PyResourcePackStack {
    pub(crate) inner: ResourcePackStack,
}

#[pymethods]
impl PyResourcePackStack {
    #[new]
    pub fn new() -> Self {
        Self {
            inner: ResourcePackStack::new(),
        }
    }

    /// Adds a folder/directory resource pack to the stack.
    #[pyo3(signature = (path, name=None))]
    pub fn add_directory_pack(&mut self, path: &str, name: Option<&str>) -> PyResult<bool> {
        let p = Path::new(path);
        if !p.exists() || !p.is_dir() {
            return Err(pyo3::exceptions::PyFileNotFoundError::new_err(format!(
                "Directory does not exist: {}",
                path
            )));
        }
        let pack_name = name.unwrap_or(path);
        let pack = DirectoryPack::new(pack_name, p);
        self.inner.append_pack(Box::new(pack));
        Ok(true)
    }

    /// Adds a `.zip` or `.jar` archive resource pack to the stack.
    pub fn add_zip_pack(&mut self, path: &str) -> PyResult<bool> {
        #[cfg(feature = "zip")]
        {
            let p = Path::new(path);
            if !p.exists() || !p.is_file() {
                return Err(pyo3::exceptions::PyFileNotFoundError::new_err(format!(
                    "ZIP archive file does not exist: {}",
                    path
                )));
            }
            let pack = ZipPack::from_file(path, p)
                .map_err(|e| pyo3::exceptions::PyIOError::new_err(e.to_string()))?;
            self.inner.append_pack(Box::new(pack));
            Ok(true)
        }
        #[cfg(not(feature = "zip"))]
        {
            let _ = path;
            Err(pyo3::exceptions::PyNotImplementedError::new_err(
                "ZIP support was not compiled in this build of mtk-py",
            ))
        }
    }

    /// Returns the number of loaded resource packs in the stack.
    pub fn get_pack_count(&self) -> usize {
        self.inner.len()
    }

    /// Returns true if the stack contains at least one pack providing vanilla minecraft client assets.
    pub fn has_vanilla_client_base(&self) -> bool {
        self.inner.has_vanilla_client_base()
    }

    /// Computes a deterministic fingerprint string for the active resource pack stack configuration.
    pub fn compute_stack_fingerprint(&self) -> String {
        self.inner.compute_stack_fingerprint()
    }

    /// Builds an indexed `CtmSolver` containing all active CTM rules loaded in this stack.
    pub fn build_ctm_solver(&self) -> PyResult<crate::ctm::PyCtmSolver> {
        Ok(crate::ctm::PyCtmSolver {
            inner: std::sync::Arc::new(
                self.inner
                    .build_ctm_solver()
                    .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?,
            ),
        })
    }

    /// Returns the number of CTM rules discovered across all active packs in the stack.
    pub fn get_ctm_rule_count(&self) -> PyResult<usize> {
        self.inner
            .load_ctm_rules()
            .map(|rules| rules.len())
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))
    }

    fn __repr__(&self) -> String {
        format!("<ResourcePackStack packs={}>", self.inner.len())
    }
}

/// Result of full-scale asset precompilation.
#[pyclass(name = "PrecompileResult")]
#[derive(Debug, Clone)]
pub struct PyPrecompileResult {
    #[pyo3(get)]
    pub success: bool,
    #[pyo3(get)]
    pub pack_count: usize,
    #[pyo3(get)]
    pub atlas_chunks: usize,
    #[pyo3(get)]
    pub baked_models: usize,
    #[pyo3(get)]
    pub fingerprint: String,
    #[pyo3(get)]
    pub package_path: String,
    #[pyo3(get)]
    pub cache_dir: String,
    #[pyo3(get)]
    pub warnings: Vec<String>,
    pub profile: Option<mtk_core::ExecutionProfile>,
}

#[pymethods]
impl PyPrecompileResult {
    /// Execution profile detailing prebake step durations.
    #[getter]
    pub fn profile(&self) -> Option<crate::profile::PyExecutionProfile> {
        self.profile.clone().map(Into::into)
    }

    fn __repr__(&self) -> String {
        format!(
            "<PrecompileResult packs={} atlas_chunks={} models={} warnings={} package='{}'>",
            self.pack_count,
            self.atlas_chunks,
            self.baked_models,
            self.warnings.len(),
            self.package_path
        )
    }
}

/// Reader and inspector for precompiled `.mtkcache` packages.
#[pyclass(name = "AssetCache")]
pub struct PyAssetCache {
    pub(crate) inner: libmtk::AssetCacheReader,
    package_path: String,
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

    /// Loads baked model database directly from package.
    pub fn load_models(&self) -> PyResult<crate::model::PyBakedModelDatabase> {
        let db = self
            .inner
            .load_models()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        Ok(crate::model::PyBakedModelDatabase {
            inner: std::sync::Arc::new(db),
        })
    }

    /// Loads baked atlas address map directly from package.
    pub fn load_atlas(&self) -> PyResult<crate::texture::PyBakedAtlas> {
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
        Ok(crate::texture::PyBakedAtlas {
            inner: mtk_texture::BakedAtlas {
                chunks: Vec::new(),
                address_map: map,
                skipped_animations: Vec::new(),
            },
            banner_baker,
            painting_variants,
        })
    }

    /// Loads biome resolver directly from package.
    pub fn load_biome_resolver(&self) -> PyResult<crate::material::PyBiomeResolver> {
        let resolver = self
            .inner
            .load_biome_resolver()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        Ok(crate::material::PyBiomeResolver { inner: resolver })
    }

    /// Loads colormaps from the asset cache package.
    pub fn load_colormaps(&self) -> PyResult<Option<crate::material::PyVanillaColormaps>> {
        let cms = self
            .inner
            .load_colormaps()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        Ok(cms.map(|c| crate::material::PyVanillaColormaps { inner: c }))
    }

    /// Returns whether this asset cache carries packaged CTM rules.
    pub fn has_ctm_rules(&self) -> bool {
        self.inner.package_reader().has_chunk("ctm/rules")
    }

    /// Loads CTM solver directly from package if CTM rules are present.
    pub fn load_ctm_solver(&self) -> PyResult<Option<crate::ctm::PyCtmSolver>> {
        let solver = self
            .inner
            .load_ctm_solver()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        Ok(solver.map(|s| crate::ctm::PyCtmSolver {
            inner: std::sync::Arc::new(s),
        }))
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

/// Executes unified end-to-end asset precompilation directly to persistent cache folder.
///
/// Releases Python GIL during multi-threaded baking, re-acquiring for progress callbacks.
#[pyfunction]
#[pyo3(signature = (stack, cache_dir, atlas_category="blocks", max_atlas_width=4096, max_atlas_height=4096, compile_atlas=true, compile_models=true, num_threads=None, callback=None, resolver_overrides_json=None))]
pub fn precompile_all_assets<'py>(
    py: Python<'py>,
    stack: &PyResourcePackStack,
    cache_dir: &str,
    atlas_category: &str,
    max_atlas_width: u32,
    max_atlas_height: u32,
    compile_atlas: bool,
    compile_models: bool,
    num_threads: Option<usize>,
    callback: Option<Py<PyAny>>,
    resolver_overrides_json: Option<&str>,
) -> PyResult<PyPrecompileResult> {
    let resolver_overrides = match resolver_overrides_json {
        Some(json) => Some(
            mtk_material::parse_overrides(json)
                .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?,
        ),
        None => None,
    };
    let cfg = libmtk::PrecompileConfig {
        max_atlas_width,
        max_atlas_height,
        atlas_category: atlas_category.to_string(),
        compile_atlas,
        compile_models,
        num_threads,
        resolver_overrides,
    };

    let progress_cb = callback.as_ref().map(PyProgressCallback::new);
    let on_progress = progress_cb
        .as_ref()
        .map(PyProgressCallback::as_core_callback);
    let progress_ref: Option<mtk_core::ProgressCallback<'_>> = on_progress.as_deref();

    let res = run_detached(py, || {
        libmtk::precompile_all_assets_with_progress(&stack.inner, cache_dir, &cfg, progress_ref)
    })
    .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

    Ok(PyPrecompileResult {
        success: res.success,
        pack_count: res.pack_count,
        atlas_chunks: res.atlas_chunks,
        baked_models: res.baked_models,
        fingerprint: res.fingerprint,
        package_path: res.package_path,
        cache_dir: res.cache_dir,
        warnings: res.warnings,
        profile: res.profile,
    })
}

/// Computes the stack fingerprint from pack paths without loading any archive.
///
/// Stats each path (directories are walked, archives contribute their size and mtime), so an
/// in-place edit invalidates the cache. Must be called with the same strings the stack is built
/// from; `ResourcePackStack::compute_stack_fingerprint` is the loaded-stack equivalent.
#[pyfunction]
pub fn compute_stack_fingerprint_from_paths(paths: Vec<String>) -> String {
    let path_refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
    ResourcePackStack::compute_fingerprint_from_paths(path_refs)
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

/// Probe a resource pack or client archive/folder and return metadata/classification dictionary.
#[pyfunction]
pub fn probe_pack<'py>(py: Python<'py>, path: &str) -> PyResult<Bound<'py, PyDict>> {
    let p = Path::new(path);
    let probe = py.detach(|| mtk_resource::probe_pack(p));

    let dict = PyDict::new(py);
    dict.set_item("kind", &probe.kind)?;
    dict.set_item("confidence", probe.confidence)?;
    dict.set_item("suggested_pack_type", probe.suggested_pack_type.as_deref())?;
    dict.set_item("evidence", probe.evidence)?;
    dict.set_item(
        "has_renderable_assets",
        probe.asset_summary.has_renderable_assets,
    )?;
    dict.set_item("has_block_assets", probe.asset_summary.has_block_assets)?;

    let details_json = serde_json::to_string(&probe.details)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    let json_mod = py.import("json")?;
    let details_dict = json_mod.call_method1("loads", (details_json,))?;
    dict.set_item("details", details_dict)?;

    dict.set_item("error", probe.error.as_deref())?;
    dict.set_item("entry_count", probe.entry_count)?;

    Ok(dict)
}

/// Validates whether a given path can serve as a vanilla client foundation.
#[pyfunction]
pub fn path_provides_vanilla_client(py: Python<'_>, path: &str) -> bool {
    let p = Path::new(path);
    py.detach(|| mtk_resource::path_provides_vanilla_client(p))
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
