//! High-level reader for `.mtkscene` scene interchange packages.

use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyMemoryView};

use mtk_package::ScenePackageReader;
use mtk_voxel_storage::{CoordinateSystem, OriginAnchor, VoxelTransform};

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
    #[pyo3(signature = (origin_anchor=None, z_up=true))]
    pub fn unpack<'py>(
        &self,
        py: Python<'py>,
        origin_anchor: Option<[f32; 3]>,
        z_up: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let bundle = self
            .inner
            .unpack()
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

        let dict = PyDict::new(py);

        let pkg_anchor = bundle.metadata.origin_anchor;
        let meta_obj = PySceneMetadata {
            inner: bundle.metadata,
        };
        dict.set_item("metadata", meta_obj.to_dict(py)?)?;

        let transform = VoxelTransform {
            origin_anchor: OriginAnchor::from_fixed_option(origin_anchor.or(pkg_anchor)),
            coordinate_system: if z_up {
                CoordinateSystem::ZUpRightHanded
            } else {
                CoordinateSystem::Minecraft
            },
            selection_bounds: None,
        };
        let cloud = bundle.sparse_voxels.to_point_cloud(Some(&transform));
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
                warnings: Vec::new(),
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
    origin_anchor=None,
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
    origin_anchor: Option<[f32; 3]>,
    z_up: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let opts = libmtk::SceneLoadOptions {
        config: config.map(|c| c.inner.clone()),
        culler: Some(crate::shared_face_culler()),
        fallback_models: fallback_model_db.map(|db| db.inner.clone()),
        fallback_atlas: fallback_atlas.map(|a| &a.inner.address_map),
        fallback_painting_variants: fallback_atlas.and_then(|a| a.painting_variants.clone()),
        fallback_biome_resolver: fallback_biome_resolver.map(|r| r.inner.clone()),
        fallback_colormaps: fallback_colormaps.map(|c| c.inner.clone()),
        fallback_ctm_solver: fallback_ctm_solver.map(|s| s.inner.clone()),
        allow_host_fallback,
        enable_ctm,
        force,
        sections_only,
        num_threads: num_threads.or_else(|| config.and_then(|c| c.num_threads)),
        origin_anchor: origin_anchor.map(OriginAnchor::FixedWorld),
        z_up,
    };

    let loaded = py
        .detach(|| libmtk::load_and_mesh_scene_package(path, opts))
        .map_err(|e| match e {
            libmtk::MtkError::Io(err) => pyo3::exceptions::PyIOError::new_err(err.to_string()),
            libmtk::MtkError::Package(mtk_package::PackageError::Io(err)) => {
                pyo3::exceptions::PyIOError::new_err(err.to_string())
            }
            libmtk::MtkError::Validation(msg)
            | libmtk::MtkError::Package(mtk_package::PackageError::Validation(msg)) => {
                pyo3::exceptions::PyValueError::new_err(msg)
            }
            other => pyo3::exceptions::PyRuntimeError::new_err(other.to_string()),
        })?;

    let py_mesh = loaded.mesh.map(|mesh| crate::mesh::PyMeshData {
        inner: mesh,
        profile: loaded.mesh_profile,
        dynamic_entity_atlases: loaded.dynamic_entity_atlases,
        dynamic_entity_slots: loaded.dynamic_entity_slots,
        materials_are_slots: false,
        views: Default::default(),
    });
    let eff_atlas = loaded.atlas_mapping.map(|m| PyBakedAtlas {
        inner: mtk_texture::BakedAtlas {
            chunks: Vec::new(),
            address_map: m,
            warnings: Vec::new(),
        },
        banner_baker: None,
        painting_variants: loaded.painting_variants,
    });

    let dict = PyDict::new(py);
    let meta_obj = PySceneMetadata {
        inner: loaded.metadata,
    };
    dict.set_item("metadata", meta_obj.to_dict(py)?)?;
    dict.set_item("mesh_data", py_mesh)?;
    dict.set_item(
        "voxel_world",
        loaded
            .voxel_world
            .map(|w| crate::voxel::PyVoxelWorld { inner: w }),
    )?;
    dict.set_item(
        "point_cloud",
        PyVoxelPointCloud {
            inner: loaded.point_cloud,
            views: Default::default(),
        },
    )?;
    dict.set_item(
        "storage",
        crate::voxel::PyVoxelStorage {
            inner: loaded.storage,
        },
    )?;
    dict.set_item(
        "models",
        loaded.models.map(|db| PyBakedModelDatabase { inner: db }),
    )?;
    dict.set_item("atlas", eff_atlas)?;
    dict.set_item(
        "biome_resolver",
        loaded
            .biome_resolver
            .map(|r| crate::material::PyBiomeResolver { inner: r }),
    )?;
    dict.set_item(
        "colormaps",
        loaded
            .colormaps
            .map(|c| crate::material::PyVanillaColormaps { inner: c }),
    )?;
    dict.set_item(
        "ctm_solver",
        loaded
            .ctm_solver
            .map(|s| crate::ctm::PyCtmSolver { inner: s }),
    )?;
    dict.set_item("dynamic_entity_slots", loaded.pkg_dynamic_entity_slots)?;
    dict.set_item(
        "reader",
        PyScenePackageReader {
            inner: loaded.reader,
            package_path: path.to_string(),
        },
    )?;
    dict.set_item("degraded", loaded.degraded)?;
    dict.set_item("mesher_ms", loaded.mesher_ms)?;
    dict.set_item(
        "resolved_origin_anchor",
        (
            loaded.resolved_origin_anchor[0] as f64,
            loaded.resolved_origin_anchor[1] as f64,
            loaded.resolved_origin_anchor[2] as f64,
        ),
    )?;
    Ok(dict)
}
