//! # `mtk-py` Minecraft Resource Pack Binding
//!
//! Exposes layered resource pack loading, asset precompilation, `.mtkcache` reading,
//! and launcher/pack discovery to Python.

mod cache;
mod discovery;
mod stack;

pub use cache::{
    acquire_cache_lock, cache_dir_stats, cache_lock_status, clear_cache_dir,
    evaluate_stack_readiness, newest_cache_package, prune_cache_dir, resolve_active_cache_package,
    PyAssetCache, PyCacheLockGuard,
};
pub use discovery::{
    path_provides_vanilla_client, probe_pack, probe_packs_batch, scan_custom_instance_dir,
    scan_minecraft_instances,
};
pub use stack::PyResourcePackStack;

use pyo3::prelude::*;

use mtk_resource::ResourcePackStack;

use crate::progress::PyProgressCallback;
use crate::threading::run_detached;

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
    #[pyo3(get)]
    pub pruned_packages: usize,
    #[pyo3(get)]
    pub pruned_bytes: u64,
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

/// Executes unified end-to-end asset precompilation directly to persistent cache folder.
///
/// Releases Python GIL during multi-threaded baking, re-acquiring for progress callbacks.
#[pyfunction]
#[pyo3(signature = (stack, cache_dir, atlas_category="blocks", max_atlas_width=4096, max_atlas_height=4096, compile_atlas=true, compile_models=true, num_threads=None, callback=None, max_cache_size_mb=libmtk::DEFAULT_MAX_CACHE_SIZE_MB))]
#[allow(clippy::too_many_arguments)]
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
    max_cache_size_mb: u64,
) -> PyResult<PyPrecompileResult> {
    let cfg = libmtk::PrecompileConfig {
        max_atlas_width,
        max_atlas_height,
        atlas_category: atlas_category.to_string(),
        compile_atlas,
        compile_models,
        num_threads,
        max_cache_size_mb,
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
        pruned_packages: res.pruned_packages,
        pruned_bytes: res.pruned_bytes,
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
