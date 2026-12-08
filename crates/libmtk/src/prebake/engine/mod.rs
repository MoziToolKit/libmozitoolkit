//! End-to-end unified precompilation engine producing `.mtkcache` binary packages.

mod atlas_stage;

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use atlas_stage::compile_and_write_atlases;
use mtk_core::{ProgressCallback, ProgressReport};
use mtk_material::BiomeResolver;
use mtk_package::{
    chunks, fingerprint_str_to_bytes16, ChunkWriteOptions, MtkPackageFileWriter, PackageManifest,
    PackageProfile,
};
use mtk_resource::ResourcePackStack;

use crate::prebake::lock::acquire_cache_lock;
use crate::prebake::models::prebake_all_models_with_preloaded;
use crate::prebake::preload::{collect_painting_variants, preload_model_and_obj_assets};
use crate::prebake::resolver::{prune_cache_dir_locked, DEFAULT_MAX_CACHE_SIZE_MB};
use crate::MtkError;

/// Configuration for unified asset precompilation.
#[derive(Debug, Clone)]
pub struct PrecompileConfig {
    pub max_atlas_width: u32,
    pub max_atlas_height: u32,
    pub atlas_category: String,
    pub compile_atlas: bool,
    pub compile_models: bool,
    pub num_threads: Option<usize>,
    /// Maximum `.mtkcache` directory size in MiB before LRU pruning (`0` disables pruning).
    pub max_cache_size_mb: u64,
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
            max_cache_size_mb: DEFAULT_MAX_CACHE_SIZE_MB,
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
    #[serde(default)]
    pub pruned_packages: usize,
    #[serde(default)]
    pub pruned_bytes: u64,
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

    // Determine target .mtkcache file path and parent cache directory to lock
    let (package_path, lock_dir) = if base_path.extension().is_some_and(|ext| ext == "mtkcache") {
        let parent = base_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        (base_path.to_path_buf(), parent.to_path_buf())
    } else {
        fs::create_dir_all(base_path)?;
        (
            base_path.join(format!("{}.mtkcache", fingerprint)),
            base_path.to_path_buf(),
        )
    };

    let _cache_lock = acquire_cache_lock(&lock_dir, true, "Precompiling asset cache")?;

    let max_cache_bytes = config.max_cache_size_mb.saturating_mul(1024 * 1024);
    let mut total_pruned_packages = 0usize;
    let mut total_pruned_bytes = 0u64;
    if max_cache_bytes > 0 {
        let pre_prune =
            prune_cache_dir_locked(&lock_dir, max_cache_bytes, &[package_path.as_path()]);
        total_pruned_packages += pre_prune.removed_packages;
        total_pruned_bytes = total_pruned_bytes.saturating_add(pre_prune.freed_bytes);
    }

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
            let ctm_rules = mtk_ctm::load_ctm_rules(stack)?;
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
        let (atlas_address_map, baked_chunk_count) = compile_and_write_atlases(
            stack,
            config,
            preloaded_opt.as_ref(),
            &biome_resolver,
            &ctm_rules,
            &mut writer,
            &mut profiler,
            &mut warnings,
            progress_callback,
        )?;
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
            chunks::MODELS_DATABASE,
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
                chunks::MODEL_EXTRA_META,
                &prebaked.extra_meta,
                &ChunkWriteOptions::zstd_fast(),
            )?;
        }
        if !item_definitions.is_empty() {
            writer.add_json_chunk(
                *b"ITEM",
                chunks::ITEM_DEFINITIONS,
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
                chunks::PAINTING_VARIANTS,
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
    let mut manifest = PackageManifest::new_cache(fingerprint.clone(), stack.len());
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

    if max_cache_bytes > 0 {
        let post_prune =
            prune_cache_dir_locked(&lock_dir, max_cache_bytes, &[package_path.as_path()]);
        total_pruned_packages += post_prune.removed_packages;
        total_pruned_bytes = total_pruned_bytes.saturating_add(post_prune.freed_bytes);
        if post_prune.remaining_bytes > max_cache_bytes {
            let pkg_mb = package_path
                .metadata()
                .map(|m| m.len())
                .unwrap_or(post_prune.remaining_bytes) as f64
                / (1024.0 * 1024.0);
            warnings.push(format!(
                "Compiled cache package ({pkg_mb:.1} MB) exceeds the configured cache limit ({} MB); older caches were cleared, and the active package was retained.",
                config.max_cache_size_mb
            ));
        }
    }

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
        pruned_packages: total_pruned_packages,
        pruned_bytes: total_pruned_bytes,
        profile: Some(profile),
    })
}
