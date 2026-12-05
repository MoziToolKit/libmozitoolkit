use super::super::png_bake::bake_item_from_png_bytes;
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
        bake_item_generated_model(&pixels, 4, 4, "minecraft:item/block", &options_greedy).unwrap();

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
