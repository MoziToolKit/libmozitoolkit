//! High-level reader for `.mtkscene` scene interchange packages.

use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyMemoryView};

use libmtk::ScenePackageReader;
use mtk_voxel::{CoordinateSystem, MesherConfig};

use super::metadata::PySceneMetadata;
use crate::model::PyBakedModelDatabase;
use crate::point_cloud::PyVoxelPointCloud;
use crate::texture::PyBakedAtlas;

/// High-level reader for `.mtkscene` scene interchange packages.
#[pyclass(name = "ScenePackageReader")]
pub struct PyScenePackageReader {
    pub(crate) inner: ScenePackageReader,
    package_path: String,
}

#[pymethods]
impl PyScenePackageReader {
    /// Opens an `.mtkscene` package from a file path.
    #[staticmethod]
    pub fn open(path: &str) -> PyResult<Self> {
        let reader = ScenePackageReader::open_file(path)
            .map_err(|e| pyo3::exceptions::PyIOError::new_err(e.to_string()))?;
        Ok(Self {
            inner: reader,
            package_path: path.to_string(),
        })
    }

    /// Returns the global scene metadata.
    #[getter]
    pub fn metadata(&self) -> PySceneMetadata {
        PySceneMetadata {
            inner: self.inner.effective_metadata(),
        }
    }

    /// Unpacks all major scene components into a high-level dictionary in a single pass.
    #[pyo3(signature = (origin_centered=true, z_up=true))]
    pub fn unpack<'py>(
        &self,
        py: Python<'py>,
        origin_centered: bool,
        z_up: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let bundle = self
            .inner
            .unpack()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

        let dict = PyDict::new(py);

        let meta_obj = PySceneMetadata {
            inner: bundle.metadata,
        };
        dict.set_item("metadata", meta_obj.to_dict(py)?)?;

        let config = MesherConfig {
            origin_centered,
            coordinate_system: if z_up {
                CoordinateSystem::ZUpRightHanded
            } else {
                CoordinateSystem::Minecraft
            },
            ..Default::default()
        };
        let cloud = bundle.sparse_voxels.to_point_cloud(Some(&config));
        dict.set_item(
            "point_cloud",
            PyVoxelPointCloud {
                inner: cloud,
                views: Default::default(),
            },
        )?;

        let models_val: Option<PyBakedModelDatabase> =
            bundle.models.map(|d| PyBakedModelDatabase {
                inner: std::sync::Arc::new(d),
            });
        dict.set_item("models", models_val)?;

        let atlas_val: Option<PyBakedAtlas> = bundle.atlas_mapping.map(|m| PyBakedAtlas {
            inner: mtk_texture::BakedAtlas {
                chunks: Vec::new(),
                address_map: m,
                skipped_animations: Vec::new(),
            },
            banner_baker: None,
            painting_variants: bundle.painting_variants.map(std::sync::Arc::new),
        });
        dict.set_item("atlas", atlas_val)?;

        dict.set_item("atlas_mapping_json", bundle.atlas_mapping_json)?;
        dict.set_item("texture_names", bundle.texture_names)?;

        let resolver_val: Option<crate::material::PyBiomeResolver> = bundle
            .biome_resolver
            .map(|r| crate::material::PyBiomeResolver { inner: r });
        dict.set_item("biome_resolver", resolver_val)?;

        let colormaps_val: Option<crate::material::PyVanillaColormaps> = bundle
            .colormaps
            .map(|c| crate::material::PyVanillaColormaps { inner: c });
        dict.set_item("colormaps", colormaps_val)?;

        dict.set_item("dynamic_entity_slots", bundle.dynamic_entity_slots)?;

        let solver_val: Option<crate::ctm::PyCtmSolver> =
            bundle.ctm_solver.map(|s| crate::ctm::PyCtmSolver {
                inner: std::sync::Arc::new(s),
            });
        dict.set_item("ctm_solver", solver_val)?;

        Ok(dict)
    }

    /// Reads and decodes a texture chunk (PNG) directly in memory into RGBA8 bytes: `(width, height, memoryview)`.
    /// `flip_v`: If True (default True for Blender layout), flips rows vertically natively in Rust.
    #[pyo3(signature = (chunk_id, flip_v=true))]
    pub fn read_texture_rgba<'py>(
        &self,
        py: Python<'py>,
        chunk_id: &str,
        flip_v: bool,
    ) -> PyResult<(u32, u32, Bound<'py, PyMemoryView>)> {
        let buf = self
            .inner
            .read_texture_rgba_with_orientation(chunk_id, flip_v)
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let width = buf.width;
        let height = buf.height;
        let py_bytes = PyBytes::new(py, &buf.pixels);
        let memview = PyMemoryView::from(&py_bytes)?;
        Ok((width, height, memview))
    }

    /// Reads and decodes a texture chunk directly in memory into normalized float32 pixel memoryview: `(width, height, memoryview)`.
    /// `flip_v`: If True (default True for Blender layout), flips rows vertically natively in Rust.
    #[pyo3(signature = (chunk_id, flip_v=true))]
    pub fn read_texture_f32<'py>(
        &self,
        py: Python<'py>,
        chunk_id: &str,
        flip_v: bool,
    ) -> PyResult<(u32, u32, Bound<'py, PyMemoryView>)> {
        let (width, height, f32_pixels) = self
            .inner
            .read_texture_f32_with_orientation(chunk_id, flip_v)
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;
        let memview = crate::buffer::create_owned_f32_memoryview(py, f32_pixels)?;
        Ok((width, height, memview))
    }

    fn __repr__(&self) -> String {
        format!(
            "<ScenePackageReader path=\"{}\" voxels={}>",
            self.package_path,
            self.inner.metadata().voxel_count
        )
    }
}

/// Single-entrypoint Data-In / Data-Out `.mtkscene` loader and mesher.
///
/// Unpacks the package, validates completeness & unknown blocks, builds a `VoxelWorld`,
/// and returns a unified dictionary containing `mesh_data` (or `voxel_world` when
/// `sections_only=True`), `point_cloud`, `storage`, `metadata`, embedded assets, and `reader`.
#[pyfunction]
#[pyo3(signature = (
    path,
    config=None,
    fallback_model_db=None,
    fallback_atlas=None,
    fallback_biome_resolver=None,
    fallback_colormaps=None,
    fallback_ctm_solver=None,
    allow_host_fallback=false,
    enable_ctm=true,
    force=false,
    sections_only=false,
    num_threads=None,
    origin_centered=true,
    z_up=true
))]
#[allow(clippy::too_many_arguments)]
pub fn load_and_mesh_scene_package<'py>(
    py: Python<'py>,
    path: &str,
    config: Option<&crate::voxel::PyMesherConfig>,
    fallback_model_db: Option<&PyBakedModelDatabase>,
    fallback_atlas: Option<&PyBakedAtlas>,
    fallback_biome_resolver: Option<&crate::material::PyBiomeResolver>,
    fallback_colormaps: Option<&crate::material::PyVanillaColormaps>,
    fallback_ctm_solver: Option<&crate::ctm::PyCtmSolver>,
    allow_host_fallback: bool,
    enable_ctm: bool,
    force: bool,
    sections_only: bool,
    num_threads: Option<usize>,
    origin_centered: bool,
    z_up: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let reader = ScenePackageReader::open_file(path)
        .map_err(|e| pyo3::exceptions::PyIOError::new_err(e.to_string()))?;
    let bundle = reader
        .unpack()
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

    let mut degraded = false;
    let has_pkg_models = bundle.models.is_some();
    let has_pkg_atlas = bundle.atlas_mapping.is_some();
    if !has_pkg_models || !has_pkg_atlas {
        if !allow_host_fallback {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "Scene package '{}' is incomplete: missing required models or atlas chunks. Host fallback is disabled.",
                path
            )));
        }
        degraded = true;
    } else if bundle.biome_resolver.is_none() && allow_host_fallback {
        degraded = true;
    }

    let mut cfg = config.map(|c| c.inner.clone()).unwrap_or_default();
    cfg.origin_centered = origin_centered;
    cfg.coordinate_system = if z_up {
        CoordinateSystem::ZUpRightHanded
    } else {
        CoordinateSystem::Minecraft
    };

    let cloud = bundle.sparse_voxels.to_point_cloud(Some(&cfg));
    let storage = cloud.reconstruct_storage();

    let eff_models: Option<std::sync::Arc<mtk_model::BakedModelDatabase>> = bundle
        .models
        .map(std::sync::Arc::new)
        .or_else(|| {
            if allow_host_fallback {
                fallback_model_db.map(|db| db.inner.clone())
            } else {
                None
            }
        });

    let eff_atlas: Option<PyBakedAtlas> = bundle
        .atlas_mapping
        .map(|m| PyBakedAtlas {
            inner: mtk_texture::BakedAtlas {
                chunks: Vec::new(),
                address_map: m,
                skipped_animations: Vec::new(),
            },
            banner_baker: None,
            painting_variants: bundle.painting_variants.map(std::sync::Arc::new),
        })
        .or_else(|| {
            if allow_host_fallback {
                fallback_atlas.cloned()
            } else {
                None
            }
        });

    let eff_biome = bundle.biome_resolver.or_else(|| {
        if allow_host_fallback {
            fallback_biome_resolver.map(|r| r.inner.clone())
        } else {
            None
        }
    });

    let eff_colormaps = bundle.colormaps.or_else(|| {
        if allow_host_fallback {
            fallback_colormaps.map(|c| c.inner.clone())
        } else {
            None
        }
    });

    let eff_ctm: Option<std::sync::Arc<mtk_resource::CtmSolver>> = if enable_ctm {
        bundle
            .ctm_solver
            .map(std::sync::Arc::new)
            .or_else(|| {
                if allow_host_fallback {
                    fallback_ctm_solver.map(|s| s.inner.clone())
                } else {
                    None
                }
            })
    } else {
        None
    };

    if !force {
        let unknown = storage.scan_unknown_blocks(
            eff_models.as_deref(),
            eff_atlas.as_ref().map(|a| &a.inner.address_map),
            None,
        );
        if !unknown.is_empty() {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "Found {} unknown block(s) without models or textures: {}. To proceed with fallback cubes, set force=True.",
                unknown.len(),
                unknown.join(", ")
            )));
        }
    }

    if let Some(ref atlas_py) = eff_atlas {
        cfg.atlas_address_map = Some(std::sync::Arc::new(atlas_py.inner.address_map.clone()));
        if let Some(ref pv) = atlas_py.painting_variants {
            cfg.painting_variants = Some(pv.clone());
        }
    }
    if let Some(ref br) = eff_biome {
        cfg.biome_resolver = Some(std::sync::Arc::new(br.clone()));
    }
    if let Some(ref cm) = eff_colormaps {
        cfg.colormaps = Some(cm.clone());
    }
    if let Some(ref ctm) = eff_ctm {
        cfg.ctm_solver = Some(ctm.clone());
    }

    let threads = num_threads.or_else(|| config.and_then(|c| c.num_threads));
    let t_mesh = std::time::Instant::now();
    let pkg_dyn_slots = bundle.dynamic_entity_slots.clone();
    let (mesh_opt, world_opt, storage_out) = py
        .detach(|| -> Result<_, String> {
            let mut world = mtk_voxel::VoxelWorld::from_storage(
                storage,
                Some(cfg),
                Some(crate::cull::shared_face_culler()),
                eff_models.clone(),
            );
            world.num_threads = threads;
            if sections_only {
                world
                    .rebuild_sections_only(None)
                    .map_err(|e| e.to_string())?;
                let storage_clone = world.storage.clone();
                Ok((None, Some(world), storage_clone))
            } else {
                let mesh = world.rebuild_all().map_err(|e| e.to_string())?.clone();
                let (dyn_atlases, mut dyn_slots) = world.dynamic_entity_atlases_if_used();
                if dyn_slots.as_ref().map(|m| m.is_empty()).unwrap_or(true) {
                    if let Some(ref pkg_slots) = pkg_dyn_slots {
                        if !pkg_slots.is_empty() {
                            dyn_slots = Some(pkg_slots.clone());
                        }
                    }
                }
                let profile = world.last_profile.clone();
                let py_mesh = crate::mesh::PyMeshData {
                    inner: mesh,
                    profile,
                    dynamic_entity_atlases: dyn_atlases,
                    dynamic_entity_slots: dyn_slots,
                    materials_are_slots: false,
                    views: Default::default(),
                };
                Ok((Some(py_mesh), None, world.storage))
            }
        })
        .map_err(pyo3::exceptions::PyRuntimeError::new_err)?;
    let mesher_ms = t_mesh.elapsed().as_secs_f64() * 1000.0;

    let dict = PyDict::new(py);
    let meta_obj = PySceneMetadata {
        inner: bundle.metadata,
    };
    dict.set_item("metadata", meta_obj.to_dict(py)?)?;
    dict.set_item("mesh_data", mesh_opt)?;
    dict.set_item(
        "voxel_world",
        world_opt.map(|w| crate::voxel::PyVoxelWorld { inner: w }),
    )?;
    dict.set_item(
        "point_cloud",
        PyVoxelPointCloud {
            inner: cloud,
            views: Default::default(),
        },
    )?;
    dict.set_item(
        "storage",
        crate::voxel::PyVoxelStorage { inner: storage_out },
    )?;
    dict.set_item(
        "models",
        eff_models.map(|db| PyBakedModelDatabase { inner: db }),
    )?;
    dict.set_item("atlas", eff_atlas)?;
    dict.set_item(
        "biome_resolver",
        eff_biome.map(|r| crate::material::PyBiomeResolver { inner: r }),
    )?;
    dict.set_item(
        "colormaps",
        eff_colormaps.map(|c| crate::material::PyVanillaColormaps { inner: c }),
    )?;
    dict.set_item(
        "ctm_solver",
        eff_ctm.map(|s| crate::ctm::PyCtmSolver { inner: s }),
    )?;
    dict.set_item("dynamic_entity_slots", bundle.dynamic_entity_slots)?;
    dict.set_item(
        "reader",
        PyScenePackageReader {
            inner: reader,
            package_path: path.to_string(),
        },
    )?;
    dict.set_item("degraded", degraded)?;
    dict.set_item("mesher_ms", mesher_ms)?;
    Ok(dict)
}
