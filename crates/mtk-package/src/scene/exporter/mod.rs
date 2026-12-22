//! # Scene Interchange Exporter
//!
//! Provides the end-to-end export pipeline that tree-shakes block models, crops only
//! the referenced sprite textures from the active global atlas (including static, overlay,
//! animated strips, and dynamic entity skins/banners), stitches them into a compact,
//! self-contained Scene Mini-Atlas, remaps model UV coordinates, and bundles everything
//! into a self-contained `.mtkscene` package.

mod builder;
mod collector;
mod cropper;
mod source;

use std::collections::HashMap;
use std::path::Path;

pub use builder::{SceneExportResult, SceneExporterConfig};
use mtk_model::BakedModelDatabase;
use mtk_texture::AtlasAddressMap;
use mtk_voxel_storage::SparseVoxelPayload;
pub use source::{
    AtlasLayerSource, BiomeAssetSource, CtmAssetSource, EntityAssetSource, SceneAtlasSource,
    SceneSourceCapabilities,
};

use super::writer::{write_scene_package, SceneWriteRequest};
use crate::error::PackageError;

/// Explicit CTM rule resolution mode during scene interchange export.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum CtmMode<'a> {
    /// Strictly no CTM rules exported or sub-tiles tree-shaken (default).
    #[default]
    Disabled,
    /// Automatically load CTM rules from the asset cache/source if present.
    Auto,
    /// Use an explicit slice of CTM rules (overriding the cache).
    Explicit(&'a [mtk_ctm::CtmRule]),
}

/// Request structure encapsulating all parameters for building or exporting a scene interchange package.
pub struct SceneExportRequest<'a, S: SceneAtlasSource> {
    pub voxels: &'a SparseVoxelPayload,
    pub source_models: &'a BakedModelDatabase,
    pub source_atlas_map: &'a AtlasAddressMap,
    pub atlas_source: &'a mut S,
    pub config: &'a SceneExporterConfig,
    pub dynamic_entity_atlases: Option<&'a HashMap<u16, Vec<u8>>>,
    pub dynamic_entity_slots: Option<&'a HashMap<String, (u16, u16)>>,
    pub ctm_mode: CtmMode<'a>,
}

/// Builds all components of a Scene Interchange bundle in memory.
pub(crate) fn build_scene_interchange<S: SceneAtlasSource>(
    req: SceneExportRequest<'_, S>,
) -> Result<SceneExportResult, PackageError> {
    // 1. Resolve source CTM rules based on the explicit CtmMode
    let effective_ctm_rules: Option<Vec<mtk_ctm::CtmRule>> = match req.ctm_mode {
        CtmMode::Disabled => None,
        CtmMode::Auto => match req.atlas_source.get_ctm_rules_json() {
            Ok(Some(json)) => {
                let rules: Vec<mtk_ctm::CtmRule> = serde_json::from_str(&json).map_err(|e| {
                    PackageError::Resource(mtk_resource::ResourceError::NotFound(format!(
                        "Corrupted CTM rules JSON in asset source: {e}"
                    )))
                })?;
                Some(rules)
            }
            Ok(None) => None,
            Err(e) => {
                return Err(PackageError::Resource(
                    mtk_resource::ResourceError::NotFound(format!(
                        "Failed reading CTM rules from asset source: {e}"
                    )),
                ))
            }
        },
        CtmMode::Explicit(rules) => Some(rules.to_vec()),
    };

    // 2. Collect all unique texture, blockstate, CTM, and painting-variant identifiers
    let source_painting_variants = req.atlas_source.get_painting_variants()?;
    let assets = collector::collect_needed_assets(
        req.voxels,
        req.source_models,
        effective_ctm_rules.as_deref(),
        source_painting_variants.as_ref(),
    );

    // 3. Crop referenced sprites into DecodedSprite instances
    let crops = cropper::crop_needed_sprites(
        &assets.needed_textures,
        req.source_atlas_map,
        req.atlas_source,
        req.dynamic_entity_atlases,
        req.dynamic_entity_slots,
    )?;

    // 4. Extract resident colormaps and biome_resolver from atlas_source using declared capabilities
    let source_caps = req.atlas_source.capabilities();
    let mut colormaps = Vec::new();
    if source_caps.has_colormaps {
        for cm_name in &["grass", "foliage", "dry_foliage"] {
            match req.atlas_source.get_colormap(cm_name) {
                Ok(Some(bytes)) => {
                    if bytes.len() >= 8
                        && bytes[0..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
                    {
                        colormaps.push((cm_name.to_string(), bytes));
                    } else {
                        return Err(PackageError::Resource(
                            mtk_resource::ResourceError::NotFound(format!(
                                "Corrupted colormap '{cm_name}': invalid PNG signature"
                            )),
                        ));
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    return Err(PackageError::Resource(
                        mtk_resource::ResourceError::NotFound(format!(
                            "Failed reading colormap '{cm_name}' from asset source: {e}"
                        )),
                    ));
                }
            }
        }
    }

    let biome_resolver_json = if source_caps.has_biome_resolver {
        match req.atlas_source.get_biome_resolver_json() {
            Ok(Some(json)) => {
                mtk_material::BiomeResolver::from_json(&json)?;
                Some(json)
            }
            Ok(None) => None,
            Err(e) => {
                return Err(PackageError::Resource(
                    mtk_resource::ResourceError::NotFound(format!(
                        "Failed reading biome resolver from asset source: {e}"
                    )),
                ));
            }
        }
    } else {
        None
    };

    // 5. Delegate stitching, PBR decoding, and model tree-shaking to AtlasBuilder
    let result = builder::build_scene_atlas_and_models(
        crops,
        req.source_models,
        &assets.needed_blockstates,
        req.voxels,
        req.config,
        colormaps,
        biome_resolver_json,
        assets.shaken_ctm_rules,
        assets.shaken_painting_variants,
    )?;

    Ok(result)
}

/// End-to-end export function: builds the scene interchange and writes `.mtkscene` to disk.
pub fn export_scene_package<S: SceneAtlasSource>(
    path: impl AsRef<Path>,
    req: SceneExportRequest<'_, S>,
) -> Result<SceneExportResult, PackageError> {
    let voxels = req.voxels;
    let raw_dynamic_entity_slots = req.dynamic_entity_slots;
    let mut result = build_scene_interchange(req)?;

    // Tree-shake dynamic entity slots: only retain slots whose texture key or alias
    // actually resolved and was cropped into the Scene Mini-Atlas.
    let filtered_dynamic_entity_slots: Option<HashMap<String, (u16, u16)>> =
        raw_dynamic_entity_slots.map(|slots| {
            slots
                .iter()
                .filter(|(key, _)| result.mini_atlas_map.resolve_texture_key(key).is_some())
                .map(|(k, v)| (k.clone(), *v))
                .collect()
        });

    let has_retained_slots = filtered_dynamic_entity_slots
        .as_ref()
        .map(|s| !s.is_empty())
        .unwrap_or(false);

    if has_retained_slots {
        result.metadata.capabilities.has_dynamic_entities = true;
    }

    let mut write_req =
        SceneWriteRequest::new(&result.metadata, voxels, &result.mini_atlas_textures);
    write_req.models = Some(&result.tree_shaken_models);
    write_req.atlas_mapping = Some(&result.mini_atlas_map);
    write_req.colormaps = if !result.colormaps.is_empty() {
        Some(result.colormaps.as_slice())
    } else {
        None
    };
    write_req.biome_resolver_json = result.biome_resolver_json.as_deref();
    write_req.ctm_rules = if !result.ctm_rules.is_empty() {
        Some(result.ctm_rules.as_slice())
    } else {
        None
    };
    write_req.dynamic_entity_slots = if has_retained_slots {
        filtered_dynamic_entity_slots.as_ref()
    } else {
        None
    };
    write_req.painting_variants = if !result.painting_variants.is_empty() {
        Some(&result.painting_variants)
    } else {
        None
    };

    write_scene_package(path, write_req)?;

    Ok(result)
}

/// Options for exporting a `.mtkscene` package directly from an [`AssetCacheReader`].
#[derive(Debug, Clone, Default)]
pub struct SceneCacheExportOptions<'a> {
    pub max_atlas_size: u32,
    pub mip_level: u32,
    pub dynamic_entity_atlases: Option<&'a HashMap<u16, Vec<u8>>>,
    pub dynamic_entity_slots: Option<&'a HashMap<String, (u16, u16)>>,
    pub ctm_rules: Option<&'a [mtk_ctm::CtmRule]>,
    pub enable_ctm: Option<bool>,
    pub origin_anchor: Option<[f32; 3]>,
}

/// End-to-end export from a live `VoxelPointCloud` and an open `AssetCacheReader`.
pub fn export_scene_package_from_cache(
    output_path: impl AsRef<Path>,
    point_cloud: &mtk_voxel_storage::VoxelPointCloud,
    asset_cache: &mut crate::cache::AssetCacheReader,
    opts: SceneCacheExportOptions<'_>,
) -> Result<SceneExportResult, PackageError> {
    let resolved_ctm_mode = if let Some(rules) = opts.ctm_rules {
        if opts.enable_ctm == Some(false) {
            return Err(PackageError::Validation(
                "Conflicting CTM arguments: explicit ctm_solver was provided, but enable_ctm is False"
                    .to_string(),
            ));
        }
        CtmMode::Explicit(rules)
    } else {
        match opts.enable_ctm {
            Some(true) => CtmMode::Auto,
            Some(false) | None => CtmMode::Disabled,
        }
    };

    let sparse_voxels = SparseVoxelPayload::from_point_cloud(point_cloud)?;
    let models = asset_cache.load_models()?;
    let atlas_map = asset_cache.load_atlas_mapping()?;
    let config = SceneExporterConfig {
        max_atlas_size: opts.max_atlas_size,
        mip_level: opts.mip_level,
        origin_anchor: opts.origin_anchor,
    };

    export_scene_package(
        output_path,
        SceneExportRequest {
            voxels: &sparse_voxels,
            source_models: &models,
            source_atlas_map: &atlas_map,
            atlas_source: asset_cache,
            config: &config,
            dynamic_entity_atlases: opts.dynamic_entity_atlases,
            dynamic_entity_slots: opts.dynamic_entity_slots,
            ctm_mode: resolved_ctm_mode,
        },
    )
}
