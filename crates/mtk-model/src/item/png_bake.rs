use crate::baker::baked_model::BakedModel;
use crate::error::ModelError;
use crate::parser::json::{ItemTransforms, ModelTransform};

use super::generator::bake_item_generated_model;
use super::options::ItemMeshOptions;

/// Returns the standard default `ItemTransforms` for 2D extruded items (matching vanilla `item/generated.json`).
pub fn default_item_generated_transforms() -> ItemTransforms {
    ItemTransforms {
        thirdperson_righthand: Some(ModelTransform {
            rotation: [0.0, 0.0, 0.0],
            translation: [0.0, 3.0 * 0.0625, 1.0 * 0.0625],
            scale: [0.55, 0.55, 0.55],
        }),
        thirdperson_lefthand: Some(ModelTransform {
            rotation: [0.0, 0.0, 0.0],
            translation: [0.0, 3.0 * 0.0625, 1.0 * 0.0625],
            scale: [0.55, 0.55, 0.55],
        }),
        firstperson_righthand: Some(ModelTransform {
            rotation: [0.0, -90.0, 25.0],
            translation: [1.13 * 0.0625, 3.2 * 0.0625, 1.13 * 0.0625],
            scale: [0.68, 0.68, 0.68],
        }),
        firstperson_lefthand: Some(ModelTransform {
            rotation: [0.0, -90.0, 25.0],
            translation: [1.13 * 0.0625, 3.2 * 0.0625, 1.13 * 0.0625],
            scale: [0.68, 0.68, 0.68],
        }),
        head: Some(ModelTransform {
            rotation: [0.0, 180.0, 0.0],
            translation: [0.0, 13.0 * 0.0625, 7.0 * 0.0625],
            scale: [1.0, 1.0, 1.0],
        }),
        gui: Some(ModelTransform {
            rotation: [0.0, 0.0, 0.0],
            translation: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
        }),
        ground: Some(ModelTransform {
            rotation: [0.0, 0.0, 0.0],
            translation: [0.0, 2.0 * 0.0625, 0.0],
            scale: [0.5, 0.5, 0.5],
        }),
        fixed: Some(ModelTransform {
            rotation: [0.0, 180.0, 0.0],
            translation: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
        }),
        on_shelf: None,
    }
}

/// Decodes a PNG byte slice and bakes an extruded item model.
///
/// When `animation` metadata (`.png.mcmeta`) is present, only playback frame 0 is extracted.
pub fn bake_item_from_png_bytes(
    png_bytes: &[u8],
    texture: &str,
    animation: Option<&mtk_resource::AnimationMetadata>,
    options: &ItemMeshOptions,
) -> Result<BakedModel, ModelError> {
    let img = image::load_from_memory_with_format(png_bytes, image::ImageFormat::Png)
        .map_err(|e| ModelError::ItemBakeError(format!("Failed to decode PNG bytes: {}", e)))?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();

    if let Some(meta) = animation {
        let (fw, fh) = meta.calculate_frame_size(width, height);
        if fw > 0 && fh > 0 && (fw != width || fh != height) && width % fw == 0 && height % fh == 0
        {
            let cols = (width / fw).max(1);
            let rows = (height / fh).max(1);
            let total_frames = (cols * rows).max(1);
            let frame_idx = meta.first_frame_index(total_frames);
            let src_x = (frame_idx % cols) * fw;
            let src_y = (frame_idx / cols) * fh;

            let raw = rgba.as_raw();
            let row_stride = (width as usize) * 4;
            let frame_row_bytes = (fw as usize) * 4;
            let mut frame_pixels = Vec::with_capacity(frame_row_bytes * (fh as usize));
            for y in 0..fh as usize {
                let start = ((src_y as usize + y) * row_stride) + (src_x as usize) * 4;
                frame_pixels.extend_from_slice(&raw[start..start + frame_row_bytes]);
            }
            return bake_item_generated_model(&frame_pixels, fw, fh, texture, options);
        }
    }

    bake_item_generated_model(&rgba, width, height, texture, options)
}
