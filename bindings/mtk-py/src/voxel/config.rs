//! MesherConfig Python bindings.

use crate::material::{PyBiomeResolver, PyVanillaColormaps};
use crate::texture::PyBakedAtlas;
use mtk_voxel::MesherConfig;
use mtk_voxel_storage::{CoordinateSystem, OriginAnchor};
use pyo3::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Mesher generation configuration.
#[pyclass(name = "MesherConfig")]
#[derive(Debug, Clone)]
pub struct PyMesherConfig {
    pub(crate) inner: MesherConfig,
    pub(crate) num_threads: Option<usize>,
    /// Banner baker is a host concern: it is handed to the world's block-entity texture
    /// provider, not to the mesher config.
    pub(crate) banner_baker: Option<Arc<mtk_texture::BannerBaker>>,
    /// Whether outbound network requests (e.g. online player skin fetching) are permitted.
    pub(crate) allow_network: bool,
}

impl Default for PyMesherConfig {
    fn default() -> Self {
        Self {
            inner: MesherConfig::default(),
            num_threads: None,
            banner_baker: None,
            allow_network: true,
        }
    }
}

#[pymethods]
impl PyMesherConfig {
    #[new]
    #[pyo3(signature = (enable_ao=true, mesh_fluids=true, z_up_coordinates=true, origin_anchor=None, weld_mode="manifold", num_threads=None, atlas=None, biome_resolver=None, custom_aliases=None, enable_alternate_blocks=true, enable_random_offsets=true, ctm_solver=None, enable_animated_textures=true, colormaps=None, unknown_block_strategy=None, smooth_biome_blend=true, coordinate_system=None, allow_network=true, enable_greedy_meshing=true, deduplicate_coplanar_faces=true))]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        enable_ao: bool,
        mesh_fluids: bool,
        z_up_coordinates: bool,
        origin_anchor: Option<[f32; 3]>,
        weld_mode: &str,
        num_threads: Option<usize>,
        atlas: Option<&PyBakedAtlas>,
        biome_resolver: Option<&PyBiomeResolver>,
        custom_aliases: Option<HashMap<String, Vec<String>>>,
        enable_alternate_blocks: bool,
        enable_random_offsets: bool,
        ctm_solver: Option<&crate::ctm::PyCtmSolver>,
        enable_animated_textures: bool,
        colormaps: Option<&PyVanillaColormaps>,
        unknown_block_strategy: Option<&str>,
        smooth_biome_blend: bool,
        coordinate_system: Option<&str>,
        allow_network: bool,
        enable_greedy_meshing: bool,
        deduplicate_coplanar_faces: bool,
    ) -> PyResult<Self> {
        let parsed_weld_mode = mtk_core::WeldMode::from_str_name(weld_mode).ok_or_else(|| {
            pyo3::exceptions::PyValueError::new_err(format!(
                "Invalid weld_mode '{}', expected 'manifold', 'per_vertex', or 'none'",
                weld_mode
            ))
        })?;
        let strategy = match unknown_block_strategy {
            Some("IGNORE_AS_AIR") | Some("ignore_as_air") | Some("air") => {
                mtk_voxel::UnknownBlockStrategy::IgnoreAsAir
            }
            _ => mtk_voxel::UnknownBlockStrategy::FallbackCube,
        };
        let coord_sys = if let Some(sys) = coordinate_system {
            match sys.to_ascii_lowercase().as_str() {
                "minecraft" => CoordinateSystem::Minecraft,
                "y_up" => CoordinateSystem::YUpRightHanded,
                "z_up" => CoordinateSystem::ZUpRightHanded,
                other => {
                    return Err(pyo3::exceptions::PyValueError::new_err(format!(
                        "Invalid coordinate_system '{}', expected 'z_up', 'minecraft', or 'y_up'",
                        other
                    )));
                }
            }
        } else if z_up_coordinates {
            CoordinateSystem::ZUpRightHanded
        } else {
            CoordinateSystem::Minecraft
        };
        let config = MesherConfig {
            enable_ao,
            mesh_fluids,
            origin_anchor: OriginAnchor::from_fixed_option(origin_anchor),
            weld_mode: parsed_weld_mode,
            coordinate_system: coord_sys,
            atlas_address_map: atlas.map(|a| Arc::new(a.inner.address_map.clone())),
            painting_variants: atlas.and_then(|a| a.painting_variants.clone()),
            biome_resolver: biome_resolver.map(|r| Arc::new(r.inner.clone())),
            custom_aliases: custom_aliases.map(Arc::new),
            enable_alternate_blocks,
            enable_random_offsets,
            ctm_solver: ctm_solver.map(|s| s.inner.clone()),
            enable_animated_textures,
            colormaps: colormaps.map(|c| c.inner.clone()),
            unknown_block_strategy: strategy,
            smooth_biome_blend,
            enable_greedy_meshing,
            deduplicate_coplanar_faces,
            ..Default::default()
        };
        Ok(Self {
            inner: config,
            num_threads,
            banner_baker: atlas.and_then(|a| a.banner_baker.clone()),
            allow_network,
        })
    }

    /// Sets or clears colormaps.
    pub fn set_colormaps(&mut self, colormaps: Option<&PyVanillaColormaps>) {
        self.inner.colormaps = colormaps.map(|c| c.inner.clone());
    }

    /// Sets or clears the CTM solver for connected textures.
    pub fn set_ctm_solver(&mut self, solver: Option<&crate::ctm::PyCtmSolver>) {
        self.inner.ctm_solver = solver.map(|s| s.inner.clone());
    }

    #[getter]
    pub fn enable_ao(&self) -> bool {
        self.inner.enable_ao
    }

    #[getter]
    pub fn mesh_fluids(&self) -> bool {
        self.inner.mesh_fluids
    }

    /// Returns the fixed world-space origin anchor `(x, y, z)`, or `None` when using dynamic
    /// bounds bottom-center.
    #[getter]
    pub fn origin_anchor(&self) -> Option<(f32, f32, f32)> {
        self.inner
            .origin_anchor
            .fixed_world()
            .map(|a| (a[0], a[1], a[2]))
    }

    #[setter]
    pub fn set_origin_anchor(&mut self, value: Option<[f32; 3]>) {
        self.inner.origin_anchor = OriginAnchor::from_fixed_option(value);
    }

    /// Resolves the active origin anchor in Minecraft world coordinates `(x, y, z)`.
    /// Optional `bounds` is `(min_x, min_y, min_z, size_x, size_y, size_z)` used when
    /// `origin_anchor` is `None` (bounds bottom-center).
    #[pyo3(signature = (bounds=None))]
    pub fn resolved_origin_anchor(&self, bounds: Option<[i32; 6]>) -> (f64, f64, f64) {
        let sel = bounds
            .map(|b| ([b[0], b[1], b[2]], [b[3], b[4], b[5]]))
            .or(self.inner.selection_bounds);
        let a = self.inner.origin_anchor.resolve(sel);
        (a[0] as f64, a[1] as f64, a[2] as f64)
    }

    #[getter]
    pub fn weld_mode(&self) -> &'static str {
        self.inner.weld_mode.as_str()
    }

    #[setter]
    pub fn set_weld_mode(&mut self, value: &str) -> PyResult<()> {
        self.inner.weld_mode = mtk_core::WeldMode::from_str_name(value).ok_or_else(|| {
            pyo3::exceptions::PyValueError::new_err(format!(
                "Invalid weld_mode '{value}', expected 'manifold', 'per_vertex', or 'none'"
            ))
        })?;
        Ok(())
    }

    #[getter]
    pub fn enable_animated_textures(&self) -> bool {
        self.inner.enable_animated_textures
    }

    #[getter]
    pub fn z_up_coordinates(&self) -> bool {
        matches!(
            self.inner.coordinate_system,
            CoordinateSystem::ZUpRightHanded
        )
    }

    #[getter]
    pub fn coordinate_system(&self) -> &'static str {
        match self.inner.coordinate_system {
            CoordinateSystem::Minecraft => "minecraft",
            CoordinateSystem::ZUpRightHanded => "z_up",
            CoordinateSystem::YUpRightHanded => "y_up",
        }
    }

    #[getter]
    pub fn unknown_block_strategy(&self) -> &'static str {
        match self.inner.unknown_block_strategy {
            mtk_voxel::UnknownBlockStrategy::FallbackCube => "FALLBACK_CUBE",
            mtk_voxel::UnknownBlockStrategy::IgnoreAsAir => "IGNORE_AS_AIR",
        }
    }

    #[setter]
    pub fn set_unknown_block_strategy(&mut self, strategy: &str) {
        self.inner.unknown_block_strategy = match strategy {
            "IGNORE_AS_AIR" | "ignore_as_air" | "air" => {
                mtk_voxel::UnknownBlockStrategy::IgnoreAsAir
            }
            _ => mtk_voxel::UnknownBlockStrategy::FallbackCube,
        };
    }

    #[getter]
    pub fn smooth_biome_blend(&self) -> bool {
        self.inner.smooth_biome_blend
    }

    #[setter]
    pub fn set_smooth_biome_blend(&mut self, enabled: bool) {
        self.inner.smooth_biome_blend = enabled;
    }

    #[getter]
    pub fn enable_greedy_meshing(&self) -> bool {
        self.inner.enable_greedy_meshing
    }

    #[setter]
    pub fn set_enable_greedy_meshing(&mut self, enabled: bool) {
        self.inner.enable_greedy_meshing = enabled;
    }

    #[getter]
    pub fn deduplicate_coplanar_faces(&self) -> bool {
        self.inner.deduplicate_coplanar_faces
    }

    #[setter]
    pub fn set_deduplicate_coplanar_faces(&mut self, enabled: bool) {
        self.inner.deduplicate_coplanar_faces = enabled;
    }

    #[getter]
    pub fn allow_network(&self) -> bool {
        self.allow_network
    }

    #[setter]
    pub fn set_allow_network(&mut self, value: bool) {
        self.allow_network = value;
    }

    /// Transforms a 3D coordinate in Minecraft world space to local target coordinates.
    pub fn transform_position(&self, x: f64, y: f64, z: f64) -> (f64, f64, f64) {
        let p = self
            .inner
            .transform_position(glam::Vec3::new(x as f32, y as f32, z as f32));
        (p.x as f64, p.y as f64, p.z as f64)
    }

    /// Transforms a 3D local target coordinate back to Minecraft world space.
    pub fn inverse_transform_position(&self, x: f64, y: f64, z: f64) -> (f64, f64, f64) {
        let p = self
            .inner
            .inverse_transform_position(glam::Vec3::new(x as f32, y as f32, z as f32));
        (p.x as f64, p.y as f64, p.z as f64)
    }

    /// Transforms a direction vector according to this config's coordinate system.
    pub fn transform_direction(&self, dx: f32, dy: f32, dz: f32) -> (f32, f32, f32) {
        let d = self.inner.transform_direction(glam::Vec3::new(dx, dy, dz));
        (d.x, d.y, d.z)
    }

    /// Transforms a direction vector from local target space back to Minecraft space.
    pub fn inverse_transform_direction(&self, dx: f32, dy: f32, dz: f32) -> (f32, f32, f32) {
        let d = self
            .inner
            .inverse_transform_direction(glam::Vec3::new(dx, dy, dz));
        (d.x, d.y, d.z)
    }

    #[getter]
    pub fn num_threads(&self) -> Option<usize> {
        self.num_threads
    }

    fn __repr__(&self) -> String {
        format!(
            "<MesherConfig ao={} fluids={} anchor={:?} weld_mode={} greedy={} ctm={} coord={:?} threads={:?}>",
            self.inner.enable_ao,
            self.inner.mesh_fluids,
            self.inner.origin_anchor,
            self.inner.weld_mode.as_str(),
            self.inner.enable_greedy_meshing,
            self.inner.ctm_solver.is_some(),
            self.inner.coordinate_system,
            self.num_threads
        )
    }
}
