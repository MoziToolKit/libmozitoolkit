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
            Some(c) => Some(Py::new(py, crate::material::PyVanillaColormaps { inner: c })?),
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

/// Executes unified end-to-end asset precompilation directly to persistent cache folder.
///
/// Releases Python GIL during multi-threaded baking, re-acquiring for progress callbacks.
#[pyfunction]
#[pyo3(signature = (stack, cache_dir, atlas_category="blocks", max_atlas_width=4096, max_atlas_height=4096, compile_atlas=true, compile_models=true, num_threads=None, callback=None))]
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
) -> PyResult<PyPrecompileResult> {
    let cfg = libmtk::PrecompileConfig {
        max_atlas_width,
        max_atlas_height,
        atlas_category: atlas_category.to_string(),
        compile_atlas,
        compile_models,
        num_threads,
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

fn pack_probe_to_pydict<'py>(
    py: Python<'py>,
    probe: mtk_resource::PackProbe,
) -> PyResult<Bound<'py, PyDict>> {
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

fn instance_to_pydict<'py>(
    py: Python<'py>,
    inst: mtk_resource::launcher::DiscoveredInstance,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("name", inst.name)?;
    dict.set_item("launcher_kind", inst.launcher_kind)?;
    dict.set_item("isolation_mode", inst.isolation_mode)?;
    dict.set_item("game_dir", inst.game_dir.to_string_lossy().into_owned())?;
    dict.set_item("minecraft_version", inst.minecraft_version)?;
    dict.set_item("loader", inst.loader)?;
    dict.set_item(
        "client_jar",
        inst.client_jar.map(|p| p.to_string_lossy().into_owned()),
    )?;
    let packs_list = pyo3::types::PyList::empty(py);
    for p in inst.resource_packs {
        let pd = PyDict::new(py);
        pd.set_item("path", p.path.to_string_lossy().into_owned())?;
        pd.set_item("name", p.name)?;
        pd.set_item("enabled", p.enabled)?;
        pd.set_item("priority", p.priority)?;
        packs_list.append(pd)?;
    }
    dict.set_item("resource_packs", packs_list)?;

    let mods_list = pyo3::types::PyList::empty(py);
    for m in inst.mods {
        let md = PyDict::new(py);
        md.set_item("path", m.path.to_string_lossy().into_owned())?;
        md.set_item("name", m.name)?;
        md.set_item("enabled", m.enabled)?;
        mods_list.append(md)?;
    }
    dict.set_item("mods", mods_list)?;

    let skipped_list = pyo3::types::PyList::empty(py);
    for m in inst.skipped_functional_mods {
        let md = PyDict::new(py);
        md.set_item("path", m.path.to_string_lossy().into_owned())?;
        md.set_item("name", m.name)?;
        md.set_item("enabled", m.enabled)?;
        skipped_list.append(md)?;
    }
    dict.set_item("skipped_functional_mods", skipped_list)?;
    dict.set_item("icon_key", inst.icon_key)?;
    dict.set_item("extra", inst.extra)?;
    dict.set_item(
        "custom_source_dir",
        inst.custom_source_dir
            .map(|p| p.to_string_lossy().into_owned()),
    )?;
    Ok(dict)
}

/// Probe a resource pack or client archive/folder and return metadata/classification dictionary.
#[pyfunction]
pub fn probe_pack<'py>(py: Python<'py>, path: &str) -> PyResult<Bound<'py, PyDict>> {
    let p = Path::new(path);
    let probe = py.detach(|| mtk_resource::probe_pack(p));
    pack_probe_to_pydict(py, probe)
}

/// Probe a batch of resource packs / mod JARs in parallel via Rayon.
#[pyfunction]
pub fn probe_packs_batch<'py>(
    py: Python<'py>,
    paths: Vec<String>,
) -> PyResult<Bound<'py, pyo3::types::PyList>> {
    let path_bufs: Vec<std::path::PathBuf> = paths.into_iter().map(std::path::PathBuf::from).collect();
    let probes = py.detach(|| mtk_resource::launcher::probe_packs_batch(&path_bufs));
    let list = pyo3::types::PyList::empty(py);
    for probe in probes {
        list.append(pack_probe_to_pydict(py, probe)?)?;
    }
    Ok(list)
}

/// Scans Minecraft launcher installations (Official, Prism, MultiMC, HMCL, PCL, Modrinth, CurseForge)
/// plus optional custom directories, returning normalized instance dicts.
#[pyfunction]
#[pyo3(signature = (custom_dirs=None, search_roots=None))]
pub fn scan_minecraft_instances<'py>(
    py: Python<'py>,
    custom_dirs: Option<Vec<String>>,
    search_roots: Option<std::collections::HashMap<String, Vec<String>>>,
) -> PyResult<Bound<'py, pyo3::types::PyList>> {
    let cdirs: Vec<std::path::PathBuf> = custom_dirs
        .unwrap_or_default()
        .into_iter()
        .map(std::path::PathBuf::from)
        .collect();
    let roots_map: Option<std::collections::HashMap<String, Vec<std::path::PathBuf>>> =
        search_roots.map(|m| {
            m.into_iter()
                .map(|(k, v)| (k, v.into_iter().map(std::path::PathBuf::from).collect()))
                .collect()
        });
    let instances =
        py.detach(|| mtk_resource::launcher::scan_all_instances(roots_map.as_ref(), &cdirs));
    let list = pyo3::types::PyList::empty(py);
    for inst in instances {
        list.append(instance_to_pydict(py, inst)?)?;
    }
    Ok(list)
}

/// Inspects a single user-supplied directory for Minecraft instances (Prism, Modrinth,
/// CurseForge, Official/HMCL/PCL, or standalone game folder).
#[pyfunction]
pub fn scan_custom_instance_dir<'py>(
    py: Python<'py>,
    path: &str,
) -> PyResult<Bound<'py, pyo3::types::PyList>> {
    let p = std::path::PathBuf::from(path);
    let instances = py.detach(|| mtk_resource::launcher::scan_custom_directory(&p));
    let list = pyo3::types::PyList::empty(py);
    for inst in instances {
        list.append(instance_to_pydict(py, inst)?)?;
    }
    Ok(list)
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
