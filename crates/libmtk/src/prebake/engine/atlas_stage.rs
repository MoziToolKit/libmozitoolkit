use mtk_core::{ProgressCallback, ProgressReport};
use mtk_material::BiomeResolver;
use mtk_package::{ChunkWriteOptions, MtkPackageFileWriter};
use mtk_resource::{AtlasCategory, ResourcePackStack};
use mtk_texture::{AtlasBuilder, AtlasBuilderConfig};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use super::PrecompileConfig;
use crate::prebake::preload::PreloadedModelAssets;
use crate::MtkError;

pub(super) fn compile_and_write_atlases(
    stack: &ResourcePackStack,
    config: &PrecompileConfig,
    preloaded_opt: Option<&PreloadedModelAssets>,
    biome_resolver: &BiomeResolver,
    ctm_rules: &[mtk_resource::CtmRule],
    writer: &mut MtkPackageFileWriter,
    profiler: &mut mtk_core::ExecutionProfiler,
    warnings: &mut Vec<String>,
    progress_callback: Option<ProgressCallback>,
) -> Result<(mtk_texture::AtlasAddressMap, usize), MtkError> {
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
            let def_list = build_atlas_definition_list(stack, config, preloaded_opt)?;
            let atlas_cfg =
                AtlasBuilderConfig::production(config.max_atlas_width, config.max_atlas_height, 0);
            let atlas_builder = AtlasBuilder::new(atlas_cfg);
            let mut total_chunks = 0usize;

            let (address_map, skipped_animations) =
                p.measure("atlas_stream", "bake", |_| -> Result<_, MtkError> {
                    atlas_builder.build_categories_streaming(
                        stack,
                        &def_list,
                        Some(ctm_rules),
                        |category_name, cat_idx, total_cats, mut category_chunks, address_map| {
                            if !category_chunks.is_empty() {
                                mtk_material::decode_baked_atlas_chunks(
                                    &mut category_chunks,
                                    address_map,
                                )?;
                                mark_chunk_tint_flags(
                                    category_name,
                                    &category_chunks,
                                    address_map,
                                    biome_resolver,
                                );
                                total_chunks += write_atlas_chunks(category_chunks, writer)?;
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

    append_skipped_animation_warnings(stack, &skipped_animations, warnings);
    Ok((atlas_address_map, baked_chunk_count))
}

fn build_atlas_definition_list(
    stack: &ResourcePackStack,
    config: &PrecompileConfig,
    preloaded_opt: Option<&PreloadedModelAssets>,
) -> Result<Vec<(String, mtk_resource::AtlasDefinition)>, MtkError> {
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

    if let Some((_, blocks_def)) = def_list.iter_mut().find(|(cat, _)| cat == "blocks") {
        // Modpacks (e.g. Yuushya) sometimes inject catch-all non-block directories
        // (`entity`, `misc`, `item`, `gui`, etc.) into `atlases/blocks.json`.
        blocks_def.sources.retain(|src| match src {
            mtk_resource::AtlasSource::Directory { source, .. } => {
                !is_non_block_catchall_directory(source)
            }
            _ => true,
        });

        if let Some(preloaded) = preloaded_opt {
            for loc in &preloaded.extra_atlas_textures {
                blocks_def.sources.push(mtk_resource::AtlasSource::Single {
                    resource: loc.clone(),
                    sprite: None,
                });
            }
        }
    }

    if let Some((_, items_def)) = def_list.iter_mut().find(|(cat, _)| cat == "items") {
        if let Some(preloaded) = preloaded_opt {
            for loc in &preloaded.extra_item_atlas_textures {
                items_def.sources.push(mtk_resource::AtlasSource::Single {
                    resource: loc.clone(),
                    sprite: None,
                });
            }
        }
    }

    Ok(def_list)
}

fn mark_chunk_tint_flags(
    category_name: &str,
    category_chunks: &[mtk_texture::BakedAtlasChunk],
    address_map: &mut mtk_texture::AtlasAddressMap,
    biome_resolver: &BiomeResolver,
) {
    let active_ids: std::collections::HashSet<u16> =
        category_chunks.iter().map(|c| c.chunk_id).collect();
    if category_name == "blocks" {
        for chunk_meta in &mut address_map.chunks {
            if !active_ids.contains(&chunk_meta.chunk_id) {
                continue;
            }
            let has_tint = address_map
                .sprites
                .iter()
                .chain(address_map.anim_sprites.iter())
                .any(|(res, loc)| {
                    loc.chunk_id == chunk_meta.chunk_id
                        && biome_resolver
                            .get_tint_info(&res.path, None, None)
                            .tint_type
                            != mtk_material::TINT_TYPE_NONE
                });
            chunk_meta.has_tint = has_tint;
        }
    } else {
        for chunk_meta in &mut address_map.chunks {
            if active_ids.contains(&chunk_meta.chunk_id) {
                chunk_meta.has_tint = false;
            }
        }
    }
}

fn write_atlas_chunks(
    category_chunks: Vec<mtk_texture::BakedAtlasChunk>,
    writer: &mut MtkPackageFileWriter,
) -> Result<usize, MtkError> {
    let mut written = 0usize;
    for chunk in category_chunks {
        let stem = chunk.file_stem();
        let mut layers: Vec<(String, &mtk_texture::RgbaBuffer)> = Vec::with_capacity(5);
        layers.push((format!("atlas/textures/{}.png", stem), &chunk.albedo));
        if let Some(ref normal) = chunk.normal_gl {
            layers.push((format!("atlas/textures/{}_n.png", stem), normal));
        }
        if let Some(ref orm) = chunk.orm {
            layers.push((format!("atlas/textures/{}_orm.png", stem), orm));
        }
        if let Some(ref aux) = chunk.aux {
            layers.push((format!("atlas/textures/{}_aux.png", stem), aux));
        }
        if let Some(ref overlay) = chunk.overlay {
            layers.push((format!("atlas/textures/{}_overlay.png", stem), overlay));
        }

        if layers.len() == 1 {
            let (path, buf) = layers[0].clone();
            writer.write_chunk_with(*b"ATLS", path, &ChunkWriteOptions::raw(), |sink| {
                buf.write_png_to(sink).map_err(MtkError::Texture)
            })?;
        } else {
            #[cfg(feature = "parallel")]
            let encoded: Result<Vec<(String, Vec<u8>)>, MtkError> = layers
                .into_par_iter()
                .map(|(path, buf)| {
                    let bytes = buf.to_png_bytes().map_err(MtkError::Texture)?;
                    Ok((path, bytes))
                })
                .collect();
            #[cfg(not(feature = "parallel"))]
            let encoded: Result<Vec<(String, Vec<u8>)>, MtkError> = layers
                .into_iter()
                .map(|(path, buf)| {
                    let bytes = buf.to_png_bytes().map_err(MtkError::Texture)?;
                    Ok((path, bytes))
                })
                .collect();
            for (path, bytes) in encoded? {
                writer.add_chunk(*b"ATLS", path, &bytes, &ChunkWriteOptions::raw())?;
            }
        }
        written += 1;
    }
    Ok(written)
}

fn append_skipped_animation_warnings(
    stack: &ResourcePackStack,
    skipped_animations: &[mtk_texture::SkippedAnimatedSprite],
    warnings: &mut Vec<String>,
) {
    for skipped in skipped_animations {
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
