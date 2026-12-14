use crate::{AtlasAddressMap, RgbaBuffer, SpriteAlphaMode};
use std::collections::HashMap;

/// For sprite-sheet CTM textures (e.g. Fusion `pieced` 5x1, `horizontal` 4x1, `vertical` 1x4,
/// `simple` 2x2, `full` 8x8, or Chisel `2x2` sheets), narrow `frame_0_uv_bounds` to tile 0
/// (the isolated single-block cell) while keeping `uv_bounds` as the full sheet.
///
/// That way, when CTM is disabled or the texture is sampled directly (e.g. item icons or non-CTM
/// fallback), it renders the clean isolated tile instead of squishing the entire strip onto one face,
/// while active CTM rules still slice sub-rects from the full `uv_bounds`.
pub(super) fn apply_ctm_spritesheet_default_frames(address_map: &mut AtlasAddressMap) {
    let mut updates: Vec<(mtk_resource::ResourceLocation, [f32; 4])> = Vec::new();
    for rule in &address_map.ctm_rules {
        let Some(&[ru0, rv0, ru1, rv1]) = rule.tile_uv_rects.first() else {
            continue;
        };
        if [ru0, rv0, ru1, rv1] == [0.0, 0.0, 1.0, 1.0] {
            continue;
        }
        let Some(Some(tile_loc)) = rule.tiles.first() else {
            continue;
        };
        updates.push((tile_loc.clone(), [ru0, rv0, ru1, rv1]));
    }
    for (tile_loc, [ru0, rv0, ru1, rv1]) in updates {
        if let Some(sprite_loc) = address_map.sprites.get_mut(&tile_loc) {
            if !sprite_loc.is_animated {
                let [u_min, v_min, u_max, v_max] = sprite_loc.uv_bounds;
                let u_span = u_max - u_min;
                let v_span = v_max - v_min;
                sprite_loc.frame_0_uv_bounds = [
                    u_min + ru0 * u_span,
                    v_min + (1.0 - rv1) * v_span,
                    u_min + ru1 * u_span,
                    v_min + (1.0 - rv0) * v_span,
                ];
            }
        }
    }
}

/// Collects active sub-tile UV rects (`[u0, v0, u1, v1]` in top-down image space) for each CTM
/// spritesheet texture so opacity checks inspect only referenced cells and ignore unused transparent
/// padding cells (e.g. the 17 empty cells in an 8x8 Fusion `full` sheet or the 1 empty cell in
/// 8x6 / 12x4 sheets).
pub(crate) fn collect_ctm_spritesheet_active_rects(
    ctm_rules: &[mtk_ctm::CtmRule],
) -> HashMap<mtk_resource::ResourceLocation, Vec<[f32; 4]>> {
    let mut map: HashMap<mtk_resource::ResourceLocation, Vec<[f32; 4]>> = HashMap::new();
    for rule in ctm_rules {
        if rule.tile_uv_rects.is_empty() {
            continue;
        }
        for (tile_opt, &rect) in rule.tiles.iter().zip(rule.tile_uv_rects.iter()) {
            if rect == [0.0, 0.0, 1.0, 1.0] {
                continue;
            }
            if let Some(tile_loc) = tile_opt {
                let entry = map.entry(tile_loc.clone()).or_default();
                if !entry.contains(&rect) {
                    entry.push(rect);
                }
            }
        }
    }
    map
}

/// Evaluates the pixel-accurate [`SpriteAlphaMode`] of a sprite across active sub-tile rects
/// (so unused transparent CTM spritesheet cells do not demote solid blocks to cutout/translucent).
///
/// When `overlay` is present and `albedo` is already 100% opaque (e.g., `grass_block_side` +
/// `grass_block_side_overlay`), the composited surface remains `Opaque` because `overlay.a + 1 * (1 - overlay.a) == 1`.
pub(crate) fn sprite_alpha_mode(
    albedo: &RgbaBuffer,
    overlay: Option<&RgbaBuffer>,
    frame_height: u32,
    frame_count: u32,
    active_rects: Option<&[[f32; 4]]>,
) -> SpriteAlphaMode {
    let base_mode = classify_buffer_active_rects(albedo, frame_height, frame_count, active_rects);
    if base_mode == SpriteAlphaMode::Opaque {
        return SpriteAlphaMode::Opaque;
    }
    if let Some(ov) = overlay {
        let ov_mode = classify_buffer_active_rects(ov, frame_height, frame_count, active_rects);
        return base_mode.merge(ov_mode);
    }
    base_mode
}

fn classify_buffer_active_rects(
    buf: &RgbaBuffer,
    frame_height: u32,
    frame_count: u32,
    active_rects: Option<&[[f32; 4]]>,
) -> SpriteAlphaMode {
    let Some(rects) = active_rects.filter(|r| !r.is_empty()) else {
        return buf.classify_alpha_mode();
    };
    let frames = frame_count.max(1);
    let mut mode = SpriteAlphaMode::Opaque;
    for frame_idx in 0..frames {
        let y_off = frame_idx.saturating_mul(frame_height);
        for &[u0, v0, u1, v1] in rects {
            let x0 = (u0.clamp(0.0, 1.0) * buf.width as f32).round() as u32;
            let y0 = y_off + (v0.clamp(0.0, 1.0) * frame_height as f32).round() as u32;
            let x1 = (u1.clamp(0.0, 1.0) * buf.width as f32).round() as u32;
            let y1 = y_off + (v1.clamp(0.0, 1.0) * frame_height as f32).round() as u32;
            mode = mode.merge(buf.classify_rect_alpha_mode(
                x0,
                y0,
                x1.saturating_sub(x0),
                y1.saturating_sub(y0),
            ));
            if mode == SpriteAlphaMode::Translucent {
                return SpriteAlphaMode::Translucent;
            }
        }
    }
    mode
}

/// Evaluates whether a sprite is opaque, checking only active sub-tile rects when the sprite is
/// a CTM spritesheet so unused transparent cells do not demote solid blocks to translucent.
pub(crate) fn sprite_is_opaque(
    albedo: &RgbaBuffer,
    frame_height: u32,
    frame_count: u32,
    active_rects: Option<&[[f32; 4]]>,
) -> bool {
    let Some(rects) = active_rects.filter(|r| !r.is_empty()) else {
        return albedo.is_opaque();
    };
    let frames = frame_count.max(1);
    for frame_idx in 0..frames {
        let y_off = frame_idx.saturating_mul(frame_height);
        for &[u0, v0, u1, v1] in rects {
            let x0 = (u0.clamp(0.0, 1.0) * albedo.width as f32).round() as u32;
            let y0 = y_off + (v0.clamp(0.0, 1.0) * frame_height as f32).round() as u32;
            let x1 = (u1.clamp(0.0, 1.0) * albedo.width as f32).round() as u32;
            let y1 = y_off + (v1.clamp(0.0, 1.0) * frame_height as f32).round() as u32;
            if !albedo.is_rect_opaque(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)) {
                return false;
            }
        }
    }
    true
}
