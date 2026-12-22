//! High-level `.mtkscene` loading, asset fallback resolution, validation, and meshing pipeline.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use mtk_core::{ExecutionProfile, ExecutionProfiler, MeshData};
use mtk_ctm::CtmSolver;
use mtk_cull::FaceCuller;
use mtk_material::{BiomeResolver, VanillaColormaps};
use mtk_model::BakedModelDatabase;
use mtk_package::{PackageManifest, ScenePackageReader};
use mtk_texture::AtlasAddressMap;
use mtk_voxel::{MesherConfig, VoxelWorld};
use mtk_voxel_storage::{CoordinateSystem, OriginAnchor, VoxelPointCloud, VoxelStorage};

use crate::MtkError;

/// Configuration and optional host fallbacks for [`load_and_mesh_scene_package`].
pub struct SceneLoadOptions<'a> {
    pub config: Option<MesherConfig>,
    pub culler: Option<FaceCuller>,
    pub fallback_models: Option<Arc<BakedModelDatabase>>,
    pub fallback_atlas: Option<&'a AtlasAddressMap>,
    pub fallback_painting_variants: Option<Arc<HashMap<String, (u8, u8, String)>>>,
    pub fallback_biome_resolver: Option<BiomeResolver>,
    pub fallback_colormaps: Option<Arc<VanillaColormaps>>,
    pub fallback_ctm_solver: Option<Arc<CtmSolver>>,
    pub allow_host_fallback: bool,
    pub enable_ctm: bool,
    pub force: bool,
    pub sections_only: bool,
    pub num_threads: Option<usize>,
    /// Explicit origin anchor override. When `None`, falls back to the package's persisted
    /// `metadata.origin_anchor`, or `config.origin_anchor` / `OriginAnchor::BoundsBottomCenter`.
    pub origin_anchor: Option<OriginAnchor>,
    pub z_up: bool,
}

impl Default for SceneLoadOptions<'_> {
    fn default() -> Self {
        Self {
            config: None,
            culler: None,
            fallback_models: None,
            fallback_atlas: None,
            fallback_painting_variants: None,
            fallback_biome_resolver: None,
            fallback_colormaps: None,
            fallback_ctm_solver: None,
            allow_host_fallback: false,
            enable_ctm: true,
            force: false,
            sections_only: false,
            num_threads: None,
            origin_anchor: None,
            z_up: true,
        }
    }
}

/// Result of [`load_and_mesh_scene_package`].
pub struct LoadedScene {
    pub metadata: PackageManifest,
    pub reader: ScenePackageReader,
    pub mesh: Option<MeshData>,
    pub mesh_profile: Option<ExecutionProfile>,
    pub dynamic_entity_atlases: Option<HashMap<u16, Vec<u8>>>,
    pub dynamic_entity_slots: Option<HashMap<String, (u16, u16)>>,
    pub voxel_world: Option<VoxelWorld>,
    pub point_cloud: VoxelPointCloud,
    pub storage: VoxelStorage,
    pub models: Option<Arc<BakedModelDatabase>>,
    pub atlas_mapping: Option<AtlasAddressMap>,
    pub painting_variants: Option<Arc<HashMap<String, (u8, u8, String)>>>,
    pub biome_resolver: Option<BiomeResolver>,
    pub colormaps: Option<Arc<VanillaColormaps>>,
    pub ctm_solver: Option<Arc<CtmSolver>>,
    pub pkg_dynamic_entity_slots: Option<HashMap<String, (u16, u16)>>,
    pub degraded: bool,
    pub mesher_ms: f64,
    pub resolved_origin_anchor: [f32; 3],
}

/// Unpacks a `.mtkscene` package, validates completeness and unknown blocks, and meshes it.
pub fn load_and_mesh_scene_package(
    path: impl AsRef<Path>,
    opts: SceneLoadOptions<'_>,
) -> Result<LoadedScene, MtkError> {
    let path_ref = path.as_ref();
    let reader = ScenePackageReader::open_file(path_ref)?;
    let bundle = reader.unpack()?;

    let mut degraded = false;
    let has_pkg_models = bundle.models.is_some();
    let has_pkg_atlas = bundle.atlas_mapping.is_some();
    if !has_pkg_models || !has_pkg_atlas {
        if !opts.allow_host_fallback {
            return Err(MtkError::Validation(format!(
                "Scene package '{}' is incomplete: missing required models or atlas chunks. Host fallback is disabled.",
                path_ref.display()
            )));
        }
        degraded = true;
    } else if bundle.biome_resolver.is_none() && opts.allow_host_fallback {
        degraded = true;
    }

    let mut cfg = opts.config.unwrap_or_default();
    cfg.origin_anchor = if let Some(explicit) = opts.origin_anchor {
        explicit
    } else if cfg.origin_anchor.is_fixed() {
        cfg.origin_anchor
    } else if let Some(pkg_anchor) = bundle.metadata.origin_anchor {
        OriginAnchor::FixedWorld(pkg_anchor)
    } else {
        OriginAnchor::BoundsBottomCenter
    };
    cfg.coordinate_system = if opts.z_up {
        CoordinateSystem::ZUpRightHanded
    } else {
        CoordinateSystem::Minecraft
    };

    let cloud = bundle
        .sparse_voxels
        .to_point_cloud(Some(&cfg.to_transform()));
    let storage = cloud.reconstruct_storage();

    let eff_models: Option<Arc<BakedModelDatabase>> = bundle.models.map(Arc::new).or(opts
        .allow_host_fallback
        .then_some(opts.fallback_models)
        .flatten());

    let (eff_atlas_map, eff_painting_variants): (
        Option<AtlasAddressMap>,
        Option<Arc<HashMap<String, (u8, u8, String)>>>,
    ) = if let Some(m) = bundle.atlas_mapping {
        (Some(m), bundle.painting_variants.map(Arc::new))
    } else if opts.allow_host_fallback {
        (
            opts.fallback_atlas.cloned(),
            opts.fallback_painting_variants,
        )
    } else {
        (None, None)
    };

    let eff_biome = bundle.biome_resolver.or(opts
        .allow_host_fallback
        .then_some(opts.fallback_biome_resolver)
        .flatten());

    let eff_colormaps = bundle.colormaps.or(opts
        .allow_host_fallback
        .then_some(opts.fallback_colormaps)
        .flatten());

    let eff_ctm: Option<Arc<CtmSolver>> = if opts.enable_ctm {
        bundle.ctm_solver.map(Arc::new).or(opts
            .allow_host_fallback
            .then_some(opts.fallback_ctm_solver)
            .flatten())
    } else {
        None
    };

    if !opts.force {
        let unknown = mtk_voxel::scan_unknown_blocks_in_storage(
            &storage,
            eff_models.as_deref(),
            eff_atlas_map.as_ref(),
            None,
        );
        if !unknown.is_empty() {
            return Err(MtkError::Validation(format!(
                "Found {} unknown block(s) without models or textures: {}. To proceed with fallback cubes, set force=True.",
                unknown.len(),
                unknown.join(", ")
            )));
        }
    }

    if let Some(ref map) = eff_atlas_map {
        cfg.atlas_address_map = Some(Arc::new(map.clone()));
    }
    if let Some(ref pv) = eff_painting_variants {
        cfg.painting_variants = Some(pv.clone());
    }
    if let Some(ref br) = eff_biome {
        cfg.biome_resolver = Some(Arc::new(br.clone()));
    }
    if let Some(ref cm) = eff_colormaps {
        cfg.colormaps = Some(cm.clone());
    }
    if let Some(ref ctm) = eff_ctm {
        cfg.ctm_solver = Some(ctm.clone());
    }

    let mesh_profiler = ExecutionProfiler::start();
    let mut world = VoxelWorld::from_storage(storage, Some(cfg), opts.culler, eff_models.clone());
    world.num_threads = opts.num_threads;
    let resolved_origin_anchor = world.resolved_origin_anchor();

    let (
        mesh,
        mesh_profile,
        dynamic_entity_atlases,
        mut dynamic_entity_slots,
        voxel_world,
        storage_out,
    ) = if opts.sections_only {
        world.rebuild_sections_only(None)?;
        let storage_clone = world.storage.clone();
        (None, None, None, None, Some(world), storage_clone)
    } else {
        let mesh = world.rebuild_all()?.clone();
        let (dyn_atlases, dyn_slots) = world.dynamic_entity_atlases_if_used();
        let prof = world.last_profile.clone();
        (
            Some(mesh),
            prof,
            dyn_atlases,
            dyn_slots,
            None,
            world.storage,
        )
    };

    if dynamic_entity_slots
        .as_ref()
        .map(|m| m.is_empty())
        .unwrap_or(true)
    {
        if let Some(ref pkg_slots) = bundle.dynamic_entity_slots {
            if !pkg_slots.is_empty() {
                dynamic_entity_slots = Some(pkg_slots.clone());
            }
        }
    }

    let mesher_ms = mesh_profiler.finish().total_duration_ms();

    Ok(LoadedScene {
        metadata: bundle.metadata,
        reader,
        mesh,
        mesh_profile,
        dynamic_entity_atlases,
        dynamic_entity_slots,
        voxel_world,
        point_cloud: cloud,
        storage: storage_out,
        models: eff_models,
        atlas_mapping: eff_atlas_map,
        painting_variants: eff_painting_variants,
        biome_resolver: eff_biome,
        colormaps: eff_colormaps,
        ctm_solver: eff_ctm,
        pkg_dynamic_entity_slots: bundle.dynamic_entity_slots,
        degraded,
        mesher_ms,
        resolved_origin_anchor,
    })
}
