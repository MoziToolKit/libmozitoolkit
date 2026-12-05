//! Material, Biome, and Colormap Python bindings (`BiomeResolver`).

pub mod biome;

pub use biome::*;

use std::collections::HashMap;

use mtk_material::BiomeResolver;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::resource::PyResourcePackStack;

/// Python wrapper for Rust BiomeResolver.
#[pyclass(name = "BiomeResolver")]
#[derive(Clone)]
pub struct PyBiomeResolver {
    pub(crate) inner: BiomeResolver,
}

fn py_dict_to_json_hashmap(
    py: Python<'_>,
    dict: &Bound<'_, pyo3::types::PyDict>,
) -> PyResult<HashMap<String, serde_json::Value>> {
    let json_module = py.import("json")?;
    let json_str: String = json_module.call_method1("dumps", (dict,))?.extract()?;
    let map: HashMap<String, serde_json::Value> = serde_json::from_str(&json_str)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    Ok(map)
}

#[pymethods]
impl PyBiomeResolver {
    #[new]
    #[pyo3(signature = (models=None))]
    pub fn new(py: Python<'_>, models: Option<Bound<'_, pyo3::types::PyDict>>) -> PyResult<Self> {
        let mut inner = mtk_material::BiomeResolver::new();
        if let Some(m) = models {
            let map = py_dict_to_json_hashmap(py, &m)?;
            inner.set_models(map);
        }
        Ok(Self { inner })
    }

    /// Load BiomeResolver from a JSON file path.
    #[staticmethod]
    pub fn from_file(file_path: &str) -> PyResult<Self> {
        let inner = mtk_material::BiomeResolver::from_file(file_path)
            .map_err(|e| pyo3::exceptions::PyIOError::new_err(e.to_string()))?;
        Ok(Self { inner })
    }

    /// Load block models from a ResourcePackStack.
    pub fn load_from_pack_stack(&mut self, stack: &PyResourcePackStack) -> PyResult<()> {
        self.inner
            .load_from_pack_stack(&stack.inner)
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        Ok(())
    }

    /// Resolve tint metadata for a single texture.
    #[pyo3(signature = (texture_name, block_name=None, tint_index=None))]
    pub fn get_tint_info(
        &self,
        py: Python<'_>,
        texture_name: &str,
        block_name: Option<&str>,
        tint_index: Option<i32>,
    ) -> PyResult<Py<PyAny>> {
        let info = self
            .inner
            .get_tint_info(texture_name, block_name, tint_index);
        let dict = PyDict::new(py);
        dict.set_item("tint_type", info.tint_type)?;
        dict.set_item("tint_category", info.tint_category)?;
        dict.set_item("tint_weight", info.tint_weight)?;
        dict.set_item("base_tint_weight", info.base_tint_weight)?;
        dict.set_item("overlay_tint_weight", info.overlay_tint_weight)?;
        dict.set_item("has_overlay", info.has_overlay)?;
        dict.set_item("overlay_texture", info.overlay_texture)?;
        dict.set_item("is_hardcoded", info.is_hardcoded)?;
        dict.set_item("hardcoded_color", info.hardcoded_color)?;
        dict.set_item("hardcoded_hex", info.hardcoded_hex)?;
        Ok(dict.into())
    }
}
