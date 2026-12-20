use std::collections::HashMap;

use mtk_resource::ResourceLocation;

use super::types::{align_to_mip, AtlasBuildWarning, AtlasBuilderConfig, BakedAtlasChunk};
use crate::atlas::address_map::{AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation, SpriteKind};
use crate::error::TextureError;
use crate::image::apply_edge_clamping_padding;
use crate::stitcher::Stitcher;
use crate::{DecodedSprite, RgbaBuffer};

fn sprite_has_pbr(sp: &DecodedSprite) -> bool {
    sp.normal.is_some()
        || sp.specular.is_some()
        || sp.normal_gl.is_some()
        || sp.orm.is_some()
        || sp.aux.is_some()
}

fn should_use_standalone_chunk(sp: &DecodedSprite, config: &AtlasBuilderConfig) -> bool {
    let padded_w = align_to_mip(
        sp.frame_width.saturating_add(config.padding * 2),
        config.mip_level,
    );
    let padded_h = align_to_mip(
        sp.frame_height.saturating_add(config.padding * 2),
        config.mip_level,
    );
    if padded_w > config.max_width || padded_h > config.max_height {
        return true;
    }
    sp.frame_width >= 1024
        && sp.frame_height >= 1024
        && padded_w > config.max_width / 2
        && padded_h > config.max_height / 2
}

fn clamp_standalone_sprite(
    mut sp: DecodedSprite,
    category_name: &str,
    max_dim: u32,
    warnings: &mut Vec<AtlasBuildWarning>,
) -> DecodedSprite {
    let orig_w = sp.frame_width.max(1);
    let orig_h = sp.frame_height.max(1);
    let max_side = orig_w.max(orig_h);
    if max_side <= max_dim {
        return sp;
    }

    let scale = (max_dim as f64) / (max_side as f64);
    let new_w = ((orig_w as f64 * scale).round() as u32).clamp(1, max_dim);
    let new_h = ((orig_h as f64 * scale).round() as u32).clamp(1, max_dim);

    sp.albedo = sp.albedo.resize_smooth(new_w, new_h);
    sp.overlay = sp.overlay.map(|b| b.resize_smooth(new_w, new_h));
    sp.emissive = sp.emissive.map(|b| b.resize_smooth(new_w, new_h));
    // Preserve LabPBR / packed material channel sentinel encodings via nearest-neighbor scaling.
    sp.normal = sp.normal.map(|b| b.resize_nearest(new_w, new_h));
    sp.specular = sp.specular.map(|b| b.resize_nearest(new_w, new_h));
    sp.normal_gl = sp.normal_gl.map(|b| b.resize_nearest(new_w, new_h));
    sp.orm = sp.orm.map(|b| b.resize_nearest(new_w, new_h));
    sp.aux = sp.aux.map(|b| b.resize_nearest(new_w, new_h));
    sp.frame_width = new_w;
    sp.frame_height = new_h;

    warnings.push(AtlasBuildWarning::DownscaledSprite {
        sprite_id: sp.sprite_id.clone(),
        category: category_name.to_string(),
        original_width: orig_w,
        original_height: orig_h,
        scaled_width: new_w,
        scaled_height: new_h,
        max_dim,
    });
    sp
}

#[allow(clippy::too_many_arguments)]
fn register_static_sprite_location(
    sp: &DecodedSprite,
    chunk_id: u16,
    chunk_w: u32,
    chunk_h: u32,
    inner_x: u32,
    inner_y: u32,
    category_name: &str,
    ctm_active_rects: &HashMap<ResourceLocation, Vec<[f32; 4]>>,
    texture_id_counter: &mut u32,
    address_map: &mut AtlasAddressMap,
) {
    let fw = sp.frame_width;
    let fh = sp.frame_height;
    let u_min = (inner_x as f32) / (chunk_w as f32);
    let u_max = ((inner_x + fw) as f32) / (chunk_w as f32);
    let v_min = 1.0 - ((inner_y + fh) as f32) / (chunk_h as f32);
    let v_max = 1.0 - (inner_y as f32) / (chunk_h as f32);

    let slot_has_normal = sp.normal.is_some();
    let slot_has_specular = sp.specular.is_some();
    let slot_has_overlay = sp.overlay.is_some();
    let slot_has_normal_gl = sp.normal_gl.is_some();

    let active_rects = ctm_active_rects.get(&sp.sprite_id).map(Vec::as_slice);
    let alpha_mode = super::sprite_alpha_mode(
        &sp.albedo,
        sp.overlay.as_ref(),
        sp.albedo.height,
        1,
        active_rects,
    );
    let sprite_loc = AtlasSpriteLocation {
        chunk_id,
        category: category_name.to_string(),
        is_animated: false,
        sprite_kind: SpriteKind::StaticAtlas,
        texture_id: *texture_id_counter,
        uv_bounds: [u_min, v_min, u_max, v_max],
        frame_0_uv_bounds: [u_min, v_min, u_max, v_max],
        local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
        frame_uv_step: [0.0, 0.0],
        pixel_rect: [inner_x, inner_y, fw, fh],
        strip_pixel_rect: [inner_x, inner_y, fw, fh],
        frame_size: [fw, fh],
        frame_count: 1,
        animation: None,
        has_normal: slot_has_normal || slot_has_normal_gl,
        has_specular: slot_has_specular,
        has_overlay: slot_has_overlay,
        average_color: Some(sp.albedo.average_rgb_hex()),
        is_opaque: super::sprite_is_opaque(&sp.albedo, sp.albedo.height, 1, active_rects),
        alpha_mode: Some(alpha_mode),
        slot_index: None,
    };

    address_map
        .sprites
        .insert(sp.sprite_id.clone(), sprite_loc.clone());

    if sp.sprite_id.namespace == "mozi" && sp.sprite_id.path == "fallback" {
        address_map
            .sprites
            .entry(ResourceLocation::new("minecraft", "missingno"))
            .or_insert_with(|| sprite_loc.clone());
        address_map
            .sprites
            .entry(ResourceLocation::new("minecraft", "missing"))
            .or_insert_with(|| sprite_loc.clone());
    }

    if slot_has_overlay {
        let overlay_id = sp.sprite_id.with_suffix("_overlay");
        address_map.sprites.insert(overlay_id, sprite_loc.clone());
        if sp.sprite_id.path.ends_with("side") {
            let alt_path = sp.sprite_id.path.replace("side", "side_overlay");
            address_map.sprites.insert(
                ResourceLocation::new(&sp.sprite_id.namespace, alt_path),
                sprite_loc,
            );
        }
    }

    *texture_id_counter += 1;
}

#[allow(clippy::too_many_arguments)]
fn stitch_packed_batch(
    sprites: Vec<DecodedSprite>,
    pin_fallback: bool,
    config: &AtlasBuilderConfig,
    category_name: &str,
    ctm_active_rects: &HashMap<ResourceLocation, Vec<[f32; 4]>>,
    global_chunk_counter: &mut u16,
    category_chunk_counter: &mut usize,
    texture_id_counter: &mut u32,
    baked_chunks: &mut Vec<BakedAtlasChunk>,
    address_map: &mut AtlasAddressMap,
) -> Result<(), TextureError> {
    if sprites.is_empty() && !pin_fallback {
        return Ok(());
    }

    let mut stitcher = Stitcher::new(config.max_width, config.max_height, config.mip_level);
    let mut sprite_map: HashMap<ResourceLocation, DecodedSprite> =
        HashMap::with_capacity(sprites.len() + usize::from(pin_fallback));

    if pin_fallback {
        let fallback_sp = crate::atlas::create_fallback_sprite();
        let fw = fallback_sp.frame_width + config.padding * 2;
        let fh = fallback_sp.frame_height + config.padding * 2;
        stitcher.register_pinned_sprite(
            fallback_sp.sprite_id.clone(),
            fw,
            fh,
            fallback_sp.sprite_id.as_string(),
        );
        sprite_map.insert(fallback_sp.sprite_id.clone(), fallback_sp);
    }

    for sprite in sprites {
        let fw = sprite.frame_width + config.padding * 2;
        let fh = sprite.frame_height + config.padding * 2;
        stitcher.register_sprite(
            sprite.sprite_id.clone(),
            fw,
            fh,
            sprite.sprite_id.as_string(),
        );
        sprite_map.insert(sprite.sprite_id.clone(), sprite);
    }

    let stitched = stitcher.stitch()?;

    for chunk in stitched.chunks {
        let chunk_id = *global_chunk_counter;
        *global_chunk_counter += 1;
        *category_chunk_counter += 1;
        let category_chunk_index = *category_chunk_counter;

        let mut has_normal = false;
        let mut has_specular = false;
        let mut has_overlay = false;
        let mut has_normal_gl = false;
        let mut has_orm = false;
        let mut has_aux = false;

        for slot in &chunk.slots {
            if let Some(sp) = sprite_map.get(&slot.entry) {
                has_normal |= sp.normal.is_some();
                has_specular |= sp.specular.is_some();
                has_overlay |= sp.overlay.is_some();
                has_normal_gl |= sp.normal_gl.is_some();
                has_orm |= sp.orm.is_some();
                has_aux |= sp.aux.is_some();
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
            if let Some(sp) = sprite_map.get(&slot.entry) {
                let inner_x = slot.x + config.padding;
                let inner_y = slot.y + config.padding;
                let fw = sp.frame_width;
                let fh = sp.frame_height;

                albedo_buf.blit(&sp.albedo, 0, 0, inner_x, inner_y, fw, fh);
                if config.padding > 0 {
                    apply_edge_clamping_padding(
                        &mut albedo_buf,
                        inner_x,
                        inner_y,
                        fw,
                        fh,
                        config.padding,
                    );
                }
                pbr_layers.blit_sprite_layers(sp, inner_x, inner_y, fw, fh, config.padding);

                register_static_sprite_location(
                    sp,
                    chunk_id,
                    chunk.width,
                    chunk.height,
                    inner_x,
                    inner_y,
                    category_name,
                    ctm_active_rects,
                    texture_id_counter,
                    address_map,
                );
            }
        }

        let mut chunk_meta = AtlasChunkMeta {
            chunk_id,
            category: category_name.to_string(),
            is_animated: false,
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
            is_animated: false,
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

fn exact_layer(buf: Option<RgbaBuffer>, fw: u32, fh: u32) -> Option<RgbaBuffer> {
    buf.map(|b| {
        if b.width == fw && b.height == fh {
            b
        } else {
            b.crop(0, 0, fw, fh)
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_standalone_chunk(
    sp: DecodedSprite,
    category_name: &str,
    ctm_active_rects: &HashMap<ResourceLocation, Vec<[f32; 4]>>,
    global_chunk_counter: &mut u16,
    category_chunk_counter: &mut usize,
    texture_id_counter: &mut u32,
    baked_chunks: &mut Vec<BakedAtlasChunk>,
    address_map: &mut AtlasAddressMap,
) {
    let chunk_id = *global_chunk_counter;
    *global_chunk_counter += 1;
    *category_chunk_counter += 1;
    let category_chunk_index = *category_chunk_counter;

    let fw = sp.frame_width;
    let fh = sp.frame_height;

    register_static_sprite_location(
        &sp,
        chunk_id,
        fw,
        fh,
        0,
        0,
        category_name,
        ctm_active_rects,
        texture_id_counter,
        address_map,
    );

    let has_normal = sp.normal.is_some();
    let has_specular = sp.specular.is_some();
    let has_overlay = sp.overlay.is_some();
    let has_normal_gl = sp.normal_gl.is_some();
    let has_orm = sp.orm.is_some();
    let has_aux = sp.aux.is_some();

    let mut chunk_meta = AtlasChunkMeta {
        chunk_id,
        category: category_name.to_string(),
        is_animated: false,
        category_chunk_index,
        width: fw,
        height: fh,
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

    let albedo = if sp.albedo.width == fw && sp.albedo.height == fh {
        sp.albedo
    } else {
        sp.albedo.crop(0, 0, fw, fh)
    };

    baked_chunks.push(BakedAtlasChunk {
        chunk_id,
        category: category_name.to_string(),
        is_animated: false,
        category_chunk_index,
        width: fw,
        height: fh,
        albedo,
        normal: exact_layer(sp.normal, fw, fh),
        specular: exact_layer(sp.specular, fw, fh),
        overlay: exact_layer(sp.overlay, fw, fh),
        normal_gl: exact_layer(sp.normal_gl, fw, fh),
        orm: exact_layer(sp.orm, fw, fh),
        aux: exact_layer(sp.aux, fw, fh),
    });
}

/// Builds and bakes static atlas chunks with tiered routing:
/// - Regular sprites are packed via MaxRects (splitting Plain vs PBR when spilling across large sheets).
/// - Oversized / standalone HD sprites receive dedicated non-POT zero-padding chunks (downscaled
///   proportionally only if exceeding the hardware texture ceiling) so a single HD mod texture
///   never aborts precompilation or scene export.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_static_atlas_chunks(
    static_sprites: Vec<DecodedSprite>,
    config: &AtlasBuilderConfig,
    category_name: &str,
    global_chunk_counter: &mut u16,
    texture_id_counter: &mut u32,
    baked_chunks: &mut Vec<BakedAtlasChunk>,
    address_map: &mut AtlasAddressMap,
    warnings: &mut Vec<AtlasBuildWarning>,
) -> Result<(), TextureError> {
    let fallback_id = ResourceLocation::new("mozi", "fallback");
    let is_main_blocks = (category_name == "blocks" || category_name == "scene")
        && !address_map.sprites.contains_key(&fallback_id);
    if static_sprites.is_empty() && !is_main_blocks {
        return Ok(());
    }

    let ctm_active_rects = super::collect_ctm_spritesheet_active_rects(&address_map.ctm_rules);
    let max_standalone = config.max_standalone_dim();

    let mut packed_sprites = Vec::with_capacity(static_sprites.len());
    let mut standalone_sprites = Vec::new();
    for sp in static_sprites {
        if should_use_standalone_chunk(&sp, config) {
            standalone_sprites.push(clamp_standalone_sprite(
                sp,
                category_name,
                max_standalone,
                warnings,
            ));
        } else {
            packed_sprites.push(sp);
        }
    }

    let mut category_chunk_counter = 0usize;

    let has_any_pbr = packed_sprites.iter().any(sprite_has_pbr);
    let has_any_plain = packed_sprites.iter().any(|sp| !sprite_has_pbr(sp));
    let total_packed_area: u64 = packed_sprites
        .iter()
        .map(|sp| {
            let pw = align_to_mip(
                sp.frame_width.saturating_add(config.padding * 2),
                config.mip_level,
            ) as u64;
            let ph = align_to_mip(
                sp.frame_height.saturating_add(config.padding * 2),
                config.mip_level,
            ) as u64;
            pw * ph
        })
        .sum();
    let single_sheet_area = config.max_width as u64 * config.max_height as u64;

    if has_any_pbr && has_any_plain && total_packed_area > single_sheet_area / 2 {
        let (pbr_sprites, plain_sprites): (Vec<_>, Vec<_>) =
            packed_sprites.into_iter().partition(sprite_has_pbr);
        stitch_packed_batch(
            plain_sprites,
            is_main_blocks,
            config,
            category_name,
            &ctm_active_rects,
            global_chunk_counter,
            &mut category_chunk_counter,
            texture_id_counter,
            baked_chunks,
            address_map,
        )?;
        stitch_packed_batch(
            pbr_sprites,
            false,
            config,
            category_name,
            &ctm_active_rects,
            global_chunk_counter,
            &mut category_chunk_counter,
            texture_id_counter,
            baked_chunks,
            address_map,
        )?;
    } else {
        stitch_packed_batch(
            packed_sprites,
            is_main_blocks,
            config,
            category_name,
            &ctm_active_rects,
            global_chunk_counter,
            &mut category_chunk_counter,
            texture_id_counter,
            baked_chunks,
            address_map,
        )?;
    }

    standalone_sprites.sort_by(|a, b| a.sprite_id.cmp(&b.sprite_id));
    for sp in standalone_sprites {
        emit_standalone_chunk(
            sp,
            category_name,
            &ctm_active_rects,
            global_chunk_counter,
            &mut category_chunk_counter,
            texture_id_counter,
            baked_chunks,
            address_map,
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{collect_ctm_spritesheet_active_rects, sprite_is_opaque};
    use crate::RgbaBuffer;
    use mtk_ctm::{ConnectLogic, CtmMethod, CtmRule};
    use mtk_resource::ResourceLocation;

    fn make_8x8_fusion_rule(sheet_id: &ResourceLocation) -> CtmRule {
        // 47 active tiles in the top 6 rows of an 8x8 sheet (leaving row 5 col 7 and rows 6..8 empty).
        let mut rects = Vec::with_capacity(47);
        for idx in 0..47u32 {
            let col = idx % 8;
            let row = idx / 8;
            rects.push([
                col as f32 / 8.0,
                row as f32 / 8.0,
                (col + 1) as f32 / 8.0,
                (row + 1) as f32 / 8.0,
            ]);
        }
        CtmRule {
            name: "test_fusion_full".to_string(),
            source_path: "assets/test/textures/block/casing.png.mcmeta".to_string(),
            priority: 0,
            pack_priority: 0,
            prioritized: true,
            is_overlay: false,
            method: CtmMethod::Full,
            tiles: vec![Some(sheet_id.clone()); 47],
            tile_uv_rects: rects,
            match_blocks: Vec::new(),
            match_tiles: vec![sheet_id.clone()],
            connect_logic: ConnectLogic::SameState,
            connect_blocks: Vec::new(),
            connect_tiles: Vec::new(),
            orientation_mode: Default::default(),
            overlay_layer: Default::default(),
            faces: mtk_core::DirMask::ALL,
            inner_seams: false,
            biomes: None,
            biomes_negated: false,
            height_ranges: None,
            tint_index: None,
            tint_block: None,
        }
    }

    #[test]
    fn ctm_spritesheet_ignores_unused_transparent_cells_for_opacity() {
        let sheet_id = ResourceLocation::new("test", "block/casing");
        let rule = make_8x8_fusion_rule(&sheet_id);
        let active_rects = collect_ctm_spritesheet_active_rects(&[rule]);

        // 128x128 sheet: fill the 47 active 16x16 tiles opaque, leave the 17 unused cells transparent.
        let mut sheet = RgbaBuffer::solid(128, 128, 0, 0, 0, 0);
        for idx in 0..47u32 {
            let x0 = (idx % 8) * 16;
            let y0 = (idx / 8) * 16;
            for y in y0..(y0 + 16) {
                for x in x0..(x0 + 16) {
                    sheet.set_pixel(x, y, [140, 140, 140, 255]);
                }
            }
        }

        // Whole-image check would falsely mark this solid CTM block as non-opaque.
        assert!(!sheet.is_opaque());
        // Active-tile check accurately preserves opacity so face culling stays SolidOpaque.
        assert!(sprite_is_opaque(
            &sheet,
            sheet.height,
            1,
            active_rects.get(&sheet_id).map(Vec::as_slice),
        ));

        // Making a pixel inside an active tile translucent must still report non-opaque.
        sheet.set_pixel(4, 4, [140, 140, 140, 128]);
        assert!(!sprite_is_opaque(
            &sheet,
            sheet.height,
            1,
            active_rects.get(&sheet_id).map(Vec::as_slice),
        ));
    }
}
