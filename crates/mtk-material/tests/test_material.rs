use mtk_material::MaterialResolver;
use mtk_resource::ResourceLocation;
use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation, SpriteKind};
use std::collections::HashMap;

#[test]
fn test_resolver_and_atlas_projection() {
    let mut address_map = AtlasAddressMap::new();
    let stone_loc = ResourceLocation::new("minecraft", "block/stone");

    address_map.sprites.insert(
        stone_loc.clone(),
        AtlasSpriteLocation {
            chunk_id: 0,
            category: "blocks".to_string(),
            is_animated: false,
            sprite_kind: SpriteKind::StaticAtlas,
            texture_id: 42,
            uv_bounds: [0.0, 0.0, 0.25, 0.25],
            frame_0_uv_bounds: [0.0, 0.0, 0.25, 0.25],
            local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
            frame_uv_step: [0.0, 0.0],
            pixel_rect: [0, 0, 16, 16],
            strip_pixel_rect: [0, 0, 16, 16],
            frame_size: [16, 16],
            frame_count: 1,
            animation: None,
            has_normal: false,
            has_specular: false,
            has_overlay: false,
            average_color: None,
            slot_index: None,
            ..Default::default()
        },
    );

    let mut custom_aliases = HashMap::new();
    custom_aliases.insert(
        "custom_rock_mat".to_string(),
        vec!["block/stone".to_string()],
    );

    let resolved =
        MaterialResolver::resolve("custom_rock_mat", Some(&custom_aliases), &address_map);
    assert!(resolved.is_some());
    let (res_id, sprite) = resolved.unwrap();
    assert_eq!(res_id.path, "block/stone");
    assert_eq!(sprite.chunk_id, 0);
    assert_eq!(sprite.frame_0_uv_bounds, [0.0, 0.0, 0.25, 0.25]);
}

#[test]
fn test_fluid_material_resolver_prioritization() {
    let mut address_map = AtlasAddressMap::new();

    // Painting "water" that would otherwise collide if looked up naively
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "water"),
        AtlasSpriteLocation {
            chunk_id: 99,
            category: "paintings".to_string(),
            texture_id: 999,
            ..Default::default()
        },
    );

    // Block water textures
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "block/water_still"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 201,
            ..Default::default()
        },
    );
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "block/water_flow"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 202,
            ..Default::default()
        },
    );

    // Block lava textures
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "block/lava_still"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 203,
            ..Default::default()
        },
    );
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "block/lava_flow"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 204,
            ..Default::default()
        },
    );

    // 1. "water" resolves to "block/water_still" (chunk 1, id 201), NOT painting (chunk 99)
    let res = MaterialResolver::resolve("water", None, &address_map);
    assert!(res.is_some());
    let (loc, sp) = res.unwrap();
    assert_eq!(loc.path, "block/water_still");
    assert_eq!(sp.texture_id, 201);

    // 2. "flowing_water" resolves to "block/water_flow"
    let res = MaterialResolver::resolve("flowing_water", None, &address_map);
    assert!(res.is_some());
    let (loc, sp) = res.unwrap();
    assert_eq!(loc.path, "block/water_flow");
    assert_eq!(sp.texture_id, 202);

    // 3. "lava" resolves to "block/lava_still"
    let res = MaterialResolver::resolve("lava", None, &address_map);
    assert!(res.is_some());
    let (loc, sp) = res.unwrap();
    assert_eq!(loc.path, "block/lava_still");
    assert_eq!(sp.texture_id, 203);

    // 4. "flowing_lava" resolves to "block/lava_flow"
    let res = MaterialResolver::resolve("flowing_lava", None, &address_map);
    assert!(res.is_some());
    let (loc, sp) = res.unwrap();
    assert_eq!(loc.path, "block/lava_flow");
    assert_eq!(sp.texture_id, 204);
}

#[test]
fn test_special_block_material_aliases() {
    let mut address_map = AtlasAddressMap::new();

    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "entity/end_portal/end_portal"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 301,
            ..Default::default()
        },
    );
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "entity/conduit/base"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 302,
            ..Default::default()
        },
    );
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "entity/banner/banner_base"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 303,
            ..Default::default()
        },
    );
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "block/oak_hanging_sign"),
        AtlasSpriteLocation {
            chunk_id: 1,
            category: "blocks".to_string(),
            texture_id: 304,
            ..Default::default()
        },
    );

    // 1. End portal / Gateway
    let res = MaterialResolver::resolve("end_portal", None, &address_map);
    assert!(res.is_some());
    assert_eq!(res.unwrap().0.path, "entity/end_portal/end_portal");

    let res = MaterialResolver::resolve("minecraft:block/end_portal", None, &address_map);
    assert!(res.is_some());
    assert_eq!(res.unwrap().0.path, "entity/end_portal/end_portal");

    let res = MaterialResolver::resolve("end_gateway", None, &address_map);
    assert!(res.is_some());
    assert_eq!(res.unwrap().0.path, "entity/end_portal/end_portal");

    // 2. Conduit
    let res = MaterialResolver::resolve("conduit", None, &address_map);
    assert!(res.is_some());
    assert_eq!(res.unwrap().0.path, "entity/conduit/base");

    // 3. Banner base
    let res = MaterialResolver::resolve("banner_base", None, &address_map);
    assert!(res.is_some());
    assert_eq!(res.unwrap().0.path, "entity/banner/banner_base");

    // 4. Hanging sign legacy path
    let res = MaterialResolver::resolve("minecraft:entity/signs/hanging/oak", None, &address_map);
    assert!(res.is_some());
    assert_eq!(res.unwrap().0.path, "block/oak_hanging_sign");
}

#[test]
fn test_banner_base_resolves_1_21_flat_entity_path() {
    let mut address_map = AtlasAddressMap::new();
    address_map.sprites.insert(
        ResourceLocation::new("minecraft", "entity/banner_base"),
        AtlasSpriteLocation {
            chunk_id: 15,
            slot_index: None,
            texture_id: 201,
            category: "entities".to_string(),
            is_animated: false,
            sprite_kind: mtk_texture::SpriteKind::StaticAtlas,
            uv_bounds: [0.0, 0.0, 1.0, 1.0],
            frame_0_uv_bounds: [0.0, 0.0, 1.0, 1.0],
            local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
            frame_uv_step: [0.0, 0.0],
            pixel_rect: [0, 0, 64, 64],
            strip_pixel_rect: [0, 0, 64, 64],
            frame_size: [64, 64],
            frame_count: 1,
            animation: None,
            has_normal: false,
            has_specular: false,
            has_overlay: false,
            average_color: None,
            is_opaque: false,
            alpha_mode: None,
        },
    );

    let res = MaterialResolver::resolve("minecraft:entity/banner/banner_base", None, &address_map);
    assert!(res.is_some());
    assert_eq!(res.unwrap().0.path, "entity/banner_base");
}

#[test]
fn test_painting_material_resolver_and_fluid_prevention() {
    let mut atlas = AtlasAddressMap::new();

    // Insert water fluid block
    atlas.sprites.insert(
        ResourceLocation::new("minecraft", "block/water_still"),
        AtlasSpriteLocation {
            chunk_id: 0,
            texture_id: 100,
            frame_0_uv_bounds: [0.0, 0.0, 0.5, 0.5],
            ..Default::default()
        },
    );

    // Insert painting water
    atlas.sprites.insert(
        ResourceLocation::new("minecraft", "painting/water"),
        AtlasSpriteLocation {
            chunk_id: 0,
            texture_id: 200,
            frame_0_uv_bounds: [0.5, 0.5, 1.0, 1.0],
            ..Default::default()
        },
    );

    // Insert painting kebab
    atlas.sprites.insert(
        ResourceLocation::new("minecraft", "painting/kebab"),
        AtlasSpriteLocation {
            chunk_id: 0,
            texture_id: 201,
            frame_0_uv_bounds: [0.0, 0.5, 0.5, 1.0],
            ..Default::default()
        },
    );

    // 1. "minecraft:water" must resolve to block/water_still
    let (res, loc) =
        MaterialResolver::resolve("minecraft:water", None, &atlas).expect("water should resolve");
    assert_eq!(res.path, "block/water_still");
    assert_eq!(loc.texture_id, 100);

    // 2. "minecraft:painting/water" must NOT collide with fluid, must resolve to painting/water
    let (res_p, loc_p) = MaterialResolver::resolve("minecraft:painting/water", None, &atlas)
        .expect("painting/water should resolve");
    assert_eq!(res_p.path, "painting/water");
    assert_eq!(loc_p.texture_id, 200);

    // 3. "minecraft:painting/kebab" resolves to painting/kebab
    let (res_k, loc_k) = MaterialResolver::resolve("minecraft:painting/kebab", None, &atlas)
        .expect("painting/kebab should resolve");
    assert_eq!(res_k.path, "painting/kebab");
    assert_eq!(loc_k.texture_id, 201);
}
