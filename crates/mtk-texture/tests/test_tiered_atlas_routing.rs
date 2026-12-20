//! Tiered atlas routing, standalone HD chunks, hardware-ceiling downscaling,
//! PBR multi-chunk isolation, and fault-tolerant decoding tests.

use mtk_resource::{
    AnimationMetadata, AtlasDefinition, MemoryPack, ResourceLocation, ResourcePackStack,
};
use mtk_texture::{
    AtlasBuildWarning, AtlasBuilder, AtlasBuilderConfig, DecodedSprite, RgbaBuffer,
    DEFAULT_MAX_STANDALONE_DIM,
};

fn solid_sprite(id: &str, w: u32, h: u32, rgba: [u8; 4]) -> DecodedSprite {
    DecodedSprite::simple(
        ResourceLocation::parse(id).expect("id"),
        RgbaBuffer::solid(w, h, rgba[0], rgba[1], rgba[2], rgba[3]),
        w,
        h,
    )
}

#[test]
fn oversized_static_sprite_routes_to_standalone_non_pot_chunk_without_padding() {
    let small_id = ResourceLocation::parse("minecraft:block/stone").unwrap();
    let wide_id = ResourceLocation::parse("londonunderground:block/stairs/steps_dirty").unwrap();
    let exact_max_id = ResourceLocation::parse("mtr:vehicle/a320").unwrap();

    // Small max_atlas (512x512) with padding=2:
    // - 16x16 packs into chunk 0 alongside mozi:fallback
    // - 700x250 exceeds 512 -> standalone exact 700x250 (non-POT, zero padding)
    // - 512x512 + padding (516x516) exceeds 512 -> standalone exact 512x512 (zero padding)
    let sprites = vec![
        solid_sprite("minecraft:block/stone", 16, 16, [120, 120, 120, 255]),
        solid_sprite(
            "londonunderground:block/stairs/steps_dirty",
            700,
            250,
            [200, 100, 50, 255],
        ),
        solid_sprite("mtr:vehicle/a320", 512, 512, [40, 80, 200, 255]),
    ];

    let baked = AtlasBuilder::new(AtlasBuilderConfig::production(512, 512, 0))
        .build_from_sprites_with_category(sprites, "blocks")
        .expect("oversized static sprites must succeed via standalone chunks");

    assert!(
        baked.warnings.is_empty(),
        "sprites within 8192px ceiling must not downscale"
    );

    // Chunk 0 remains packed with fallback pinned at slot 0.
    let fb = baked.address_map.lookup_fallback().expect("fallback");
    assert_eq!(fb.chunk_id, 0);
    assert_eq!(fb.texture_id, 0);

    let stone = baked.address_map.lookup_static(&small_id).expect("stone");
    assert_eq!(stone.chunk_id, 0);

    // Wide non-POT sprite gets its own exact 700x250 chunk with [0,0,1,1] UVs and no padding.
    let wide = baked.address_map.lookup_static(&wide_id).expect("wide");
    assert_ne!(wide.chunk_id, 0);
    assert_eq!(wide.pixel_rect, [0, 0, 700, 250]);
    assert_eq!(wide.uv_bounds, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(wide.frame_0_uv_bounds, [0.0, 0.0, 1.0, 1.0]);
    let wide_chunk = baked
        .chunks
        .iter()
        .find(|c| c.chunk_id == wide.chunk_id)
        .expect("wide chunk");
    assert_eq!((wide_chunk.width, wide_chunk.height), (700, 250));

    // Exact-max sprite (512x512 with padding=2) also gets a zero-padding 512x512 standalone chunk.
    let exact = baked
        .address_map
        .lookup_static(&exact_max_id)
        .expect("exact");
    assert_ne!(exact.chunk_id, 0);
    assert_ne!(exact.chunk_id, wide.chunk_id);
    assert_eq!(exact.pixel_rect, [0, 0, 512, 512]);
    assert_eq!(exact.uv_bounds, [0.0, 0.0, 1.0, 1.0]);
    let exact_chunk = baked
        .chunks
        .iter()
        .find(|c| c.chunk_id == exact.chunk_id)
        .expect("exact chunk");
    assert_eq!((exact_chunk.width, exact_chunk.height), (512, 512));
}

#[test]
fn ultra_huge_static_sprite_downscales_to_hardware_ceiling_and_warns() {
    let huge_id = ResourceLocation::parse("modx:block/ultra_banner").unwrap();
    let mut sp = solid_sprite(
        "modx:block/ultra_banner",
        DEFAULT_MAX_STANDALONE_DIM + 2048,
        256,
        [20, 40, 60, 255],
    );
    sp.normal = Some(RgbaBuffer::solid(
        DEFAULT_MAX_STANDALONE_DIM + 2048,
        256,
        128,
        128,
        255,
        255,
    ));
    sp.specular = Some(RgbaBuffer::solid(
        DEFAULT_MAX_STANDALONE_DIM + 2048,
        256,
        10,
        240,
        0,
        255,
    ));

    let baked = AtlasBuilder::new(AtlasBuilderConfig::production(4096, 4096, 0))
        .build_from_sprites_with_category(vec![sp], "blocks")
        .expect("ultra-huge sprite must downscale instead of failing");

    let loc = baked.address_map.lookup_static(&huge_id).expect("huge");
    let chunk = baked
        .chunks
        .iter()
        .find(|c| c.chunk_id == loc.chunk_id)
        .expect("huge chunk");

    assert_eq!(chunk.width, DEFAULT_MAX_STANDALONE_DIM);
    assert!(chunk.height > 0 && chunk.height < 256);
    assert_eq!(loc.pixel_rect, [0, 0, chunk.width, chunk.height]);
    // LabPBR specular sentinel value (240 = metal ID) must be preserved via nearest-neighbor resize.
    let spec = chunk.specular.as_ref().expect("specular");
    assert_eq!(spec.get_pixel(0, 0), [10, 240, 0, 255]);

    assert_eq!(baked.warnings.len(), 1);
    assert!(matches!(
        &baked.warnings[0],
        AtlasBuildWarning::DownscaledSprite {
            sprite_id,
            original_width,
            scaled_width,
            max_dim,
            ..
        } if sprite_id == &huge_id
            && *original_width == DEFAULT_MAX_STANDALONE_DIM + 2048
            && *scaled_width == DEFAULT_MAX_STANDALONE_DIM
            && *max_dim == DEFAULT_MAX_STANDALONE_DIM
    ));
}

#[test]
fn corrupt_png_and_oversized_animation_in_pack_do_not_abort_bake() {
    let mut pack = MemoryPack::new("ModpackStress");
    let valid_png = RgbaBuffer::solid(16, 16, 80, 160, 240, 255)
        .to_png_bytes()
        .unwrap();
    let oversized_static_png = RgbaBuffer::solid(300, 120, 200, 50, 50, 255)
        .to_png_bytes()
        .unwrap();
    // 6 frames of 64x64 -> strip height 384 (+4 padding = 388) > max_height 256
    let mut huge_anim = RgbaBuffer::new(64, 384);
    for y in 0..64 {
        for x in 0..64 {
            huge_anim.set_pixel(x, y, [11, 22, 33, 255]);
        }
    }
    let huge_anim_png = huge_anim.to_png_bytes().unwrap();

    pack.insert("assets/minecraft/textures/block/good.png", valid_png);
    pack.insert(
        "assets/modx/textures/block/bad.png",
        b"not a valid png".to_vec(),
    );
    pack.insert("assets/modx/textures/block/wide.png", oversized_static_png);
    pack.insert("assets/modx/textures/block/tv.png", huge_anim_png);
    pack.insert(
        "assets/modx/textures/block/tv.png.mcmeta",
        serde_json::to_vec(&serde_json::json!({
            "animation": AnimationMetadata { frametime: 2, ..Default::default() }
        }))
        .unwrap(),
    );

    let mut stack = ResourcePackStack::new();
    stack.push_pack(Box::new(pack));

    let def = AtlasDefinition::parse_json(
        r#"{"sources":[{"type":"minecraft:directory","source":"block","prefix":"block/"}]}"#,
    )
    .unwrap();

    let baked = AtlasBuilder::new(AtlasBuilderConfig::production(256, 256, 0))
        .build_with_category(&stack, &def, "blocks")
        .expect("corrupt PNG and oversized textures must not abort bake");

    assert!(baked
        .address_map
        .lookup_str("minecraft:block/good")
        .is_some());
    assert!(baked.address_map.lookup_str("modx:block/wide").is_some());
    assert!(baked.address_map.lookup_str("modx:block/tv").is_some());
    assert!(baked
        .address_map
        .lookup_animated_str("modx:block/tv")
        .is_none());
    assert!(baked.address_map.lookup_str("modx:block/bad").is_none());

    assert!(baked
        .warnings
        .iter()
        .any(|w| matches!(w, AtlasBuildWarning::CorruptSprite { sprite_id, .. } if sprite_id.as_string() == "modx:block/bad")));
    assert!(baked
        .warnings
        .iter()
        .any(|w| matches!(w, AtlasBuildWarning::SkippedAnimation { sprite_id, .. } if sprite_id.as_string() == "modx:block/tv")));
}

#[test]
fn multi_chunk_pbr_bucketing_keeps_plain_chunks_unpolluted() {
    // Max 256x256 sheet -> half area is 32,768 px^2.
    // 10 plain sprites of 64x64 (padded 68x68 = 4624 each -> 46,240 > 32,768) + 2 PBR sprites of 64x64.
    let mut sprites = Vec::new();
    for i in 0..10 {
        sprites.push(solid_sprite(
            &format!("minecraft:block/plain_{i}"),
            64,
            64,
            [100, 100, 100, 255],
        ));
    }
    for i in 0..2 {
        let mut sp = solid_sprite(
            &format!("minecraft:block/pbr_{i}"),
            64,
            64,
            [200, 200, 200, 255],
        );
        sp.normal = Some(RgbaBuffer::solid(64, 64, 128, 128, 255, 255));
        sprites.push(sp);
    }

    let baked = AtlasBuilder::new(AtlasBuilderConfig::production(256, 256, 0))
        .build_from_sprites_with_category(sprites, "blocks")
        .expect("pbr bucketing must succeed");

    let plain_chunk_ids: std::collections::HashSet<u16> = (0..10)
        .map(|i| {
            baked
                .address_map
                .lookup_str(&format!("minecraft:block/plain_{i}"))
                .unwrap()
                .chunk_id
        })
        .collect();
    let pbr_chunk_ids: std::collections::HashSet<u16> = (0..2)
        .map(|i| {
            baked
                .address_map
                .lookup_str(&format!("minecraft:block/pbr_{i}"))
                .unwrap()
                .chunk_id
        })
        .collect();

    assert!(
        plain_chunk_ids.is_disjoint(&pbr_chunk_ids),
        "plain and PBR sprites must be isolated into separate chunks on large sheets"
    );
    for cid in plain_chunk_ids {
        let chunk = baked.chunks.iter().find(|c| c.chunk_id == cid).unwrap();
        assert!(chunk.normal.is_none() && chunk.specular.is_none());
    }
    for cid in pbr_chunk_ids {
        let chunk = baked.chunks.iter().find(|c| c.chunk_id == cid).unwrap();
        assert!(chunk.normal.is_some());
    }
}

#[test]
fn png_dimensions_header_reader_handles_valid_and_invalid_inputs() {
    let png = RgbaBuffer::solid(123, 45, 1, 2, 3, 255)
        .to_png_bytes()
        .unwrap();
    assert_eq!(RgbaBuffer::png_dimensions(&png), Some((123, 45)));
    assert_eq!(RgbaBuffer::png_dimensions(b"short"), None);
    assert_eq!(RgbaBuffer::png_dimensions(&[0u8; 32]), None);
}
