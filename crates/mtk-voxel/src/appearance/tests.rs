use std::collections::HashMap;
use std::sync::Arc;

use glam::{Vec2, Vec3};
use mtk_core::Direction;
use mtk_material::TINT_TYPE_WATER;
use mtk_model::{
    BakedElement, BakedFace, BakedModel, BakedModelDatabase, BakedObjFace, BlockEntityData,
    TransformedBlockLayer,
};
use mtk_resource::ResourceLocation;
use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation, SpriteAlphaMode};

use super::*;

fn atlas_with_sprites(entries: &[(&str, &str, SpriteAlphaMode)]) -> Arc<AtlasAddressMap> {
    let mut atlas = AtlasAddressMap::new();
    for &(key, hex, alpha_mode) in entries {
        let loc = ResourceLocation::parse(key).expect("valid resource location");
        atlas.sprites.insert(
            loc,
            AtlasSpriteLocation {
                average_color: Some(hex.to_string()),
                is_opaque: alpha_mode == SpriteAlphaMode::Opaque,
                alpha_mode: Some(alpha_mode),
                ..Default::default()
            },
        );
    }
    Arc::new(atlas)
}

fn cube_model_with_texture(state: &str, tex: &str, is_opaque: bool) -> BakedModel {
    let mut model = BakedModel {
        block_state: state.to_string(),
        is_cube: true,
        is_opaque,
        ..Default::default()
    };
    let mut faces = HashMap::new();
    for dir in Direction::ALL {
        faces.insert(
            dir,
            BakedFace {
                direction: dir,
                texture: tex.to_string(),
                tint_index: -1,
                ..Default::default()
            },
        );
    }
    model.elements.push(BakedElement {
        from_pos: [0.0; 3],
        to_pos: [1.0; 3],
        faces,
    });
    model
}

#[test]
fn pack_and_hex_parse_roundtrip() {
    assert_eq!(parse_hex_srgb8("#78A45C"), Some([0x78, 0xA4, 0x5C]));
    assert_eq!(parse_hex_srgb8("FF00AA"), Some([0xFF, 0x00, 0xAA]));
    assert_eq!(pack_rgba8(10, 20, 30, 255), 0xFF_1E_14_0A);
}

#[test]
fn water_and_decorations_classify_cleanly() {
    let resolver = BlockAppearanceResolver::new(None, None, None, None);
    let water = resolver.resolve_lod_block("minecraft:water[level=0]");
    assert_eq!(water.kind, BlockAppearanceKind::Translucent);
    assert_eq!(water.face_tint[0], TINT_TYPE_WATER);
    assert_eq!(water.alpha, 180);

    let grass = resolver.resolve_lod_block("minecraft:short_grass");
    assert!(grass.is_air());

    assert!(is_translucent_lod_block("ice"));
    assert!(is_translucent_lod_block("frosted_ice"));
    assert!(is_translucent_lod_block("brittle_ice"));
    assert!(is_translucent_lod_block("glass"));
    assert!(!is_translucent_lod_block("packed_ice"));
    assert!(!is_translucent_lod_block("blue_ice"));
    assert_eq!(translucent_lod_alpha("ice"), 190);
    assert_eq!(translucent_lod_alpha("glass"), 96);
}

#[test]
fn intentional_blank_model_resolves_to_air_not_magenta() {
    let mut db = BakedModelDatabase::new();
    db.insert(
        "yuushya:vending_machine[pos=top]".to_string(),
        BakedModel {
            block_state: "yuushya:vending_machine[pos=top]".to_string(),
            ..Default::default()
        },
    );
    let atlas =
        atlas_with_sprites(&[("minecraft:block/stone", "#787878", SpriteAlphaMode::Opaque)]);
    let resolver = BlockAppearanceResolver::new(Some(Arc::new(db)), Some(atlas), None, None);

    let blank = resolver.resolve_lod_block("yuushya:vending_machine[pos=top]");
    assert!(
        blank.is_air() && !blank.is_unknown,
        "intentional 0-face blank model must resolve to Air, not UNKNOWN magenta: {blank:?}"
    );

    let genuinely_missing = resolver.resolve_lod_block("unknown_mod:nonexistent_block");
    assert!(
        genuinely_missing.is_unknown,
        "genuinely unknown block must still resolve to UNKNOWN"
    );
}

#[test]
fn transformed_blocks_resolve_dominant_layer_color_and_preserve_scaled_decorations() {
    let mut db = BakedModelDatabase::new();
    // Host `yuushya:showblock` has an intentional empty model.
    db.insert(
        "yuushya:showblock[facing=south]".to_string(),
        BakedModel {
            block_state: "yuushya:showblock[facing=south]".to_string(),
            ..Default::default()
        },
    );
    db.insert(
        "yuushya:gray_wall".to_string(),
        cube_model_with_texture("yuushya:gray_wall", "yuushya:block/gray_wall", true),
    );
    db.insert(
        "minecraft:white_carpet".to_string(),
        cube_model_with_texture(
            "minecraft:white_carpet",
            "minecraft:block/white_wool",
            false,
        ),
    );
    let atlas = atlas_with_sprites(&[
        (
            "yuushya:block/gray_wall",
            "#405060",
            SpriteAlphaMode::Opaque,
        ),
        (
            "minecraft:block/white_wool",
            "#ECECEC",
            SpriteAlphaMode::Opaque,
        ),
    ]);
    let resolver = BlockAppearanceResolver::new(Some(Arc::new(db)), Some(atlas), None, None);

    // 1. Full-scale opaque layer + small accent layer -> dominant layer wins, stays Opaque.
    let facade_be = BlockEntityData::TransformedBlocks {
        layers: vec![
            TransformedBlockLayer::new(
                "minecraft:white_carpet",
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [0.2, 0.2, 0.2],
            ),
            TransformedBlockLayer::new(
                "yuushya:gray_wall",
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            ),
        ],
    };
    let facade =
        resolver.resolve_lod_block_with_entity("yuushya:showblock[facing=south]", Some(&facade_be));
    assert!(!facade.is_unknown && !facade.is_air());
    assert_eq!(facade.kind, BlockAppearanceKind::Opaque);
    assert_eq!(facade.face_srgb[0], [0x40, 0x50, 0x60]);

    // 2. Scaled sub-block prop using a carpet (which would be skipped top-level!) must resolve!
    let awning_be = BlockEntityData::TransformedBlocks {
        layers: vec![TransformedBlockLayer::new(
            "minecraft:white_carpet",
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.5, 0.5, 0.5],
        )],
    };
    let awning =
        resolver.resolve_lod_block_with_entity("yuushya:showblock[facing=south]", Some(&awning_be));
    assert!(!awning.is_unknown && !awning.is_air());
    assert_eq!(awning.kind, BlockAppearanceKind::Cutout);
    assert_eq!(awning.face_srgb[0], [0xEC, 0xEC, 0xEC]);

    // 3. Empty layers -> Air (never purple).
    let empty_be = BlockEntityData::TransformedBlocks { layers: Vec::new() };
    let empty =
        resolver.resolve_lod_block_with_entity("yuushya:showblock[facing=south]", Some(&empty_be));
    assert!(empty.is_air() && !empty.is_unknown);
}

#[test]
fn obj_model_and_missing_face_skip_resolve_real_average_color() {
    let mut db = BakedModelDatabase::new();

    // 1. Wavefront OBJ-only mod model (`elements` empty, `obj_faces` non-empty).
    db.insert(
        "mymod:obj_statue".to_string(),
        BakedModel {
            block_state: "mymod:obj_statue".to_string(),
            is_opaque: false,
            obj_faces: vec![
                BakedObjFace {
                    direction: Direction::Up,
                    vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Z],
                    normal: Vec3::Y,
                    uvs: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
                    texture: "mymod:block/bronze".to_string(),
                    tint_index: -1,
                    atlas_uvs: None,
                    atlas_chunk_id: None,
                    atlas_texture_id: None,
                },
                BakedObjFace {
                    direction: Direction::East,
                    vertices: vec![Vec3::ZERO, Vec3::Y, Vec3::Z],
                    normal: Vec3::X,
                    uvs: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
                    texture: "mymod:block/pedestal".to_string(),
                    tint_index: -1,
                    atlas_uvs: None,
                    atlas_chunk_id: None,
                    atlas_texture_id: None,
                },
            ],
            ..Default::default()
        },
    );

    // 2. Model whose first element has a stray Blockbench `#missing` face followed by real faces.
    let mut mixed = BakedModel {
        block_state: "yuushya:freezer".to_string(),
        is_opaque: false,
        ..Default::default()
    };
    let mut missing_faces = HashMap::new();
    missing_faces.insert(
        Direction::Up,
        BakedFace {
            direction: Direction::Up,
            texture: "missing".to_string(),
            tint_index: -1,
            ..Default::default()
        },
    );
    mixed.elements.push(BakedElement {
        from_pos: [0.0; 3],
        to_pos: [1.0; 3],
        faces: missing_faces,
    });
    let mut valid_faces = HashMap::new();
    valid_faces.insert(
        Direction::Up,
        BakedFace {
            direction: Direction::Up,
            texture: "yuushya:block/freezer_body".to_string(),
            tint_index: -1,
            ..Default::default()
        },
    );
    mixed.elements.push(BakedElement {
        from_pos: [0.0; 3],
        to_pos: [1.0; 3],
        faces: valid_faces,
    });
    db.insert("yuushya:freezer".to_string(), mixed);

    let atlas = atlas_with_sprites(&[
        ("mymod:block/bronze", "#B07030", SpriteAlphaMode::Opaque),
        ("mymod:block/pedestal", "#333333", SpriteAlphaMode::Opaque),
        (
            "yuushya:block/freezer_body",
            "#DDEEFF",
            SpriteAlphaMode::Opaque,
        ),
    ]);
    let resolver = BlockAppearanceResolver::new(Some(Arc::new(db)), Some(atlas), None, None);

    let obj = resolver.resolve_lod_block("mymod:obj_statue");
    assert!(!obj.is_unknown && !obj.is_air());
    assert_eq!(obj.face_srgb[0], [0xB0, 0x70, 0x30]);
    assert_eq!(obj.face_srgb[1], [0x33, 0x33, 0x33]);

    let freezer = resolver.resolve_lod_block("yuushya:freezer");
    assert!(!freezer.is_unknown && !freezer.is_air());
    assert_eq!(freezer.face_srgb[0], [0xDD, 0xEE, 0xFF]);
}

#[test]
fn builtin_block_entity_with_empty_json_model_resolves_via_registry() {
    let mut db = BakedModelDatabase::new();
    // Simulate vanilla empty JSON model for decorated_pot.
    db.insert(
        "minecraft:decorated_pot".to_string(),
        BakedModel {
            block_state: "minecraft:decorated_pot".to_string(),
            ..Default::default()
        },
    );
    let atlas = atlas_with_sprites(&[
        (
            "minecraft:entity/decorated_pot/decorated_pot_base",
            "#9A5842",
            SpriteAlphaMode::Opaque,
        ),
        (
            "minecraft:entity/decorated_pot/decorated_pot_side",
            "#A86048",
            SpriteAlphaMode::Opaque,
        ),
    ]);
    let resolver = BlockAppearanceResolver::new(Some(Arc::new(db)), Some(atlas), None, None);

    let pot = resolver.resolve_lod_block("minecraft:decorated_pot");
    assert!(!pot.is_unknown && !pot.is_air());
    assert_eq!(pot.kind, BlockAppearanceKind::Cutout);
}
