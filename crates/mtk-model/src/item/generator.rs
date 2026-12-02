#![forbid(unsafe_code)]
//! Procedural 2D extruded item model generator with 2D/1D greedy meshing.
//!
//! Mirrors `ItemModelGenerator` from vanilla Minecraft (1.21+ `builtin/generated` and
//! `minecraft:item/generated`), but applies:
//! 1. 2D Greedy Meshing to merge coplanar front (South) and back (North) quads;
//! 2. 1D Greedy Span Merging to merge adjacent perimeter side quads (Up, Down, Left, Right);
//! 3. Edge UV shrink protection to eliminate color bleeding across alpha boundaries;
//! 4. Canonical `[0, 1]` block-space coordinate layout centered around `(0.5, 0.5, 0.5)` with
//!    standard $1/16$ block thickness (matching vanilla `ItemModelGenerator`).

use std::collections::HashMap;

use glam::{Vec2, Vec3};
use mtk_core::{greedy_mesh_2d_mask, greedy_span_1d, Direction, GreedyRect};

use super::options::ItemMeshOptions;
use crate::baker::baked_model::element::{BakedElement, BakedFace};
use crate::baker::BakedModel;
use crate::error::ModelError;

/// Bakes a 2D extruded item model from a flat RGBA8 pixel buffer.
///
/// * `pixels`: Row-major RGBA8 contiguous bytes (`length >= width * height * 4`).
/// * `width`: Image width in pixels.
/// * `height`: Image height in pixels.
/// * `texture`: Canonical texture identifier (e.g. `"minecraft:item/diamond_sword"`).
/// * `options`: Baking options controlling thickness, greedy merging, and UV shrink.
pub fn bake_item_generated_model(
    pixels: &[u8],
    width: u32,
    height: u32,
    texture: &str,
    options: &ItemMeshOptions,
) -> Result<BakedModel, ModelError> {
    let expected_len = (width as usize) * (height as usize) * 4;
    if pixels.len() < expected_len {
        return Err(ModelError::ItemBakeError(format!(
            "Pixel buffer too short: expected {} bytes for {}x{}, got {}",
            expected_len,
            width,
            height,
            pixels.len()
        )));
    }

    if width == 0 || height == 0 {
        return Ok(BakedModel {
            block_state: texture.to_string(),
            ..Default::default()
        });
    }

    let w_usize = width as usize;
    let h_usize = height as usize;

    // 1. Extract opacity mask based on alpha threshold
    let mut solid_mask = vec![false; w_usize * h_usize];
    let mut solid_count = 0;
    for y in 0..h_usize {
        for x in 0..w_usize {
            let a = pixels[(y * w_usize + x) * 4 + 3];
            if a >= options.alpha_threshold {
                solid_mask[y * w_usize + x] = true;
                solid_count += 1;
            }
        }
    }

    if solid_count == 0 {
        return Ok(BakedModel {
            block_state: texture.to_string(),
            ..Default::default()
        });
    }

    let half_depth = options.depth * 0.5;
    let z_front = 0.5 + half_depth;
    let z_back = 0.5 - half_depth;
    let dx = 1.0 / (width as f32);
    let dy = 1.0 / (height as f32);

    let mut elements = Vec::new();

    // 2. Generate front (South, +Z) and back (North, -Z) faces
    let front_back_rects = if options.use_greedy_meshing {
        greedy_mesh_2d_mask(&solid_mask, width, height)
    } else {
        // Fallback: 1 quad per solid pixel
        let mut unmerged = Vec::with_capacity(solid_count);
        for y in 0..h_usize {
            for x in 0..w_usize {
                if solid_mask[y * w_usize + x] {
                    unmerged.push(GreedyRect::new(x as u32, y as u32, 1, 1));
                }
            }
        }
        unmerged
    };

    for rect in front_back_rects {
        let x0 = (rect.x as f32) * dx;
        let x1 = ((rect.x + rect.w) as f32) * dx;
        let y0 = 1.0 - ((rect.y + rect.h) as f32) * dy;
        let y1 = 1.0 - (rect.y as f32) * dy;

        let u0 = (rect.x as f32) / (width as f32);
        let u1 = ((rect.x + rect.w) as f32) / (width as f32);
        let v0 = (rect.y as f32) / (height as f32);
        let v1 = ((rect.y + rect.h) as f32) / (height as f32);

        // --- South Face (Front, +Z) ---
        let south_face = BakedFace {
            direction: Direction::South,
            texture: texture.to_string(),
            uv_rot: 0.0,
            uv_bounds: [u0 * 16.0, v0 * 16.0, u1 * 16.0, v1 * 16.0],
            tint_index: -1,
            cullface: None,
            vertices: [
                Vec3::new(x0, y1, z_front), // Top-Left
                Vec3::new(x0, y0, z_front), // Bottom-Left
                Vec3::new(x1, y0, z_front), // Bottom-Right
                Vec3::new(x1, y1, z_front), // Top-Right
            ],
            uvs: [
                Vec2::new(u0, v0),
                Vec2::new(u0, v1),
                Vec2::new(u1, v1),
                Vec2::new(u1, v0),
            ],
            normal: Vec3::Z,
            atlas_uvs: None,
            atlas_chunk_id: None,
            atlas_texture_id: None,
        };

        let mut south_faces = HashMap::with_capacity(1);
        south_faces.insert(Direction::South, south_face);
        elements.push(BakedElement {
            from_pos: [x0, y0, z_front],
            to_pos: [x1, y1, z_front],
            faces: south_faces,
        });

        // --- North Face (Back, -Z, horizontally flipped UVs for canonical back texture alignment) ---
        let north_face = BakedFace {
            direction: Direction::North,
            texture: texture.to_string(),
            uv_rot: 0.0,
            uv_bounds: [u0 * 16.0, v0 * 16.0, u1 * 16.0, v1 * 16.0],
            tint_index: -1,
            cullface: None,
            vertices: [
                Vec3::new(x1, y1, z_back), // Top-Left from back view
                Vec3::new(x1, y0, z_back), // Bottom-Left from back view
                Vec3::new(x0, y0, z_back), // Bottom-Right from back view
                Vec3::new(x0, y1, z_back), // Top-Right from back view
            ],
            uvs: [
                Vec2::new(u1, v0),
                Vec2::new(u1, v1),
                Vec2::new(u0, v1),
                Vec2::new(u0, v0),
            ],
            normal: Vec3::NEG_Z,
            atlas_uvs: None,
            atlas_chunk_id: None,
            atlas_texture_id: None,
        };

        let mut north_faces = HashMap::with_capacity(1);
        north_faces.insert(Direction::North, north_face);
        elements.push(BakedElement {
            from_pos: [x0, y0, z_back],
            to_pos: [x1, y1, z_back],
            faces: north_faces,
        });
    }

    // 3. Generate extruded perimeter side quads (Up, Down, West, East)
    let shrink_u = options.uv_shrink / (width as f32);
    let shrink_v = options.uv_shrink / (height as f32);

    // --- UP Sides (+Y, facing upwards) ---
    // A pixel at (x, y) has an UP edge if y == 0 || !solid_mask[(y - 1) * w + x]
    for y in 0..h_usize {
        let mut row_up_mask = vec![false; w_usize];
        for x in 0..w_usize {
            if solid_mask[y * w_usize + x] && (y == 0 || !solid_mask[(y - 1) * w_usize + x]) {
                row_up_mask[x] = true;
            }
        }

        let spans = if options.use_greedy_meshing {
            greedy_span_1d(&row_up_mask)
        } else {
            row_up_mask
                .iter()
                .enumerate()
                .filter(|(_, &v)| v)
                .map(|(x, _)| (x as u32, 1))
                .collect()
        };

        let y_top = 1.0 - (y as f32) * dy;
        let v_center0 = (y as f32) / (height as f32) + shrink_v;
        let v_center1 = ((y + 1) as f32) / (height as f32) - shrink_v;

        for (x_start, span_w) in spans {
            let x0 = (x_start as f32) * dx;
            let x1 = ((x_start + span_w) as f32) * dx;
            let u0 = (x_start as f32) / (width as f32) + shrink_u;
            let u1 = ((x_start + span_w) as f32) / (width as f32) - shrink_u;

            let face = BakedFace {
                direction: Direction::Up,
                texture: texture.to_string(),
                uv_rot: 0.0,
                uv_bounds: [u0 * 16.0, v_center0 * 16.0, u1 * 16.0, v_center1 * 16.0],
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(x0, y_top, z_back),
                    Vec3::new(x0, y_top, z_front),
                    Vec3::new(x1, y_top, z_front),
                    Vec3::new(x1, y_top, z_back),
                ],
                uvs: [
                    Vec2::new(u0, v_center0),
                    Vec2::new(u0, v_center1),
                    Vec2::new(u1, v_center1),
                    Vec2::new(u1, v_center0),
                ],
                normal: Vec3::Y,
                atlas_uvs: None,
                atlas_chunk_id: None,
                atlas_texture_id: None,
            };

            let mut faces = HashMap::with_capacity(1);
            faces.insert(Direction::Up, face);
            elements.push(BakedElement {
                from_pos: [x0, y_top, z_back],
                to_pos: [x1, y_top, z_front],
                faces,
            });
        }
    }

    // --- DOWN Sides (-Y, facing downwards) ---
    // A pixel at (x, y) has a DOWN edge if y == h - 1 || !solid_mask[(y + 1) * w + x]
    for y in 0..h_usize {
        let mut row_down_mask = vec![false; w_usize];
        for x in 0..w_usize {
            if solid_mask[y * w_usize + x]
                && (y + 1 == h_usize || !solid_mask[(y + 1) * w_usize + x])
            {
                row_down_mask[x] = true;
            }
        }

        let spans = if options.use_greedy_meshing {
            greedy_span_1d(&row_down_mask)
        } else {
            row_down_mask
                .iter()
                .enumerate()
                .filter(|(_, &v)| v)
                .map(|(x, _)| (x as u32, 1))
                .collect()
        };

        let y_bottom = 1.0 - ((y + 1) as f32) * dy;
        let v_center0 = (y as f32) / (height as f32) + shrink_v;
        let v_center1 = ((y + 1) as f32) / (height as f32) - shrink_v;

        for (x_start, span_w) in spans {
            let x0 = (x_start as f32) * dx;
            let x1 = ((x_start + span_w) as f32) * dx;
            let u0 = (x_start as f32) / (width as f32) + shrink_u;
            let u1 = ((x_start + span_w) as f32) / (width as f32) - shrink_u;

            let face = BakedFace {
                direction: Direction::Down,
                texture: texture.to_string(),
                uv_rot: 0.0,
                uv_bounds: [u0 * 16.0, v_center0 * 16.0, u1 * 16.0, v_center1 * 16.0],
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(x0, y_bottom, z_front),
                    Vec3::new(x0, y_bottom, z_back),
                    Vec3::new(x1, y_bottom, z_back),
                    Vec3::new(x1, y_bottom, z_front),
                ],
                uvs: [
                    Vec2::new(u0, v_center1),
                    Vec2::new(u0, v_center0),
                    Vec2::new(u1, v_center0),
                    Vec2::new(u1, v_center1),
                ],
                normal: Vec3::NEG_Y,
                atlas_uvs: None,
                atlas_chunk_id: None,
                atlas_texture_id: None,
            };

            let mut faces = HashMap::with_capacity(1);
            faces.insert(Direction::Down, face);
            elements.push(BakedElement {
                from_pos: [x0, y_bottom, z_back],
                to_pos: [x1, y_bottom, z_front],
                faces,
            });
        }
    }

    // --- WEST Sides (-X, facing left) ---
    // A pixel at (x, y) has a WEST edge if x == 0 || !solid_mask[y * w + (x - 1)]
    for x in 0..w_usize {
        let mut col_west_mask = vec![false; h_usize];
        for y in 0..h_usize {
            if solid_mask[y * w_usize + x] && (x == 0 || !solid_mask[y * w_usize + (x - 1)]) {
                col_west_mask[y] = true;
            }
        }

        let spans = if options.use_greedy_meshing {
            greedy_span_1d(&col_west_mask)
        } else {
            col_west_mask
                .iter()
                .enumerate()
                .filter(|(_, &v)| v)
                .map(|(y, _)| (y as u32, 1))
                .collect()
        };

        let x_left = (x as f32) * dx;
        let u_center0 = (x as f32) / (width as f32) + shrink_u;
        let u_center1 = ((x + 1) as f32) / (width as f32) - shrink_u;

        for (y_start, span_h) in spans {
            let y_bot = 1.0 - ((y_start + span_h) as f32) * dy;
            let y_top = 1.0 - (y_start as f32) * dy;
            let v0 = (y_start as f32) / (height as f32) + shrink_v;
            let v1 = ((y_start + span_h) as f32) / (height as f32) - shrink_v;

            let face = BakedFace {
                direction: Direction::West,
                texture: texture.to_string(),
                uv_rot: 0.0,
                uv_bounds: [u_center0 * 16.0, v0 * 16.0, u_center1 * 16.0, v1 * 16.0],
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(x_left, y_top, z_back),
                    Vec3::new(x_left, y_bot, z_back),
                    Vec3::new(x_left, y_bot, z_front),
                    Vec3::new(x_left, y_top, z_front),
                ],
                uvs: [
                    Vec2::new(u_center0, v0),
                    Vec2::new(u_center0, v1),
                    Vec2::new(u_center1, v1),
                    Vec2::new(u_center1, v0),
                ],
                normal: Vec3::NEG_X,
                atlas_uvs: None,
                atlas_chunk_id: None,
                atlas_texture_id: None,
            };

            let mut faces = HashMap::with_capacity(1);
            faces.insert(Direction::West, face);
            elements.push(BakedElement {
                from_pos: [x_left, y_bot, z_back],
                to_pos: [x_left, y_top, z_front],
                faces,
            });
        }
    }

    // --- EAST Sides (+X, facing right) ---
    // A pixel at (x, y) has an EAST edge if x + 1 == w || !solid_mask[y * w + (x + 1)]
    for x in 0..w_usize {
        let mut col_east_mask = vec![false; h_usize];
        for y in 0..h_usize {
            if solid_mask[y * w_usize + x]
                && (x + 1 == w_usize || !solid_mask[y * w_usize + (x + 1)])
            {
                col_east_mask[y] = true;
            }
        }

        let spans = if options.use_greedy_meshing {
            greedy_span_1d(&col_east_mask)
        } else {
            col_east_mask
                .iter()
                .enumerate()
                .filter(|(_, &v)| v)
                .map(|(y, _)| (y as u32, 1))
                .collect()
        };

        let x_right = ((x + 1) as f32) * dx;
        let u_center0 = (x as f32) / (width as f32) + shrink_u;
        let u_center1 = ((x + 1) as f32) / (width as f32) - shrink_u;

        for (y_start, span_h) in spans {
            let y_bot = 1.0 - ((y_start + span_h) as f32) * dy;
            let y_top = 1.0 - (y_start as f32) * dy;
            let v0 = (y_start as f32) / (height as f32) + shrink_v;
            let v1 = ((y_start + span_h) as f32) / (height as f32) - shrink_v;

            let face = BakedFace {
                direction: Direction::East,
                texture: texture.to_string(),
                uv_rot: 0.0,
                uv_bounds: [u_center0 * 16.0, v0 * 16.0, u_center1 * 16.0, v1 * 16.0],
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(x_right, y_top, z_front),
                    Vec3::new(x_right, y_bot, z_front),
                    Vec3::new(x_right, y_bot, z_back),
                    Vec3::new(x_right, y_top, z_back),
                ],
                uvs: [
                    Vec2::new(u_center1, v0),
                    Vec2::new(u_center1, v1),
                    Vec2::new(u_center0, v1),
                    Vec2::new(u_center0, v0),
                ],
                normal: Vec3::X,
                atlas_uvs: None,
                atlas_chunk_id: None,
                atlas_texture_id: None,
            };

            let mut faces = HashMap::with_capacity(1);
            faces.insert(Direction::East, face);
            elements.push(BakedElement {
                from_pos: [x_right, y_bot, z_back],
                to_pos: [x_right, y_top, z_front],
                faces,
            });
        }
    }

    Ok(BakedModel {
        block_state: texture.to_string(),
        elements,
        is_cube: false,
        is_opaque: false,
        is_emissive: false,
        transforms: default_item_generated_transforms(),
        gui_light: Some(crate::parser::model_json::GuiLight::Front),
        ..Default::default()
    })
}

/// Returns the standard default `ItemTransforms` for 2D extruded items (matching vanilla `item/generated.json`).
pub fn default_item_generated_transforms() -> crate::parser::model_json::ItemTransforms {
    use crate::parser::model_json::{ItemTransforms, ModelTransform};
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
/// When `animation` metadata (`.png.mcmeta`) is present, only playback frame 0 is extracted
/// (honoring explicit `width`/`height` and `frames` ordering, matching atlas `frame_0_uv_bounds`)
/// so animated sprite strips such as SPBR's `16×128` `soul_campfire.png` are never squashed
/// vertically across multiple frames.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bake_empty_or_transparent_image() {
        let pixels = vec![0u8; 16 * 16 * 4];
        let model = bake_item_generated_model(
            &pixels,
            16,
            16,
            "minecraft:item/empty",
            &ItemMeshOptions::default(),
        )
        .unwrap();
        assert_eq!(model.elements.len(), 0);
    }

    #[test]
    fn test_bake_single_pixel_creates_closed_box() {
        let mut pixels = vec![0u8; 4 * 4 * 4];
        // 1 solid pixel at (x=1, y=1) in 4x4
        let (px, py) = (1usize, 1usize);
        let idx = (py * 4 + px) * 4;
        pixels[idx] = 255;
        pixels[idx + 1] = 0;
        pixels[idx + 2] = 0;
        pixels[idx + 3] = 255;

        let model = bake_item_generated_model(
            &pixels,
            4,
            4,
            "minecraft:item/test",
            &ItemMeshOptions::default(),
        )
        .unwrap();

        // 6 faces: South, North, Up, Down, West, East
        assert_eq!(model.elements.len(), 6);

        let dirs: Vec<Direction> = model
            .elements
            .iter()
            .flat_map(|el| el.faces.keys())
            .copied()
            .collect();
        assert!(dirs.contains(&Direction::South));
        assert!(dirs.contains(&Direction::North));
        assert!(dirs.contains(&Direction::Up));
        assert!(dirs.contains(&Direction::Down));
        assert!(dirs.contains(&Direction::West));
        assert!(dirs.contains(&Direction::East));
    }

    #[test]
    fn test_greedy_meshing_merges_solid_block() {
        // 4x4 solid block
        let pixels = vec![255u8; 4 * 4 * 4];
        let options_greedy = ItemMeshOptions {
            use_greedy_meshing: true,
            ..Default::default()
        };
        let model_greedy =
            bake_item_generated_model(&pixels, 4, 4, "minecraft:item/block", &options_greedy)
                .unwrap();

        // With greedy meshing, the 4x4 block is:
        // 1 front face, 1 back face, 1 up face, 1 down face, 1 west face, 1 east face = 6 elements!
        assert_eq!(model_greedy.elements.len(), 6);

        // Without greedy meshing:
        // 16 front faces + 16 back faces + 4 up + 4 down + 4 west + 4 east = 48 elements!
        let options_no_greedy = ItemMeshOptions {
            use_greedy_meshing: false,
            ..Default::default()
        };
        let model_no_greedy =
            bake_item_generated_model(&pixels, 4, 4, "minecraft:item/block", &options_no_greedy)
                .unwrap();
        assert_eq!(model_no_greedy.elements.len(), 48);

        // Reduction ratio: 6 / 48 = 87.5% reduction!
    }

    #[test]
    fn test_animated_sprite_strip_crops_to_first_playback_frame() {
        // Construct a 4x16 vertical strip (4 frames of 4x4):
        // Frame 0: single pixel at (0, 0)
        // Frame 2: single pixel at (3, 3)
        // Frames 1 & 3: fully solid (would produce completely different geometry if not cropped)
        let mut img = image::RgbaImage::new(4, 16);
        // Frame 0 (y=0..4): 1 pixel at (0, 0)
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        // Frame 1 (y=4..8): solid
        for y in 4..8 {
            for x in 0..4 {
                img.put_pixel(x, y, image::Rgba([0, 255, 0, 255]));
            }
        }
        // Frame 2 (y=8..12): 1 pixel at (3, 3)
        img.put_pixel(3, 11, image::Rgba([0, 0, 255, 255]));
        // Frame 3 (y=12..16): solid
        for y in 12..16 {
            for x in 0..4 {
                img.put_pixel(x, y, image::Rgba([255, 255, 0, 255]));
            }
        }

        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();

        // Default mcmeta (frametime: 2) -> extracts frame 0 (pixel at x=0, y_top=1.0, height=0.25)
        let meta_default =
            mtk_resource::AnimationMetadata::parse_mcmeta_json(r#"{"animation":{"frametime":2}}"#)
                .unwrap();
        let baked_f0 = bake_item_from_png_bytes(
            &png_bytes,
            "minecraft:item/soul_campfire",
            Some(&meta_default),
            &ItemMeshOptions::default(),
        )
        .unwrap();
        assert_eq!(
            baked_f0.elements.len(),
            6,
            "frame 0 has 1 pixel => 6 faces (must not include frames 1..3)"
        );
        let south_f0 = baked_f0
            .elements
            .iter()
            .find_map(|el| el.faces.get(&Direction::South))
            .expect("must have South face");
        let min_y_f0 = south_f0
            .vertices
            .iter()
            .map(|v| v.y)
            .fold(f32::INFINITY, f32::min);
        let max_y_f0 = south_f0
            .vertices
            .iter()
            .map(|v| v.y)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (max_y_f0 - min_y_f0 - 0.25).abs() < 1e-5,
            "single pixel in 4x4 frame must span 0.25 in Y, got {}",
            max_y_f0 - min_y_f0
        );
        assert!((max_y_f0 - 1.0).abs() < 1e-5);

        // Explicit frames: [2, 1, 0] -> extracts frame 2 (pixel at x=3, y_bot=0.0..0.25)
        let meta_reordered = mtk_resource::AnimationMetadata::parse_mcmeta_json(
            r#"{"animation":{"frametime":2,"frames":[2,1,0]}}"#,
        )
        .unwrap();
        let baked_f2 = bake_item_from_png_bytes(
            &png_bytes,
            "minecraft:item/soul_campfire",
            Some(&meta_reordered),
            &ItemMeshOptions::default(),
        )
        .unwrap();
        assert_eq!(baked_f2.elements.len(), 6);
        let south_f2 = baked_f2
            .elements
            .iter()
            .find_map(|el| el.faces.get(&Direction::South))
            .expect("must have South face");
        let min_y_f2 = south_f2
            .vertices
            .iter()
            .map(|v| v.y)
            .fold(f32::INFINITY, f32::min);
        let max_y_f2 = south_f2
            .vertices
            .iter()
            .map(|v| v.y)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            min_y_f2.abs() < 1e-5 && (max_y_f2 - 0.25).abs() < 1e-5,
            "reordered frame 2 pixel must sit at bottom [0.0..0.25], got [{min_y_f2}..{max_y_f2}]"
        );
    }
}
