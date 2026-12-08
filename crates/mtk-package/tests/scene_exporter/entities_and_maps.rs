use std::collections::{BTreeMap, HashMap};

use mtk_core::constants::atlas::{dynamic_map_texture_key, DEFAULT_DYNAMIC_MAPS_CHUNK_ID};
use mtk_core::Direction;
use mtk_model::{
    BakedFace, BakedModel, BakedModelDatabase, BlockEntityData, FramedItemData, StaticEntityData,
    StaticEntityKind, TransformedBlockLayer,
};
use mtk_resource::ResourceLocation;
use mtk_texture::{
    AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation, BannerBaker, RgbaBuffer,
    DYNAMIC_ATLAS_HEIGHT, DYNAMIC_ATLAS_WIDTH,
};
use mtk_voxel_storage::SparseVoxelPayload;

use mtk_package::{
    export_scene_package, AtlasLayerSource, BiomeAssetSource, CtmAssetSource, CtmMode,
    EntityAssetSource, PackageError, SceneAtlasSource, SceneExportRequest, SceneExporterConfig,
    ScenePackageReader, SceneSourceCapabilities,
};

struct PaintingAndAtlasMock {
    textures: HashMap<String, RgbaBuffer>,
    painting_variants: BTreeMap<String, serde_json::Value>,
}

impl AtlasLayerSource for PaintingAndAtlasMock {
    fn get_albedo(
        &mut self,
        _chunk_id: u16,
        chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, PackageError> {
        Ok(self.textures.get(&format!("{chunk_stem}.png")).cloned())
    }
    fn get_normal(
        &mut self,
        _chunk_id: u16,
        _chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, PackageError> {
        Ok(None)
    }
    fn get_orm(
        &mut self,
        _chunk_id: u16,
        _chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, PackageError> {
        Ok(None)
    }
    fn get_aux(
        &mut self,
        _chunk_id: u16,
        _chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, PackageError> {
        Ok(None)
    }
    fn get_overlay(
        &mut self,
        _chunk_id: u16,
        _chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, PackageError> {
        Ok(None)
    }
}

impl BiomeAssetSource for PaintingAndAtlasMock {
    fn get_colormap(&mut self, _name: &str) -> Result<Option<Vec<u8>>, PackageError> {
        Ok(None)
    }
    fn get_biome_resolver_json(&mut self) -> Result<Option<String>, PackageError> {
        Ok(None)
    }
}

impl CtmAssetSource for PaintingAndAtlasMock {
    fn get_ctm_rules_json(&mut self) -> Result<Option<String>, PackageError> {
        Ok(None)
    }
}

impl EntityAssetSource for PaintingAndAtlasMock {
    fn get_banner_baker(&mut self) -> Result<Option<BannerBaker>, PackageError> {
        Ok(None)
    }
    fn get_painting_variants(
        &mut self,
    ) -> Result<Option<BTreeMap<String, serde_json::Value>>, PackageError> {
        Ok(Some(self.painting_variants.clone()))
    }
}

impl SceneAtlasSource for PaintingAndAtlasMock {
    fn capabilities(&self) -> SceneSourceCapabilities {
        SceneSourceCapabilities::default()
    }
}

fn solid_rgba(w: u32, h: u32, rgba: [u8; 4]) -> RgbaBuffer {
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        pixels.extend_from_slice(&rgba);
    }
    RgbaBuffer {
        width: w,
        height: h,
        pixels,
    }
}

#[test]
fn roundtrip_filled_map_custom_painting_and_transformed_blocks_builtin_layer() {
    // 1. Build a 64x64 source atlas with birch_planks, custom painting art, painting back, chest, and unculled sprite.
    let mut atlas_buf = solid_rgba(64, 64, [20, 20, 20, 255]);
    let mut atlas_map = AtlasAddressMap::default();
    atlas_map.chunks.push(AtlasChunkMeta {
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
    });

    let sprites = [
        (
            "minecraft:block/birch_planks",
            0u32,
            0u32,
            [210, 195, 130, 255],
        ),
        ("minecraft:painting/custom_art", 16, 0, [180, 40, 220, 255]),
        ("minecraft:painting/back", 32, 0, [110, 75, 45, 255]),
        ("minecraft:entity/chest/normal", 0, 16, [150, 100, 40, 255]),
        (
            "minecraft:block/custom_unculled",
            16,
            16,
            [40, 200, 180, 255],
        ),
    ];
    for (key, x, y, color) in sprites {
        for py in y..(y + 16) {
            for px in x..(x + 16) {
                atlas_buf.set_pixel(px, py, color);
            }
        }
        atlas_map.sprites.insert(
            ResourceLocation::parse(key).unwrap(),
            AtlasSpriteLocation {
                chunk_id: 0,
                pixel_rect: [x, y, 16, 16],
                uv_bounds: [
                    x as f32 / 64.0,
                    y as f32 / 64.0,
                    (x + 16) as f32 / 64.0,
                    (y + 16) as f32 / 64.0,
                ],
                frame_0_uv_bounds: [
                    x as f32 / 64.0,
                    y as f32 / 64.0,
                    (x + 16) as f32 / 64.0,
                    (y + 16) as f32 / 64.0,
                ],
                ..Default::default()
            },
        );
    }

    // 2. Build a 1024x1024 dynamic map chunk (0xFFE0) with map_7 at slot 1 (x=128, y=0, 128x128).
    let mut map_chunk_bytes = vec![0u8; (DYNAMIC_ATLAS_WIDTH * DYNAMIC_ATLAS_HEIGHT * 4) as usize];
    for py in 0..128u32 {
        for px in 128..256u32 {
            let off = ((py * DYNAMIC_ATLAS_WIDTH + px) * 4) as usize;
            map_chunk_bytes[off..off + 4].copy_from_slice(&[12, 180, 95, 255]);
        }
    }
    let mut dynamic_atlases = HashMap::new();
    dynamic_atlases.insert(DEFAULT_DYNAMIC_MAPS_CHUNK_ID, map_chunk_bytes);

    let map_key = dynamic_map_texture_key(7);
    let mut dynamic_slots = HashMap::new();
    dynamic_slots.insert(map_key.clone(), (DEFAULT_DYNAMIC_MAPS_CHUNK_ID, 1u16));

    // 3. Build models database (including a model whose texture lives only in `unculled_faces`).
    let mut models = BakedModelDatabase::new();
    let mut unculled_model = BakedModel {
        block_state: "mod:unculled_widget".to_string(),
        ..Default::default()
    };
    unculled_model.unculled_faces.push(BakedFace {
        direction: Direction::North,
        texture: "minecraft:block/custom_unculled".to_string(),
        ..Default::default()
    });
    models.insert("mod:unculled_widget".to_string(), unculled_model);

    // 4. Build painting variants: one referenced (`custom:mural` -> `asset_id: custom_art`), one unused.
    let mut painting_variants = BTreeMap::new();
    painting_variants.insert(
        "custom:mural".to_string(),
        serde_json::json!({
            "width": 3,
            "height": 2,
            "asset_id": "minecraft:custom_art"
        }),
    );
    painting_variants.insert(
        "custom:unused".to_string(),
        serde_json::json!({
            "width": 1,
            "height": 1,
            "asset_id": "minecraft:unused"
        }),
    );

    // 5. Build SparseVoxelPayload containing:
    //    - ItemFrame with filled_map (map_id = 7)
    //    - Custom Painting (`custom:mural`)
    //    - TransformedBlocks (`yuushya:showblock`) with a builtin chest layer + unculled_widget layer
    let mut voxels = SparseVoxelPayload::with_capacity(3);

    let framed_map = StaticEntityData {
        entity_uuid: None,
        pos: [0.5, 0.5, 0.96875],
        block_pos: [0, 0, 0],
        facing: Direction::North,
        kind: StaticEntityKind::ItemFrame {
            glowing: false,
            invisible: false,
            fixed: false,
            item_rotation: 0,
            item: Some(FramedItemData {
                item_id: "minecraft:filled_map".to_string(),
                map_id: Some(7),
                ..Default::default()
            }),
        },
    };
    voxels.push_with_entity_json(
        0,
        0,
        0,
        framed_map.state_id(),
        "minecraft:plains",
        Some(&framed_map.to_visual_json()),
        None,
    );

    let painting = StaticEntityData {
        entity_uuid: None,
        pos: [2.5, 0.5, 0.96875],
        block_pos: [2, 0, 0],
        facing: Direction::North,
        kind: StaticEntityKind::Painting {
            variant: "custom:mural".to_string(),
        },
    };
    voxels.push_with_entity_json(
        2,
        0,
        0,
        painting.state_id(),
        "minecraft:plains",
        Some(&painting.to_visual_json()),
        None,
    );

    let showblock = BlockEntityData::TransformedBlocks {
        layers: vec![
            TransformedBlockLayer::new(
                "minecraft:chest[facing=north,type=single]".to_string(),
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            ),
            TransformedBlockLayer::new(
                "mod:unculled_widget".to_string(),
                [0.25, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [0.5, 0.5, 0.5],
            ),
        ],
    };
    voxels.push(
        4,
        0,
        0,
        "yuushya:showblock[facing=north]",
        "minecraft:plains",
        Some(&showblock),
        None,
    );

    let mut textures = HashMap::new();
    textures.insert("blocks_chunk_001.png".to_string(), atlas_buf);
    let mut source = PaintingAndAtlasMock {
        textures,
        painting_variants,
    };

    let tmp_path = std::env::temp_dir().join(format!(
        "mtk_scene_entities_maps_v11_{}.mtkscene",
        std::process::id()
    ));
    let config = SceneExporterConfig::default();
    let req = SceneExportRequest {
        voxels: &voxels,
        source_models: &models,
        source_atlas_map: &atlas_map,
        atlas_source: &mut source,
        config: &config,
        dynamic_entity_atlases: Some(&dynamic_atlases),
        dynamic_entity_slots: Some(&dynamic_slots),
        ctm_mode: CtmMode::Disabled,
    };

    let export_res = export_scene_package(&tmp_path, req).expect("export .mtkscene");
    assert!(
        export_res.metadata.capabilities.has_dynamic_entities,
        "filled map dynamic sprite must set has_dynamic_entities"
    );

    let reader = ScenePackageReader::open_file(&tmp_path).expect("open .mtkscene");
    let bundle = reader.unpack().expect("unpack .mtkscene");
    let mini_map = bundle.atlas_mapping.expect("mini-atlas mapping");

    // 1. Filled map 128x128 sprite packed into mini-atlas
    let map_loc = mini_map
        .resolve_texture_key(&map_key)
        .expect("filled map sprite must be cropped into scene mini-atlas");
    assert_eq!(map_loc.pixel_rect[2], 128);
    assert_eq!(map_loc.pixel_rect[3], 128);
    assert!(mini_map
        .resolve_texture_key("minecraft:block/birch_planks")
        .is_some());

    // 2. Custom painting variant tree-shaken & art texture resolved via `asset_id`
    let variants = bundle
        .painting_variants
        .expect("painting_variants chunk must be bundled");
    assert_eq!(
        variants.len(),
        1,
        "unused painting variant must be tree-shaken"
    );
    assert_eq!(
        variants.get("custom:mural"),
        Some(&(3u8, 2u8, "minecraft:custom_art".to_string()))
    );
    assert!(mini_map
        .resolve_texture_key("minecraft:painting/custom_art")
        .is_some());
    assert!(mini_map
        .resolve_texture_key("minecraft:painting/back")
        .is_some());

    // 3. TransformedBlocks builtin chest layer + unculled_faces texture collected
    assert!(mini_map
        .resolve_texture_key("minecraft:entity/chest/normal")
        .is_some());
    assert!(mini_map
        .resolve_texture_key("minecraft:block/custom_unculled")
        .is_some());

    let _ = std::fs::remove_file(&tmp_path);
}

#[test]
fn test_export_cdn_skin_resolves_via_dynamic_entity_slots() {
    use mtk_model::PlayerProfileData;
    use mtk_resource::skin::derive_skin_key;
    use mtk_texture::DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID;

    let cdn_url = "https://cdn.example.com/skins/custom_hero.png?v=1";
    let cdn_key = derive_skin_key(Some(cdn_url), None, None);
    assert!(cdn_key.starts_with("cdn_"));

    let mut voxels = SparseVoxelPayload::with_capacity(1);
    let skull = BlockEntityData::new_skull(
        mtk_model::SkullKind::Player,
        Some(0),
        Some(PlayerProfileData::new(
            None,
            None,
            Some(cdn_url.to_string()),
            None,
        )),
    );
    voxels.push(
        0,
        0,
        0,
        "minecraft:player_head[rotation=0]",
        "minecraft:plains",
        Some(&skull),
        None,
    );

    let mut dyn_atlas = vec![0u8; (DYNAMIC_ATLAS_WIDTH * DYNAMIC_ATLAS_HEIGHT * 4) as usize];
    // Slot 1 in 0xFFF0: (col=1, row=0) -> x=64..128, y=0..64
    for y in 0..64u32 {
        for x in 64..128u32 {
            let idx = ((y * DYNAMIC_ATLAS_WIDTH + x) * 4) as usize;
            dyn_atlas[idx..idx + 4].copy_from_slice(&[32, 160, 220, 255]);
        }
    }
    let mut dynamic_atlases = HashMap::new();
    dynamic_atlases.insert(DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID, dyn_atlas);

    let mut dynamic_slots = HashMap::new();
    dynamic_slots.insert(cdn_key.clone(), (DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID, 1u16));

    let models = BakedModelDatabase::new();
    let atlas_map = AtlasAddressMap::new();
    let mut source = PaintingAndAtlasMock {
        textures: HashMap::new(),
        painting_variants: BTreeMap::new(),
    };

    let tmp_path = std::env::temp_dir().join(format!(
        "mtk_scene_cdn_skin_{}.mtkscene",
        std::process::id()
    ));
    let config = SceneExporterConfig::default();
    let req = SceneExportRequest {
        voxels: &voxels,
        source_models: &models,
        source_atlas_map: &atlas_map,
        atlas_source: &mut source,
        config: &config,
        dynamic_entity_atlases: Some(&dynamic_atlases),
        dynamic_entity_slots: Some(&dynamic_slots),
        ctm_mode: CtmMode::Disabled,
    };

    let export_res = export_scene_package(&tmp_path, req).expect("export cdn skin .mtkscene");
    assert!(export_res.metadata.capabilities.has_dynamic_entities);

    let reader = ScenePackageReader::open_file(&tmp_path).expect("open .mtkscene");
    let bundle = reader.unpack().expect("unpack .mtkscene");
    let mini_map = bundle.atlas_mapping.expect("mini-atlas mapping");
    assert!(mini_map
        .resolve_texture_key(&format!("minecraft:skin/{cdn_key}"))
        .is_some());
    assert!(mini_map.resolve_texture_key(&cdn_key).is_some());
    let slots = bundle
        .dynamic_entity_slots
        .expect("dynamic_entity_slots must be preserved");
    assert_eq!(
        slots.get(&cdn_key),
        Some(&(DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID, 1))
    );

    let _ = std::fs::remove_file(&tmp_path);
}
