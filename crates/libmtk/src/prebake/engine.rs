//! End-to-end unified precompilation engine producing `.mtkcache` binary packages.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use mtk_core::{ProgressCallback, ProgressReport};
use mtk_material::BiomeResolver;
use mtk_package::{ChunkWriteOptions, MtkPackageFileWriter, PackageProfile};
use mtk_resource::{AtlasCategory, ResourcePackStack};
use mtk_texture::{AtlasBuilder, AtlasBuilderConfig};

use crate::prebake::models::prebake_all_models_with_preloaded;
use crate::prebake::preload::{collect_painting_variants, preload_model_and_obj_assets};
use crate::prebake::reader::fingerprint_str_to_bytes16;
use crate::MtkError;

#[cfg(feature = "parallel")]
use rayon::prelude::*;

/// Configuration for unified asset precompilation.
#[derive(Debug, Clone)]
pub struct PrecompileConfig {
    pub max_atlas_width: u32,
    pub max_atlas_height: u32,
    pub atlas_category: String,
    pub compile_atlas: bool,
    pub compile_models: bool,
    pub num_threads: Option<usize>,
}

impl Default for PrecompileConfig {
    fn default() -> Self {
        Self {
            max_atlas_width: 4096,
            max_atlas_height: 4096,
            atlas_category: "all".to_string(),
            compile_atlas: true,
            compile_models: true,
            num_threads: None,
        }
    }
}

/// Statistics and summary of a precompilation run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecompileResult {
    pub success: bool,
    pub pack_count: usize,
    pub atlas_chunks: usize,
    pub baked_models: usize,
    pub fingerprint: String,
    pub package_path: String,
    pub cache_dir: String,
    pub warnings: Vec<String>,
    pub profile: Option<mtk_core::ExecutionProfile>,
}

/// Executes unified end-to-end asset precompilation directly to `.mtkcache` with progress reporting.
pub fn precompile_all_assets_with_progress(
    stack: &ResourcePackStack,
    cache_dir_or_file: impl AsRef<Path>,
    config: &PrecompileConfig,
    progress_callback: Option<ProgressCallback>,
) -> Result<PrecompileResult, MtkError> {
    let base_path = cache_dir_or_file.as_ref();
    mtk_core::threading::execute_parallel(config.num_threads, || {
        precompile_all_assets_inner(stack, base_path, config, progress_callback)
    })
    .map_err(MtkError::ThreadPool)?
}

/// Executes unified end-to-end asset precompilation directly to `.mtkcache`.
pub fn precompile_all_assets(
    stack: &ResourcePackStack,
    cache_dir_or_file: impl AsRef<Path>,
    config: &PrecompileConfig,
) -> Result<PrecompileResult, MtkError> {
    precompile_all_assets_with_progress(stack, cache_dir_or_file, config, None)
}

fn precompile_all_assets_inner(
    stack: &ResourcePackStack,
    base_path: &Path,
    config: &PrecompileConfig,
    progress_callback: Option<ProgressCallback>,
) -> Result<PrecompileResult, MtkError> {
    if stack.is_empty() || !stack.has_vanilla_client_base() {
        return Err(MtkError::Resource(mtk_resource::ResourceError::MissingVanillaBasePack(
            "Cannot precompile: resource pack stack must contain a valid Minecraft Vanilla Client base pack".into(),
        )));
    }

    let fingerprint = stack.compute_stack_fingerprint();

    // Determine target .mtkcache file path
    let package_path = if base_path.extension().is_some_and(|ext| ext == "mtkcache") {
        if let Some(parent) = base_path.parent() {
            fs::create_dir_all(parent)?;
        }
        base_path.to_path_buf()
    } else {
        fs::create_dir_all(base_path)?;
        base_path.join(format!("{}.mtkcache", fingerprint))
    };

    let fp_bytes = fingerprint_str_to_bytes16(&fingerprint);
    let mut writer =
        MtkPackageFileWriter::create(&package_path, PackageProfile::AssetCache, fp_bytes)?;

    let mut profiler = mtk_core::ExecutionProfiler::start();

    // 0. Biome Tinting & Colormaps
    if let Some(cb) = progress_callback {
        cb(ProgressReport::new(
            "prebake_biome",
            0,
            1,
            "Extracting biome mappings and colormaps...",
        ));
    }

    let (biome_resolver, ctm_rules) =
        profiler.measure("biome", "bake", |_| -> Result<_, MtkError> {
            let mut biome_resolver = BiomeResolver::new();
            biome_resolver.load_from_pack_stack(stack)?;
            let biome_json = biome_resolver.to_json()?;
            writer.add_str_chunk(
                *b"BIOM",
                "biome/mapping",
                &biome_json,
                &ChunkWriteOptions::zstd_fast(),
            )?;

            for cm_name in &["grass", "foliage", "dry_foliage"] {
                let asset_path = format!("assets/minecraft/textures/colormap/{}.png", cm_name);
                if let Some(bytes) = stack.open_asset_raw(&asset_path)? {
                    writer.add_chunk(
                        *b"BIOM",
                        format!("biome/colormap/{}", cm_name),
                        &bytes,
                        &ChunkWriteOptions::raw(),
                    )?;
                }
            }

            // Extract CTM rules from active stack once and reuse them during atlas baking
            let ctm_rules = stack.load_ctm_rules()?;
            if !ctm_rules.is_empty() {
                let ctm_json = serde_json::to_string(&ctm_rules).map_err(MtkError::Json)?;
                writer.add_str_chunk(
                    *b"CTMR",
                    "ctm/rules",
                    &ctm_json,
                    &ChunkWriteOptions::zstd_fast(),
                )?;
            }

            Ok((biome_resolver, ctm_rules))
        })?;

    if let Some(cb) = progress_callback {
        cb(ProgressReport::new(
            "prebake_biome",
            1,
            1,
            "Extracted biome mappings and colormaps",
        ));
    }

    let mut chunk_count = 0;
    let mut baked_count = 0;
    let mut atlas_address_map_opt: Option<mtk_texture::AtlasAddressMap> = None;
    let mut warnings = Vec::new();

    let base_version_label = stack
        .base_vanilla_version()
        .map(|v| format!("{} ({})", v.resource_pack_format, v.id))
        .unwrap_or_else(|| stack.target_pack_format().to_string());
    for report in stack.check_compatibility() {
        let declared = report
            .declared_range
            .map(|r| r.to_string())
            .unwrap_or_else(|| "unknown".to_string());
        match report.compatibility {
            mtk_resource::PackCompatibility::TooOld => {
                warnings.push(format!(
                    "Pack '{}' targets older format {} (base pack is {}); incompatible blocks will be skipped or fall back to lower packs.",
                    report.pack_name, declared, base_version_label
                ));
            }
            mtk_resource::PackCompatibility::TooNew => {
                warnings.push(format!(
                    "Pack '{}' targets newer format {} (base pack is {}); incompatible blocks will be skipped or fall back to lower packs.",
                    report.pack_name, declared, base_version_label
                ));
            }
            _ => {}
        }
    }

    let preloaded_opt = if config.compile_atlas || config.compile_models {
        if let Some(cb) = progress_callback {
            cb(ProgressReport::new(
                "prebake_preload",
                0,
                1,
                "Scanning model definitions and OBJ assets...",
            ));
        }
        let preloaded =
            profiler.measure("models", "preload", |_| preload_model_and_obj_assets(stack))?;
        if let Some(cb) = progress_callback {
            cb(ProgressReport::new(
                "prebake_preload",
                1,
                1,
                "Scanned model definitions and OBJ assets",
            ));
        }
        Some(preloaded)
    } else {
        None
    };

    // 1. Atlas Baking & Packaging (Raw PNG streams, Zstd for address map)
    if config.compile_atlas {
        if let Some(cb) = progress_callback {
            cb(ProgressReport::new(
                "prebake_atlas",
                0,
                1,
                "Packing sprite textures into atlases...",
            ));
        }

        let (atlas_address_map, baked_chunk_count, skipped_animations) =
            profiler.measure("atlas", "bake", |p| -> Result<_, MtkError> {
                let mut def_list: Vec<(String, mtk_resource::AtlasDefinition)> = Vec::new();
                let mut seen_cats = std::collections::HashSet::new();

                if config.atlas_category != "all"
                    && config.atlas_category != "blocks"
                    && !config.atlas_category.is_empty()
                {
                    let cat = AtlasCategory::parse(&config.atlas_category);
                    let def = stack.load_atlas_category(&cat)?;
                    def_list.push((cat.as_str().to_string(), def));
                } else {
                    // Canonical priority: standard categories are always processed first in canonical
                    // order, guaranteeing Blocks is Chunk 0 and mozi:fallback is pinned at (0, 0).
                    for standard_cat in &AtlasCategory::ALL_STANDARD {
                        let cat_name = standard_cat.as_str().to_string();
                        if seen_cats.insert(cat_name.clone()) {
                            let def = stack.load_atlas_category(standard_cat)?;
                            def_list.push((cat_name, def));
                        }
                    }

                    // Additional custom/modded atlases discovered across packs:
                    for loc in stack.list_all_atlas_locations() {
                        let cat_name = loc.path.clone();
                        if seen_cats.insert(cat_name.clone()) {
                            if let Ok(mut def) = stack.load_atlas_definition(&loc) {
                                // Banner patterns are synthesized dynamically into the Dynamic Entity Atlas;
                                // for the static atlas, we only bake the basic banner stand/pole pattern ("banner_base").
                                if cat_name == "banner_patterns" {
                                    def = mtk_resource::AtlasDefinition {
                                        sources: vec![
                                            mtk_resource::AtlasSource::Single {
                                                resource: mtk_resource::ResourceLocation::new(
                                                    "minecraft",
                                                    "entity/banner/banner_base",
                                                ),
                                                sprite: Some(mtk_resource::ResourceLocation::new(
                                                    "minecraft",
                                                    "entity/banner/banner_base",
                                                )),
                                            },
                                            mtk_resource::AtlasSource::Single {
                                                resource: mtk_resource::ResourceLocation::new(
                                                    "minecraft",
                                                    "entity/banner_base",
                                                ),
                                                sprite: Some(mtk_resource::ResourceLocation::new(
                                                    "minecraft",
                                                    "entity/banner_base",
                                                )),
                                            },
                                        ],
                                    };
                                }
                                def_list.push((cat_name, def));
                            }
                        }
                    }
                }

                if let Some((_, blocks_def)) = def_list.iter_mut().find(|(cat, _)| cat == "blocks")
                {
                    // Modpacks (e.g. Yuushya) sometimes inject catch-all non-block directories
                    // (`entity`, `misc`, `item`, `gui`, etc.) into `atlases/blocks.json`.
                    // Those belong to their own dedicated atlases; keep only block/custom sources and
                    // specific block-entity directories (e.g. `entity/conduit`), while `preload`
                    // injects any exact non-block textures actually referenced by block/OBJ models.
                    blocks_def.sources.retain(|src| match src {
                        mtk_resource::AtlasSource::Directory { source, .. } => {
                            !is_non_block_catchall_directory(source)
                        }
                        _ => true,
                    });

                    if let Some(ref preloaded) = preloaded_opt {
                        for loc in &preloaded.extra_atlas_textures {
                            blocks_def.sources.push(mtk_resource::AtlasSource::Single {
                                resource: loc.clone(),
                                sprite: None,
                            });
                        }
                    }
                }

                if let Some((_, items_def)) = def_list.iter_mut().find(|(cat, _)| cat == "items") {
                    if let Some(ref preloaded) = preloaded_opt {
                        for loc in &preloaded.extra_item_atlas_textures {
                            items_def.sources.push(mtk_resource::AtlasSource::Single {
                                resource: loc.clone(),
                                sprite: None,
                            });
                        }
                    }
                }

                let atlas_cfg = AtlasBuilderConfig::production(
                    config.max_atlas_width,
                    config.max_atlas_height,
                    0,
                );
                let atlas_builder = AtlasBuilder::new(atlas_cfg);
                let mut total_chunks = 0usize;

                let (address_map, skipped_animations) =
                    p.measure("atlas_stream", "bake", |_| -> Result<_, MtkError> {
                        atlas_builder.build_categories_streaming(
                            stack,
                            &def_list,
                            Some(&ctm_rules),
                            |category_name,
                             cat_idx,
                             total_cats,
                             mut category_chunks,
                             address_map| {
                                if !category_chunks.is_empty() {
                                    // 1. Decode LabPBR companions for ONLY this category's chunks
                                    mtk_material::decode_baked_atlas_chunks(
                                        &mut category_chunks,
                                        address_map,
                                    )?;

                                    // 2. Compute authoritative `has_tint` for this category's chunks
                                    let active_ids: std::collections::HashSet<u16> =
                                        category_chunks.iter().map(|c| c.chunk_id).collect();
                                    if category_name == "blocks" {
                                        for chunk_meta in &mut address_map.chunks {
                                            if !active_ids.contains(&chunk_meta.chunk_id) {
                                                continue;
                                            }
                                            let mut chunk_has_tint = false;
                                            for (res, loc) in &address_map.sprites {
                                                if loc.chunk_id == chunk_meta.chunk_id
                                                    && biome_resolver
                                                        .get_tint_info(&res.path, None, None)
                                                        .tint_type
                                                        != mtk_material::TINT_TYPE_NONE
                                                {
                                                    chunk_has_tint = true;
                                                    break;
                                                }
                                            }
                                            if !chunk_has_tint {
                                                for (res, loc) in &address_map.anim_sprites {
                                                    if loc.chunk_id == chunk_meta.chunk_id
                                                        && biome_resolver
                                                            .get_tint_info(&res.path, None, None)
                                                            .tint_type
                                                            != mtk_material::TINT_TYPE_NONE
                                                    {
                                                        chunk_has_tint = true;
                                                        break;
                                                    }
                                                }
                                            }
                                            chunk_meta.has_tint = chunk_has_tint;
                                        }
                                    } else {
                                        for chunk_meta in &mut address_map.chunks {
                                            if active_ids.contains(&chunk_meta.chunk_id) {
                                                chunk_meta.has_tint = false;
                                            }
                                        }
                                    }

                                    // 3. Encode & stream-write each chunk immediately, then drop its RGBA buffers
                                    for chunk in category_chunks {
                                        let stem = chunk.file_stem();
                                        let mut layers: Vec<(String, &mtk_texture::RgbaBuffer)> =
                                            Vec::with_capacity(5);
                                        layers.push((
                                            format!("atlas/textures/{}.png", stem),
                                            &chunk.albedo,
                                        ));
                                        if let Some(ref normal) = chunk.normal_gl {
                                            layers.push((
                                                format!("atlas/textures/{}_n.png", stem),
                                                normal,
                                            ));
                                        }
                                        if let Some(ref orm) = chunk.orm {
                                            layers.push((
                                                format!("atlas/textures/{}_orm.png", stem),
                                                orm,
                                            ));
                                        }
                                        if let Some(ref aux) = chunk.aux {
                                            layers.push((
                                                format!("atlas/textures/{}_aux.png", stem),
                                                aux,
                                            ));
                                        }
                                        if let Some(ref overlay) = chunk.overlay {
                                            layers.push((
                                                format!("atlas/textures/{}_overlay.png", stem),
                                                overlay,
                                            ));
                                        }

                                        if layers.len() == 1 {
                                            let (path, buf) = layers[0].clone();
                                            writer.write_chunk_with(
                                                *b"ATLS",
                                                path,
                                                &ChunkWriteOptions::raw(),
                                                |sink| {
                                                    buf.write_png_to(sink)
                                                        .map_err(MtkError::Texture)
                                                },
                                            )?;
                                        } else {
                                            #[cfg(feature = "parallel")]
                                            let encoded: Result<Vec<(String, Vec<u8>)>, MtkError> =
                                                layers
                                                    .into_par_iter()
                                                    .map(|(path, buf)| {
                                                        let bytes = buf
                                                            .to_png_bytes()
                                                            .map_err(MtkError::Texture)?;
                                                        Ok((path, bytes))
                                                    })
                                                    .collect();
                                            #[cfg(not(feature = "parallel"))]
                                            let encoded: Result<Vec<(String, Vec<u8>)>, MtkError> =
                                                layers
                                                    .into_iter()
                                                    .map(|(path, buf)| {
                                                        let bytes = buf
                                                            .to_png_bytes()
                                                            .map_err(MtkError::Texture)?;
                                                        Ok((path, bytes))
                                                    })
                                                    .collect();
                                            for (path, bytes) in encoded? {
                                                writer.add_chunk(
                                                    *b"ATLS",
                                                    path,
                                                    &bytes,
                                                    &ChunkWriteOptions::raw(),
                                                )?;
                                            }
                                        }

                                        total_chunks += 1;
                                        // `chunk` (up to 320 MiB RGBA) drops immediately here.
                                    }
                                }

                                if let Some(cb) = progress_callback {
                                    cb(ProgressReport::new(
                                        "prebake_atlas",
                                        cat_idx + 1,
                                        total_cats.max(1),
                                        format!(
                                            "Baked atlas '{}' ({} chunks)",
                                            category_name, total_chunks
                                        ),
                                    ));
                                }
                                Ok::<(), MtkError>(())
                            },
                        )
                    })?;

                let mapping_json = address_map.to_json()?;
                writer.add_str_chunk(
                    *b"ATLS",
                    "atlas/mapping",
                    &mapping_json,
                    &ChunkWriteOptions::zstd_fast(),
                )?;

                Ok((address_map, total_chunks, skipped_animations))
            })?;

        for skipped in &skipped_animations {
            let png_path = skipped.sprite_id.to_asset_path("textures", "png");
            let mcmeta_path = skipped.sprite_id.to_mcmeta_asset_path("textures", "png");
            let png_pack = stack.find_asset_pack_name(&png_path);
            let mcmeta_pack = stack.find_asset_pack_name(&mcmeta_path);
            let pack_desc = match (png_pack, mcmeta_pack) {
                (Some(p), Some(m)) if p != m => format!("{p} (mcmeta: {m})"),
                (Some(p), _) => p,
                (None, Some(m)) => m,
                (None, None) => "unknown pack".to_string(),
            };
            warnings.push(format!(
                "Skipped animated texture '{}' (category '{}', strip {}x{}, {} frames of {}x{}) from pack '{}': exceeds max atlas size ({}x{}), using static Frame 0.",
                skipped.sprite_id,
                skipped.category,
                skipped.strip_width,
                skipped.strip_height,
                skipped.frame_count,
                skipped.frame_width,
                skipped.frame_height,
                pack_desc,
                skipped.max_width,
                skipped.max_height,
            ));
        }

        chunk_count = baked_chunk_count;
        atlas_address_map_opt = Some(atlas_address_map);
    }

    // 2. Full-Scale Model Baking & Postcard Packaging (Zstd compressed)
    if config.compile_models {
        let atlas_map = atlas_address_map_opt.as_ref();
        let preloaded = match preloaded_opt {
            Some(p) => p,
            None => preload_model_and_obj_assets(stack)?,
        };
        let item_definitions = preloaded.item_definitions.clone();
        let prebaked = profiler.measure("models", "bake", |_| {
            prebake_all_models_with_preloaded(stack, preloaded, atlas_map, progress_callback)
        })?;
        baked_count = prebaked.database.len();
        if let Some(cb) = progress_callback {
            cb(ProgressReport::new(
                "prebake_manifest",
                0,
                1,
                "Serializing baked model database and finalizing package...",
            ));
        }
        writer.write_chunk_with(
            *b"MODL",
            crate::package::chunks::MODELS_DATABASE,
            &ChunkWriteOptions::raw(),
            |sink| {
                prebaked
                    .database
                    .write_binary_to(sink)
                    .map_err(MtkError::Model)
            },
        )?;
        if !prebaked.extra_meta.is_empty() {
            writer.add_json_chunk(
                *b"MODL",
                crate::package::chunks::MODEL_EXTRA_META,
                &prebaked.extra_meta,
                &ChunkWriteOptions::zstd_fast(),
            )?;
        }
        if !item_definitions.is_empty() {
            writer.add_json_chunk(
                *b"ITEM",
                crate::package::chunks::ITEM_DEFINITIONS,
                &item_definitions,
                &ChunkWriteOptions::zstd_fast(),
            )?;
        }
    }

    // 2b. Package raw painting variant definitions (`data/<ns>/painting_variant/*.json`)
    profiler.measure("entities", "bake", |_| -> Result<(), MtkError> {
        let painting_variants = collect_painting_variants(stack)?;
        if !painting_variants.is_empty() {
            writer.add_json_chunk(
                *b"ENTT",
                crate::package::chunks::PAINTING_VARIANTS,
                &painting_variants,
                &ChunkWriteOptions::zstd_fast(),
            )?;
        }
        Ok(())
    })?;

    // 3. Package Banner Patterns and Base Cloth into BANR chunks for runtime Dynamic Entity Atlas synthesis
    profiler.measure("banner", "bake", |_| -> Result<_, MtkError> {
        let mut banner_baker = mtk_texture::BannerBaker::default();
        banner_baker.load_from_pack_stack(stack)?;
        if let Ok(base_bytes) = banner_baker.base_cloth_png_bytes() {
            writer.add_chunk(
                *b"BANR",
                "banner/base",
                &base_bytes,
                &ChunkWriteOptions::raw(),
            )?;
        }
        let pattern_map = banner_baker.all_pattern_png_bytes();
        if !pattern_map.is_empty() {
            // BTreeMap so the chunk's key order is stable between bakes; postcard's map layout is
            // identical either way, so readers keep deserializing into a HashMap.
            let ordered: std::collections::BTreeMap<String, Vec<u8>> =
                pattern_map.into_iter().collect();
            if let Ok(pattern_bytes) = postcard::to_allocvec(&ordered) {
                writer.add_chunk(
                    *b"BANR",
                    "banner/patterns",
                    &pattern_bytes,
                    &ChunkWriteOptions::zstd_fast(),
                )?;
            }
        }
        Ok(())
    })?;

    // 4. Save the manifest inside the package & finalize the container
    let mut manifest = crate::PackageManifest::new_cache(fingerprint.clone(), stack.len());
    manifest.atlas_chunks = chunk_count;
    manifest.baked_models = baked_count;
    manifest.base_world_version = stack.base_vanilla_version().and_then(|v| v.world_version);

    profiler.measure("finalize", "bake", |_| -> Result<_, MtkError> {
        writer.add_json_chunk(
            *b"META",
            "manifest",
            &manifest,
            &ChunkWriteOptions::zstd_fast(),
        )?;
        Ok(writer.finish()?)
    })?;

    if let Some(cb) = progress_callback {
        cb(ProgressReport::new(
            "prebake_manifest",
            1,
            1,
            "Saved .mtkcache binary package and completed precompilation",
        ));
    }

    let cache_dir_str = if base_path.is_file() {
        base_path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| ".".to_string())
    } else {
        base_path.to_string_lossy().to_string()
    };

    let profile = profiler.finish();

    Ok(PrecompileResult {
        success: true,
        pack_count: stack.len(),
        atlas_chunks: chunk_count,
        baked_models: baked_count,
        fingerprint,
        package_path: package_path.to_string_lossy().to_string(),
        cache_dir: cache_dir_str,
        warnings,
        profile: Some(profile),
    })
}

/// Returns `true` when an `atlases/blocks.json` directory source sweeps an entire dedicated
/// non-block atlas root (entity skins, UI/screen overlays, items, particles, etc.).
fn is_non_block_catchall_directory(source: &str) -> bool {
    let clean = source.trim_matches('/');
    matches!(
        clean,
        "item"
            | "entity"
            | "misc"
            | "gui"
            | "gui/sprites"
            | "particle"
            | "painting"
            | "environment"
            | "environment/celestial"
            | "trims"
            | "mob_effect"
            | "map"
            | "map/decorations"
            | "models/armor"
            | "font"
            | "colormap"
    )
}
