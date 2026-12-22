//! Scene interchange package export bindings.

use std::collections::HashMap;

use pyo3::prelude::*;
use pyo3::types::PyBytes;

use mtk_package::{export_scene_package_from_cache, PackageError, SceneCacheExportOptions};

use super::metadata::PySceneMetadata;
use crate::point_cloud::PyVoxelPointCloud;
use crate::resource::PyAssetCache;

/// End-to-end exporter: builds Scene Mini-Atlas, remaps UVs, tree-shakes models, and writes `.mtkscene`.
#[pyfunction]
#[pyo3(signature = (
    output_path,
    point_cloud,
    asset_cache,
    max_atlas_size=2048,
    mip_level=0,
    dynamic_entity_atlases=None,
    dynamic_entity_slots=None,
    ctm_solver=None,
    enable_ctm=None,
    origin_anchor=None
))]
pub fn export_scene_package<'py>(
    py: Python<'py>,
    output_path: &str,
    point_cloud: &PyVoxelPointCloud,
    asset_cache: &mut PyAssetCache,
    max_atlas_size: u32,
    mip_level: u32,
    dynamic_entity_atlases: Option<HashMap<u16, Bound<'py, PyBytes>>>,
    dynamic_entity_slots: Option<HashMap<String, (u16, u16)>>,
    ctm_solver: Option<&crate::ctm::PyCtmSolver>,
    enable_ctm: Option<bool>,
    origin_anchor: Option<[f32; 3]>,
) -> PyResult<PySceneMetadata> {
    let owned_atlases: Option<HashMap<u16, Vec<u8>>> = dynamic_entity_atlases.map(|map| {
        map.into_iter()
            .map(|(k, bytes)| (k, bytes.as_bytes().to_vec()))
            .collect()
    });
    let ctm_rules_owned = ctm_solver.map(|s| s.inner.rules.clone());
    let cloud = point_cloud.inner.clone();
    let out_path = output_path.to_string();

    let result = py
        .detach(|| {
            export_scene_package_from_cache(
                out_path,
                &cloud,
                &mut asset_cache.inner,
                SceneCacheExportOptions {
                    max_atlas_size,
                    mip_level,
                    dynamic_entity_atlases: owned_atlases.as_ref(),
                    dynamic_entity_slots: dynamic_entity_slots.as_ref(),
                    ctm_rules: ctm_rules_owned.as_deref(),
                    enable_ctm,
                    origin_anchor,
                },
            )
        })
        .map_err(|e| match e {
            PackageError::Validation(msg) => pyo3::exceptions::PyValueError::new_err(msg),
            PackageError::Voxel(err) => pyo3::exceptions::PyValueError::new_err(err.to_string()),
            PackageError::Io(err) => pyo3::exceptions::PyIOError::new_err(err.to_string()),
            other => pyo3::exceptions::PyRuntimeError::new_err(other.to_string()),
        })?;

    Ok(PySceneMetadata {
        inner: result.metadata,
    })
}
