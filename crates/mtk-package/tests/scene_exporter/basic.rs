use std::collections::HashMap;

use mtk_model::BakedModelDatabase;
use mtk_resource::ResourceLocation;
use mtk_texture::RgbaBuffer;
use mtk_texture::{AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation};
use mtk_voxel_storage::SparseVoxelPayload;

use super::create_sample_cube;
use mtk_package::{export_scene_package, CtmMode, SceneExportRequest, SceneExporterConfig};

#[test]
fn test_build_scene_interchange_pipeline() {
    let mut source_map = AtlasAddressMap::new();
    let chunk_meta = AtlasChunkMeta {
        chunk_id: 0,
        category: "blocks".to_string(),
        is_animated: false,
        category_chunk_index: 1,
        width: 64,
        height: 64,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        has_orm: false,
        has_aux: false,
        has_tint: false,
        pbr: None,
        textures: Vec::new(),
    };
    source_map.chunks.push(chunk_meta);

    let loc_stone = AtlasSpriteLocation {
        chunk_id: 0,
        pixel_rect: [0, 0, 16, 16],
        frame_0_uv_bounds: [0.0, 0.0, 0.25, 0.25],
        ..Default::default()
    };
    let res_stone = ResourceLocation::new("minecraft", "block/stone");
    source_map.sprites.insert(res_stone, loc_stone);

    let loc_dirt = AtlasSpriteLocation {
        chunk_id: 0,
        pixel_rect: [16, 0, 16, 16],
        frame_0_uv_bounds: [0.25, 0.0, 0.5, 0.25],
        ..Default::default()
    };
    let res_dirt = ResourceLocation::new("minecraft", "block/dirt");
    source_map.sprites.insert(res_dirt, loc_dirt);

    let mut source_images = HashMap::new();
    let mut fake_source_sheet = RgbaBuffer::new(64, 64);
    fake_source_sheet.blit(
        &RgbaBuffer::solid(16, 16, 255, 0, 0, 255),
        0,
        0,
        0,
        0,
        16,
        16,
    );
    fake_source_sheet.blit(
        &RgbaBuffer::solid(16, 16, 139, 69, 19, 255),
        0,
        0,
        16,
        0,
        16,
        16,
    );
    source_images.insert("blocks_chunk_001.png".to_string(), fake_source_sheet);

    let stone_model = create_sample_cube("minecraft:stone", "minecraft:block/stone");
    let dirt_model = create_sample_cube("minecraft:dirt", "minecraft:block/dirt");
    let bedrock_model = create_sample_cube("minecraft:bedrock", "minecraft:block/bedrock");

    let mut source_models = BakedModelDatabase::new();
    source_models.insert("minecraft:stone".to_string(), stone_model);
    source_models.insert("minecraft:dirt".to_string(), dirt_model);
    source_models.insert("minecraft:bedrock".to_string(), bedrock_model);

    let mut voxels = SparseVoxelPayload::new();
    voxels.bounds = [0, 0, 0, 16, 16, 16];
    voxels.push(0, 0, 0, "minecraft:stone", "minecraft:plains", None, None);

    let temp_scene = tempfile::NamedTempFile::new().expect("temp scene");
    let config = SceneExporterConfig::default();
    let result = export_scene_package(
        temp_scene.path(),
        SceneExportRequest {
            voxels: &voxels,
            source_models: &source_models,
            source_atlas_map: &source_map,
            atlas_source: &mut source_images,
            config: &config,
            dynamic_entity_atlases: None,
            dynamic_entity_slots: None,
            ctm_mode: CtmMode::Disabled,
        },
    )
    .expect("Export scene interchange");

    assert_eq!(result.tree_shaken_models.len(), 1);
    assert!(result.tree_shaken_models.get("minecraft:stone").is_some());
    assert!(result.tree_shaken_models.get("minecraft:bedrock").is_none());

    assert_eq!(result.sprite_count, 1);
    assert_eq!(result.mini_atlas_textures.len(), 1);

    let remapped_stone = result.tree_shaken_models.get("minecraft:stone").unwrap();
    let up_face = remapped_stone.culled_faces[0][0].clone();
    assert!(up_face.atlas_uvs.is_some());
    let atlas_uvs = up_face.atlas_uvs.unwrap();
    assert!(atlas_uvs[0].x >= 0.0 && atlas_uvs[0].x <= 1.0);
    assert!(atlas_uvs[0].y >= 0.0 && atlas_uvs[0].y <= 1.0);
}

#[test]
fn test_uv_coordinate_formula_orientation() {
    let mut source_map = AtlasAddressMap::new();
    let chunk_meta = AtlasChunkMeta {
        chunk_id: 0,
        category: "blocks".to_string(),
        is_animated: false,
        category_chunk_index: 1,
        width: 32,
        height: 32,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        has_orm: false,
        has_aux: false,
        has_tint: false,
        pbr: None,
        textures: Vec::new(),
    };
    source_map.chunks.push(chunk_meta);

    let loc_stone = AtlasSpriteLocation {
        chunk_id: 0,
        pixel_rect: [0, 16, 16, 16],
        ..Default::default()
    };
    source_map
        .sprites
        .insert(ResourceLocation::new("minecraft", "block/stone"), loc_stone);

    // Vertical asymmetry: a crop that flipped rows would pick the red half instead of the blue.
    let mut sheet = RgbaBuffer::solid(32, 32, 200, 40, 40, 255);
    for y in 16..32 {
        for x in 0..32 {
            sheet.set_pixel(x, y, [40, 40, 200, 255]);
        }
    }
    let mut source_images = HashMap::new();
    source_images.insert("blocks_chunk_001.png".to_string(), sheet);

    let mut source_models = BakedModelDatabase::new();
    source_models.insert(
        "minecraft:stone".to_string(),
        create_sample_cube("minecraft:stone", "minecraft:block/stone"),
    );

    let mut voxels = SparseVoxelPayload::new();
    voxels.push(0, 0, 0, "minecraft:stone", "minecraft:plains", None, None);

    let temp_scene = tempfile::NamedTempFile::new().expect("temp scene");
    let config = SceneExporterConfig::default();
    let result = export_scene_package(
        temp_scene.path(),
        SceneExportRequest {
            voxels: &voxels,
            source_models: &source_models,
            source_atlas_map: &source_map,
            atlas_source: &mut source_images,
            config: &config,
            dynamic_entity_atlases: None,
            dynamic_entity_slots: None,
            ctm_mode: CtmMode::Disabled,
        },
    )
    .expect("Export scene interchange");

    let chunk = result
        .mini_atlas_map
        .chunks
        .iter()
        .find(|chunk| chunk.chunk_id == 0)
        .expect("mini atlas chunk");
    let (cw, ch) = (chunk.width as f32, chunk.height as f32);
    let padding = mtk_texture::AtlasBuilderConfig::padding_for_mip(config.mip_level);

    let fallback_loc = result.mini_atlas_map.lookup_str("mozi:fallback").unwrap();
    // The fallback sprite is pinned to the first slot, so its rect starts at the padding offset.
    assert_eq!(fallback_loc.pixel_rect[0], padding);
    assert_eq!(fallback_loc.pixel_rect[1], padding);

    let loc = result
        .mini_atlas_map
        .lookup_str("minecraft:block/stone")
        .unwrap();
    assert_ne!(
        loc.pixel_rect, fallback_loc.pixel_rect,
        "the two sprites must not share a slot"
    );

    for loc in [&fallback_loc, &loc] {
        let [x, y, w, h] = loc.pixel_rect;
        let [u_min, v_min, u_max, v_max] = loc.frame_0_uv_bounds;
        // Rect -> UV with v flipped: the sprite's top row (smallest y) is the largest v.
        assert!((u_min - x as f32 / cw).abs() < 1e-6, "u_min {u_min}");
        assert!((u_max - (x + w) as f32 / cw).abs() < 1e-6, "u_max {u_max}");
        assert!(
            (v_max - (1.0 - y as f32 / ch)).abs() < 1e-6,
            "v_max {v_max}"
        );
        assert!(
            (v_min - (1.0 - (y + h) as f32 / ch)).abs() < 1e-6,
            "v_min {v_min}"
        );
    }

    // The stone source rect sits in the lower (blue) half of the sheet; a flipped crop would show
    // the red half. This is the only assertion that actually proves the orientation end to end.
    let sheet_png = result
        .mini_atlas_textures
        .iter()
        .find(|(name, _)| name.starts_with("scene_chunk_001") && name.ends_with(".png"))
        .expect("mini atlas sheet");
    let mini_sheet = RgbaBuffer::from_png_bytes(&sheet_png.1).expect("decode mini atlas");
    let [sx, sy, sw, sh] = loc.pixel_rect;
    for py in sy..sy + sh {
        for px in sx..sx + sw {
            assert_eq!(
                mini_sheet.get_pixel(px, py),
                [40, 40, 200, 255],
                "mini atlas texel ({px}, {py}) did not come from the source sprite rect"
            );
        }
    }
}

#[test]
fn test_export_with_overlay_and_animated_strips() {
    let mut source_map = AtlasAddressMap::new();
    let static_chunk_meta = AtlasChunkMeta {
        chunk_id: 0,
        category: "blocks".to_string(),
        is_animated: false,
        category_chunk_index: 1,
        width: 32,
        height: 32,
        has_normal: false,
        has_specular: false,
        has_overlay: true,
        has_orm: false,
        has_aux: false,
        has_tint: true,
        pbr: None,
        textures: Vec::new(),
    };
    let anim_chunk_meta = AtlasChunkMeta {
        chunk_id: 1,
        category: "blocks".to_string(),
        is_animated: true,
        category_chunk_index: 1,
        width: 16,
        height: 32,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        has_orm: false,
        has_aux: false,
        has_tint: true,
        pbr: None,
        textures: Vec::new(),
    };
    source_map.chunks.push(static_chunk_meta);
    source_map.chunks.push(anim_chunk_meta);

    let loc_grass_side = AtlasSpriteLocation {
        chunk_id: 0,
        pixel_rect: [0, 0, 16, 16],
        has_overlay: true,
        ..Default::default()
    };
    source_map.sprites.insert(
        ResourceLocation::new("minecraft", "block/grass_block_side"),
        loc_grass_side,
    );

    let loc_water_static = AtlasSpriteLocation {
        chunk_id: 0,
        pixel_rect: [16, 0, 16, 16],
        is_animated: false,
        ..Default::default()
    };
    source_map.sprites.insert(
        ResourceLocation::new("minecraft", "block/water_still"),
        loc_water_static,
    );

    let loc_water_anim = AtlasSpriteLocation {
        chunk_id: 1,
        is_animated: true,
        strip_pixel_rect: [0, 0, 16, 32],
        frame_size: [16, 16],
        frame_count: 2,
        ..Default::default()
    };
    source_map.anim_sprites.insert(
        ResourceLocation::new("minecraft", "block/water_still"),
        loc_water_anim,
    );

    let mut source_images = HashMap::new();
    let mut static_sheet = RgbaBuffer::new(32, 32);
    static_sheet.blit(
        &RgbaBuffer::solid(16, 16, 120, 80, 50, 255),
        0,
        0,
        0,
        0,
        16,
        16,
    );
    source_images.insert("blocks_chunk_001.png".to_string(), static_sheet);

    let mut overlay_sheet = RgbaBuffer::new(32, 32);
    overlay_sheet.blit(
        &RgbaBuffer::solid(16, 16, 100, 200, 50, 255),
        0,
        0,
        0,
        0,
        16,
        16,
    );
    source_images.insert("blocks_chunk_001_overlay.png".to_string(), overlay_sheet);

    let anim_sheet = RgbaBuffer::solid(16, 32, 50, 100, 200, 255);
    source_images.insert("blocks_anim_chunk_001.png".to_string(), anim_sheet);

    let mut source_models = BakedModelDatabase::new();
    source_models.insert(
        "minecraft:grass_block".to_string(),
        create_sample_cube("minecraft:grass_block", "minecraft:block/grass_block_side"),
    );
    source_models.insert(
        "minecraft:water[level=0]".to_string(),
        create_sample_cube("minecraft:water[level=0]", "minecraft:block/water_still"),
    );

    let mut voxels = SparseVoxelPayload::new();
    voxels.push(
        0,
        0,
        0,
        "minecraft:grass_block",
        "minecraft:plains",
        None,
        None,
    );
    voxels.push(
        0,
        1,
        0,
        "minecraft:water[level=0]",
        "minecraft:plains",
        None,
        None,
    );

    let temp_scene = tempfile::NamedTempFile::new().expect("temp scene");
    let config = SceneExporterConfig::default();
    let result = export_scene_package(
        temp_scene.path(),
        SceneExportRequest {
            voxels: &voxels,
            source_models: &source_models,
            source_atlas_map: &source_map,
            atlas_source: &mut source_images,
            config: &config,
            dynamic_entity_atlases: None,
            dynamic_entity_slots: None,
            ctm_mode: CtmMode::Disabled,
        },
    )
    .expect("Export scene interchange with overlay and anim");

    assert!(result.metadata.has_animated_atlas);
    assert!(result
        .mini_atlas_textures
        .iter()
        .any(|(name, _)| name.contains("_overlay.png")));
    assert!(result
        .mini_atlas_textures
        .iter()
        .any(|(name, _)| name.contains("scene_anim_chunk_") || name.contains("scene_anim_")));
    assert!(result
        .mini_atlas_map
        .anim_sprites
        .contains_key(&ResourceLocation::new("minecraft", "block/water_still")));
}

#[test]
fn test_export_oversized_sprite_uses_standalone_chunk() {
    let mut source_map = AtlasAddressMap::new();
    let chunk_meta = AtlasChunkMeta {
        chunk_id: 0,
        category: "blocks".to_string(),
        is_animated: false,
        category_chunk_index: 1,
        width: 2560,
        height: 512,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        has_orm: false,
        has_aux: false,
        has_tint: true,
        pbr: None,
        textures: Vec::new(),
    };
    source_map.chunks.push(chunk_meta);
    source_map.sprites.insert(
        ResourceLocation::new("modx", "block/hd_sign"),
        AtlasSpriteLocation {
            chunk_id: 0,
            pixel_rect: [0, 0, 2560, 512],
            uv_bounds: [0.0, 0.0, 1.0, 1.0],
            frame_0_uv_bounds: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        },
    );

    let mut source_images = HashMap::new();
    source_images.insert(
        "blocks_chunk_001.png".to_string(),
        RgbaBuffer::solid(2560, 512, 30, 140, 220, 255),
    );

    let mut source_models = BakedModelDatabase::new();
    source_models.insert(
        "modx:hd_sign".to_string(),
        create_sample_cube("modx:hd_sign", "modx:block/hd_sign"),
    );

    let mut voxels = SparseVoxelPayload::new();
    voxels.push(0, 0, 0, "modx:hd_sign", "minecraft:plains", None, None);

    let temp_scene = tempfile::NamedTempFile::new().expect("temp scene");
    // Default max_atlas_size = 2048 < 2560: previously failed with Stitcher error.
    let config = SceneExporterConfig::default();
    let result = export_scene_package(
        temp_scene.path(),
        SceneExportRequest {
            voxels: &voxels,
            source_models: &source_models,
            source_atlas_map: &source_map,
            atlas_source: &mut source_images,
            config: &config,
            dynamic_entity_atlases: None,
            dynamic_entity_slots: None,
            ctm_mode: CtmMode::Disabled,
        },
    )
    .expect("Exporting scene with oversized HD sprite must succeed via standalone chunk");

    let loc = result
        .mini_atlas_map
        .lookup_str("modx:block/hd_sign")
        .expect("hd_sign in mini atlas");
    assert_eq!(loc.pixel_rect, [0, 0, 2560, 512]);
    assert_eq!(loc.uv_bounds, [0.0, 0.0, 1.0, 1.0]);
    let chunk = result
        .mini_atlas_map
        .get_chunk_meta(loc.chunk_id)
        .expect("standalone chunk meta");
    assert_eq!((chunk.width, chunk.height), (2560, 512));
}
