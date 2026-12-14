use std::collections::HashMap;

use mtk_resource::ResourceLocation;

use super::types::{AtlasBuilderConfig, BakedAtlasChunk, SkippedAnimatedSprite};
use crate::atlas::address_map::{AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation, SpriteKind};
use crate::error::TextureError;
use crate::image::apply_edge_clamping_padding;
use crate::stitcher::{smallest_encompassing_power_of_two, Stitcher};
use crate::{DecodedSprite, RgbaBuffer};

fn align_to_mip(dim: u32, mip_level: u32) -> u32 {
    let align = 1u32.checked_shl(mip_level).unwrap_or(u32::MAX);
    if align > 1 && !dim.is_multiple_of(align) {
        dim.saturating_div(align)
            .saturating_add(1)
            .saturating_mul(align)
    } else {
        dim
    }
}

/// Builds and bakes animated atlas chunks with full vertical animation strips and PBR alignment.
///
/// Animated sprites whose full padded strip exceeds `config.max_width x config.max_height` are
/// skipped here (leaving their Frame 0 static slot intact in `address_map.sprites`) and recorded
/// in `skipped_animations`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_anim_atlas_chunks(
    anim_sprites: Vec<DecodedSprite>,
    config: &AtlasBuilderConfig,
    category_name: &str,
    global_chunk_counter: &mut u16,
    texture_id_counter: &mut u32,
    baked_chunks: &mut Vec<BakedAtlasChunk>,
    address_map: &mut AtlasAddressMap,
    skipped_animations: &mut Vec<SkippedAnimatedSprite>,
) -> Result<(), TextureError> {
    if anim_sprites.is_empty() {
        return Ok(());
    }

    let ctm_active_rects = super::collect_ctm_spritesheet_active_rects(&address_map.ctm_rules);
    let mut anim_stitcher = Stitcher::new(config.max_width, config.max_height, config.mip_level);
    let mut anim_sprite_map: HashMap<ResourceLocation, DecodedSprite> = HashMap::new();

    for sprite in anim_sprites {
        let strip_w = sprite.frame_width.saturating_add(config.padding * 2);
        let strip_h = sprite.albedo.height.saturating_add(config.padding * 2);
        let aligned_w = align_to_mip(strip_w, config.mip_level);
        let aligned_h = align_to_mip(strip_h, config.mip_level);
        let pow2_w = smallest_encompassing_power_of_two(aligned_w);
        let pow2_h = smallest_encompassing_power_of_two(aligned_h);

        if aligned_w > config.max_width
            || aligned_h > config.max_height
            || pow2_w > config.max_width
            || pow2_h > config.max_height
        {
            skipped_animations.push(SkippedAnimatedSprite {
                sprite_id: sprite.sprite_id,
                category: category_name.to_string(),
                strip_width: aligned_w,
                strip_height: aligned_h,
                frame_width: sprite.frame_width,
                frame_height: sprite.frame_height,
                frame_count: sprite.frame_count,
                max_width: config.max_width,
                max_height: config.max_height,
            });
            continue;
        }

        anim_stitcher.register_sprite(
            sprite.sprite_id.clone(),
            strip_w,
            strip_h,
            sprite.sprite_id.as_string(),
        );
        anim_sprite_map.insert(sprite.sprite_id.clone(), sprite);
    }

    if anim_sprite_map.is_empty() {
        return Ok(());
    }

    let anim_stitched = anim_stitcher.stitch()?;

    for (idx, chunk) in anim_stitched.chunks.into_iter().enumerate() {
        let chunk_id = *global_chunk_counter;
        *global_chunk_counter += 1;
        let category_chunk_index = idx + 1;
        let mut has_normal = false;
        let mut has_specular = false;
        let mut has_overlay = false;
        let mut has_normal_gl = false;
        let mut has_orm = false;
        let mut has_aux = false;

        for slot in &chunk.slots {
            if let Some(sp) = anim_sprite_map.get(&slot.entry) {
                if sp.normal.is_some() {
                    has_normal = true;
                }
                if sp.specular.is_some() {
                    has_specular = true;
                }
                if sp.overlay.is_some() {
                    has_overlay = true;
                }
                if sp.normal_gl.is_some() {
                    has_normal_gl = true;
                }
                if sp.orm.is_some() {
                    has_orm = true;
                }
                if sp.aux.is_some() {
                    has_aux = true;
                }
            }
        }

        let mut albedo_buf = RgbaBuffer::new(chunk.width, chunk.height);
        let mut pbr_layers = super::PbrLayerBuffers::new(
            chunk.width,
            chunk.height,
            has_normal,
            has_specular,
            has_overlay,
            has_normal_gl,
            has_orm,
            has_aux,
        );

        for slot in chunk.slots {
            if let Some(sp) = anim_sprite_map.get(&slot.entry) {
                let inner_x = slot.x + config.padding;
                let inner_y = slot.y + config.padding;
                let fw = sp.frame_width;
                let strip_h = sp.albedo.height;

                albedo_buf.blit(&sp.albedo, 0, 0, inner_x, inner_y, fw, strip_h);
                if config.padding > 0 {
                    apply_edge_clamping_padding(
                        &mut albedo_buf,
                        inner_x,
                        inner_y,
                        fw,
                        strip_h,
                        config.padding,
                    );
                }

                let slot_has_normal = sp.normal.is_some();
                let slot_has_specular = sp.specular.is_some();
                let slot_has_overlay = sp.overlay.is_some();
                let slot_has_normal_gl = sp.normal_gl.is_some();

                pbr_layers.blit_sprite_layers(sp, inner_x, inner_y, fw, strip_h, config.padding);

                let u_min = (inner_x as f32) / (chunk.width as f32);
                let u_max = ((inner_x + fw) as f32) / (chunk.width as f32);
                let v_min = 1.0 - ((inner_y + strip_h) as f32) / (chunk.height as f32);
                let v_max = 1.0 - (inner_y as f32) / (chunk.height as f32);

                let v_frame_step = (sp.frame_height as f32) / (chunk.height as f32);
                let frame_0_v_min = v_max - v_frame_step;

                let active_rects = ctm_active_rects.get(&sp.sprite_id).map(Vec::as_slice);
                let alpha_mode = super::sprite_alpha_mode(
                    &sp.albedo,
                    sp.overlay.as_ref(),
                    sp.frame_height,
                    sp.frame_count,
                    active_rects,
                );
                let sprite_loc = AtlasSpriteLocation {
                    chunk_id,
                    category: category_name.to_string(),
                    is_animated: true,
                    sprite_kind: SpriteKind::AnimatedAtlas,
                    texture_id: *texture_id_counter,
                    uv_bounds: [u_min, v_min, u_max, v_max],
                    frame_0_uv_bounds: [u_min, frame_0_v_min, u_max, v_max],
                    local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
                    frame_uv_step: [0.0, v_frame_step],
                    pixel_rect: [inner_x, inner_y, fw, sp.frame_height],
                    strip_pixel_rect: [inner_x, inner_y, fw, strip_h],
                    frame_size: [fw, sp.frame_height],
                    frame_count: sp.frame_count,
                    animation: sp.metadata.clone(),
                    has_normal: slot_has_normal || slot_has_normal_gl,
                    has_specular: slot_has_specular,
                    has_overlay: slot_has_overlay,
                    average_color: Some(sp.albedo.average_rgb_hex()),
                    is_opaque: super::sprite_is_opaque(
                        &sp.albedo,
                        sp.frame_height,
                        sp.frame_count,
                        active_rects,
                    ),
                    alpha_mode: Some(alpha_mode),
                    slot_index: None,
                };

                address_map
                    .anim_sprites
                    .insert(sp.sprite_id.clone(), sprite_loc.clone());

                if slot_has_overlay {
                    let overlay_id = sp.sprite_id.with_suffix("_overlay");
                    address_map
                        .anim_sprites
                        .insert(overlay_id, sprite_loc.clone());
                    if sp.sprite_id.path.ends_with("side") {
                        let alt_path = sp.sprite_id.path.replace("side", "side_overlay");
                        address_map.anim_sprites.insert(
                            ResourceLocation::new(&sp.sprite_id.namespace, alt_path),
                            sprite_loc,
                        );
                    }
                }

                *texture_id_counter += 1;
            }
        }

        let mut chunk_meta = AtlasChunkMeta {
            chunk_id,
            category: category_name.to_string(),
            is_animated: true,
            category_chunk_index,
            width: chunk.width,
            height: chunk.height,
            has_normal: has_normal || has_normal_gl,
            has_specular,
            has_overlay,
            has_orm,
            has_aux,
            has_tint: category_name == "blocks" || category_name == "scene",
            pbr: if has_normal_gl || has_orm || has_aux {
                Some(crate::atlas::pbr::PbrMeta::labpbr13())
            } else {
                None
            },
            textures: Vec::new(),
        };
        chunk_meta.refresh_textures();
        address_map.chunks.push(chunk_meta);

        baked_chunks.push(BakedAtlasChunk {
            chunk_id,
            category: category_name.to_string(),
            is_animated: true,
            category_chunk_index,
            width: chunk.width,
            height: chunk.height,
            albedo: albedo_buf,
            normal: pbr_layers.normal,
            specular: pbr_layers.specular,
            overlay: pbr_layers.overlay,
            normal_gl: pbr_layers.normal_gl,
            orm: pbr_layers.orm,
            aux: pbr_layers.aux,
        });
    }

    Ok(())
}
