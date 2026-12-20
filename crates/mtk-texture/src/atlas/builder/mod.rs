//! # Atlas Builder and PBR Stitching Pipeline
//!
//! Provides multi-sheet packing, static/animated separation, PBR companion
//! layer alignment, and paletted permutations baking.

mod anim_atlas;
mod anim_compaction;
mod ctm_spritesheet;
mod static_atlas;
mod types;

pub(crate) use anim_atlas::build_anim_atlas_chunks;
pub(crate) use anim_compaction::compute_unique_frame_plan_from_meta;
use anim_compaction::separate_static_and_anim_sprites;
use ctm_spritesheet::apply_ctm_spritesheet_default_frames;
pub(crate) use ctm_spritesheet::{
    collect_ctm_spritesheet_active_rects, sprite_alpha_mode, sprite_is_opaque,
};
pub(crate) use static_atlas::build_static_atlas_chunks;
pub(crate) use types::check_anim_strip_fits;
pub use types::{
    AtlasBuildWarning, AtlasBuilder, AtlasBuilderConfig, BakedAtlas, BakedAtlasChunk,
    PbrLayerBuffers, DEFAULT_MAX_STANDALONE_DIM,
};

use crate::error::TextureError;
use crate::{AtlasAddressMap, DecodedSprite};
use mtk_resource::{AtlasDefinition, ResourcePackStack};

impl AtlasBuilder {
    pub fn new(config: AtlasBuilderConfig) -> Self {
        Self { config }
    }

    /// Bake an atlas given a ResourcePackStack and an AtlasDefinition (defaults to "blocks" category).
    pub fn build(
        &self,
        stack: &ResourcePackStack,
        definition: &AtlasDefinition,
    ) -> Result<BakedAtlas, TextureError> {
        self.build_with_category(stack, definition, "blocks")
    }

    /// Bake an atlas for a specific category (e.g. `AtlasCategory::Blocks`, `AtlasCategory::Items`).
    pub fn build_category(
        &self,
        stack: &ResourcePackStack,
        category: &mtk_resource::AtlasCategory,
    ) -> Result<BakedAtlas, TextureError> {
        let definition = stack.load_atlas_category(category)?;
        self.build_with_category(stack, &definition, category.as_str())
    }

    /// Bake multiple atlas categories into a single unified BakedAtlas with unified AddressMap.
    pub fn build_categories(
        &self,
        stack: &ResourcePackStack,
        definitions: &[(String, AtlasDefinition)],
    ) -> Result<BakedAtlas, TextureError> {
        let mut baked_chunks = Vec::new();
        let (address_map, warnings) = self.build_categories_streaming(
            stack,
            definitions,
            None,
            |_category, _idx, _total, chunks, _address_map| {
                baked_chunks.extend(chunks);
                Ok::<(), TextureError>(())
            },
        )?;

        Ok(BakedAtlas {
            chunks: baked_chunks,
            address_map,
            warnings,
        })
    }

    /// Stream-bakes multiple atlas categories one category at a time, yielding each category's
    /// stitched [`BakedAtlasChunk`]s to `on_category_chunks` so callers can decode PBR, encode
    /// PNGs, write to disk, and immediately drop the pixel buffers before the next category starts.
    ///
    /// When `preloaded_ctm_rules` is `Some`, avoids re-walking the pack stack to load CTM rules.
    pub fn build_categories_streaming<E, F>(
        &self,
        stack: &ResourcePackStack,
        definitions: &[(String, AtlasDefinition)],
        preloaded_ctm_rules: Option<&[mtk_ctm::CtmRule]>,
        mut on_category_chunks: F,
    ) -> Result<(AtlasAddressMap, Vec<AtlasBuildWarning>), E>
    where
        E: From<TextureError>,
        F: FnMut(&str, usize, usize, Vec<BakedAtlasChunk>, &mut AtlasAddressMap) -> Result<(), E>,
    {
        let mut address_map = AtlasAddressMap::new();
        let mut warnings = Vec::new();
        let mut global_chunk_counter = 0u16;
        let mut texture_id_counter = 0u32;
        let total_categories = definitions.len();

        for (cat_idx, (category_name, definition)) in definitions.iter().enumerate() {
            // 1. Discover raw sprites (including CTM tiles for blocks)
            let discovered = if category_name == "blocks" {
                let owned_rules;
                let ctm_rules: &[mtk_ctm::CtmRule] = match preloaded_ctm_rules {
                    Some(rules) => rules,
                    None => {
                        owned_rules = mtk_ctm::load_ctm_rules(stack).map_err(TextureError::from)?;
                        &owned_rules
                    }
                };
                if !ctm_rules.is_empty() {
                    address_map.ctm_rules = ctm_rules.to_vec();
                    mtk_ctm::collect_sprites_including_ctm(stack, definition, ctm_rules)
                        .map_err(TextureError::from)?
                } else {
                    stack
                        .collect_sprites_for_atlas(definition)
                        .map_err(TextureError::from)?
                }
            } else {
                stack
                    .collect_sprites_for_atlas(definition)
                    .map_err(TextureError::from)?
            };
            if discovered.is_empty() && definition.sources.is_empty() {
                on_category_chunks(
                    category_name,
                    cat_idx,
                    total_categories,
                    Vec::new(),
                    &mut address_map,
                )?;
                continue;
            }

            // 2. Decode discovered sprites in parallel with fault tolerance and early oversized-strip truncation
            let (mut decoded, decode_warnings) =
                DecodedSprite::decode_batch_for_atlas(discovered, category_name, &self.config);
            warnings.extend(decode_warnings);

            if decoded.is_empty() {
                on_category_chunks(
                    category_name,
                    cat_idx,
                    total_categories,
                    Vec::new(),
                    &mut address_map,
                )?;
                continue;
            }

            // Dedicated independent atlases (e.g. banner_patterns, decorated_pot, chests, etc.)
            // and block-entity sprites in `blocks` must never be duplicated into the synthetic
            // catch-all "entities" sheet. Standard Minecraft atlases (items, chests, shulker_boxes,
            // etc.) remain isolated per AtlasManager.java and are never suppressed by `blocks`.
            if category_name == "entities" {
                decoded.retain(|sp| {
                    if address_map.sprites.contains_key(&sp.sprite_id) {
                        return false;
                    }
                    let cat =
                        mtk_resource::AtlasCategory::classify_texture_path(&sp.sprite_id.path);
                    cat == mtk_resource::AtlasCategory::Entities
                        || cat == mtk_resource::AtlasCategory::Misc
                });
            }

            if decoded.is_empty() {
                on_category_chunks(
                    category_name,
                    cat_idx,
                    total_categories,
                    Vec::new(),
                    &mut address_map,
                )?;
                continue;
            }

            // 4. Separate static and anim sprites
            let (static_sprites, anim_sprites) = separate_static_and_anim_sprites(decoded);

            // 5. Build Static + Animated Atlas Chunks for ONLY this category
            let mut category_chunks = Vec::new();
            build_static_atlas_chunks(
                static_sprites,
                &self.config,
                category_name,
                &mut global_chunk_counter,
                &mut texture_id_counter,
                &mut category_chunks,
                &mut address_map,
                &mut warnings,
            )?;

            if category_name == "blocks" && !address_map.ctm_rules.is_empty() {
                apply_ctm_spritesheet_default_frames(&mut address_map);
            }

            build_anim_atlas_chunks(
                anim_sprites,
                &self.config,
                category_name,
                &mut global_chunk_counter,
                &mut texture_id_counter,
                &mut category_chunks,
                &mut address_map,
                &mut warnings,
            )?;

            on_category_chunks(
                category_name,
                cat_idx,
                total_categories,
                category_chunks,
                &mut address_map,
            )?;
        }

        warnings.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));

        Ok((address_map, warnings))
    }

    /// Bake an atlas with an explicit category name string.
    pub fn build_with_category(
        &self,
        stack: &ResourcePackStack,
        definition: &AtlasDefinition,
        category_name: &str,
    ) -> Result<BakedAtlas, TextureError> {
        self.build_categories(stack, &[(category_name.to_string(), definition.clone())])
    }

    /// Build directly from pre-decoded sprites (defaults to "blocks" category).
    pub fn build_from_sprites(
        &self,
        sprites: Vec<DecodedSprite>,
    ) -> Result<BakedAtlas, TextureError> {
        self.build_from_sprites_with_category(sprites, "blocks")
    }

    /// Build directly from pre-decoded sprites with an explicit category name,
    /// separating static and animated sprites into isolated chunks.
    pub fn build_from_sprites_with_category(
        &self,
        sprites: Vec<DecodedSprite>,
        category_name: &str,
    ) -> Result<BakedAtlas, TextureError> {
        let (static_sprites, anim_sprites) = separate_static_and_anim_sprites(sprites);

        let mut baked_chunks = Vec::new();
        let mut address_map = AtlasAddressMap::new();
        let mut warnings = Vec::new();
        let mut global_chunk_counter = 0u16;
        let mut texture_id_counter = 0u32;

        build_static_atlas_chunks(
            static_sprites,
            &self.config,
            category_name,
            &mut global_chunk_counter,
            &mut texture_id_counter,
            &mut baked_chunks,
            &mut address_map,
            &mut warnings,
        )?;

        build_anim_atlas_chunks(
            anim_sprites,
            &self.config,
            category_name,
            &mut global_chunk_counter,
            &mut texture_id_counter,
            &mut baked_chunks,
            &mut address_map,
            &mut warnings,
        )?;

        warnings.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));

        Ok(BakedAtlas {
            chunks: baked_chunks,
            address_map,
            warnings,
        })
    }
}

/// Helper to blit and apply edge-clamping padding to an optional layer buffer.
pub(crate) fn blit_and_pad_optional_layer(
    dest: &mut Option<crate::RgbaBuffer>,
    src: &Option<crate::RgbaBuffer>,
    inner_x: u32,
    inner_y: u32,
    width: u32,
    height: u32,
    padding: u32,
) {
    if let (Some(dest_buf), Some(src_buf)) = (dest.as_mut(), src.as_ref()) {
        dest_buf.blit(src_buf, 0, 0, inner_x, inner_y, width, height);
        if padding > 0 {
            crate::image::apply_edge_clamping_padding(
                dest_buf, inner_x, inner_y, width, height, padding,
            );
        }
    }
}
