use pyo3::prelude::*;
use std::path::Path;

#[cfg(feature = "zip")]
use mtk_resource::ZipPack;
use mtk_resource::{DirectoryPack, ResourcePackStack};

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
