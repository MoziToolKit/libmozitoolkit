use std::collections::HashMap;

use mtk_model::BakedModelDatabase;
use mtk_package::{
    AssetBundle, ChunkWriteOptions, MtkPackageFileWriter, PackageError, PackageManifest,
    PackageProfile, ScenePackageReader, MIN_SUPPORTED_SCENE_FORMAT_VERSION,
    SCENE_PACKAGE_FORMAT_VERSION,
};
use mtk_texture::AtlasAddressMap;

#[test]
fn test_scene_package_gates_profile_and_version() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_gate_{}_{}.mtkscene",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    // 1. Write an AssetCache profile package
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::AssetCache, [0u8; 16])
            .expect("Create writer");
    let mut metadata = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();
    writer.finish().unwrap();

    // Must fail with InvalidSceneProfile
    let err = match ScenePackageReader::open_file(&temp_path) {
        Ok(_) => panic!("Expected error, got Ok"),
        Err(e) => e,
    };
    match err {
        PackageError::InvalidSceneProfile(PackageProfile::AssetCache) => {}
        other => panic!("Expected InvalidSceneProfile, got {:?}", other),
    }

    // 2. Write below minimum supported format_version (e.g. v10)
    metadata.format_version = MIN_SUPPORTED_SCENE_FORMAT_VERSION - 1;
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::SceneInterchange, [0u8; 16])
            .expect("Create writer");
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();
    writer.finish().unwrap();

    let err = match ScenePackageReader::open_file(&temp_path) {
        Ok(_) => panic!("Expected error for legacy pre-beta version, got Ok"),
        Err(e) => e,
    };
    match err {
        PackageError::UnsupportedSceneFormatVersion {
            found,
            min_supported,
            max_supported,
        } => {
            assert_eq!(found, MIN_SUPPORTED_SCENE_FORMAT_VERSION - 1);
            assert_eq!(min_supported, MIN_SUPPORTED_SCENE_FORMAT_VERSION);
            assert_eq!(max_supported, SCENE_PACKAGE_FORMAT_VERSION);
        }
        other => panic!(
            "Expected UnsupportedSceneFormatVersion for legacy pre-beta version, got {:?}",
            other
        ),
    }

    // 3. Write above maximum supported format_version (e.g. 99)
    metadata.format_version = 99;
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::SceneInterchange, [0u8; 16])
            .expect("Create writer");
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();
    writer.finish().unwrap();

    let err = match ScenePackageReader::open_file(&temp_path) {
        Ok(_) => panic!("Expected error, got Ok"),
        Err(e) => e,
    };
    match err {
        PackageError::UnsupportedSceneFormatVersion {
            found: 99,
            min_supported,
            max_supported,
        } => {
            assert_eq!(min_supported, MIN_SUPPORTED_SCENE_FORMAT_VERSION);
            assert_eq!(max_supported, SCENE_PACKAGE_FORMAT_VERSION);
        }
        other => panic!(
            "Expected UnsupportedSceneFormatVersion(99), got {:?}",
            other
        ),
    }

    let bundle_err = match AssetBundle::open(&temp_path) {
        Ok(_) => panic!("Expected AssetBundle::open to reject v99"),
        Err(e) => e,
    };
    assert!(matches!(
        bundle_err,
        PackageError::UnsupportedSceneFormatVersion { found: 99, .. }
    ));

    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_scene_package_corrupted_colormap_error() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_corrupt_cm_{}.mtkscene",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let metadata = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::SceneInterchange, [0u8; 16])
            .unwrap();
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();
    writer
        .add_chunk(
            *b"CMAP",
            "biome/colormap/grass",
            b"not a valid png file",
            &ChunkWriteOptions::raw(),
        )
        .unwrap();
    writer.finish().unwrap();

    let reader = ScenePackageReader::open_file(&temp_path).unwrap();
    let res = reader.read_colormaps();
    assert!(res.is_err(), "Corrupted colormap must return Err, not Ok");

    let validation = reader.validate().expect("validate report");
    assert!(!validation.is_valid);
    assert!(!validation.errors.is_empty());

    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_validate_missing_atlas_mapping_and_models() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_val_missing_{}.mtkscene",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let metadata = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::SceneInterchange, [0u8; 16])
            .unwrap();
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();
    writer.finish().unwrap();

    let reader = ScenePackageReader::open_file(&temp_path).unwrap();
    let report = reader.validate().unwrap();
    assert!(!report.is_valid);
    assert!(report.errors.iter().any(|e| e.contains("atlas/mapping")));
    assert!(report.errors.iter().any(|e| e.contains("models/database")));

    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_validate_missing_texture_slice_and_unmapped_model_texture() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_val_textures_{}.mtkscene",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let metadata = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::SceneInterchange, [0u8; 16])
            .unwrap();
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();

    let mut atlas_map = AtlasAddressMap::new();
    atlas_map.chunks.push(mtk_texture::AtlasChunkMeta {
        chunk_id: 0,
        category: "blocks".to_string(),
        is_animated: false,
        category_chunk_index: 0,
        width: 512,
        height: 512,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        has_orm: false,
        has_aux: false,
        has_tint: false,
        pbr: None,
        textures: vec![mtk_texture::AtlasTextureSlot {
            role: "albedo".to_string(),
            file_name: "atlas_0.png".to_string(),
            colorspace: "sRGB".to_string(),
        }],
    });
    writer
        .add_json_chunk(
            *b"MAPG",
            "atlas/mapping",
            &atlas_map,
            &ChunkWriteOptions::raw(),
        )
        .unwrap();

    let mut model_db = BakedModelDatabase::new();
    let mut model = mtk_model::BakedModel {
        block_state: "minecraft:stone".to_string(),
        ..Default::default()
    };
    model.faces[0].texture = "minecraft:block/missing_stone".to_string();
    model_db.insert("minecraft:stone".to_string(), model);

    let model_bytes = model_db.to_binary().unwrap();
    writer
        .add_chunk(
            *b"MODL",
            "models/database",
            &model_bytes,
            &ChunkWriteOptions::raw(),
        )
        .unwrap();
    writer.finish().unwrap();

    let reader = ScenePackageReader::open_file(&temp_path).unwrap();
    let report = reader.validate().unwrap();

    // 1. Missing texture slice error (atlas_0.png was declared in map but not written to package)
    assert!(!report.is_valid);
    assert!(report.errors.iter().any(|e| e.contains("atlas_0.png")));

    // 2. Unmapped texture warning (missing_stone is not in atlas map)
    assert!(report.warnings.iter().any(|w| w.contains("missing_stone")));

    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_validate_dynamic_entity_slots_missing_chunk() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_val_dyn_slots_{}.mtkscene",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let metadata = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::SceneInterchange, [0u8; 16])
            .unwrap();
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();

    let atlas_map = AtlasAddressMap::new();
    writer
        .add_json_chunk(
            *b"MAPG",
            "atlas/mapping",
            &atlas_map,
            &ChunkWriteOptions::raw(),
        )
        .unwrap();
    let model_db = BakedModelDatabase::new();
    let model_bytes = model_db.to_binary().unwrap();
    writer
        .add_chunk(
            *b"MODL",
            "models/database",
            &model_bytes,
            &ChunkWriteOptions::raw(),
        )
        .unwrap();

    let mut slots = HashMap::new();
    slots.insert("custom_skin_steve".to_string(), (0xFFF0u16, 0u16));
    writer
        .add_json_chunk(*b"ESLT", "entity/slots", &slots, &ChunkWriteOptions::raw())
        .unwrap();
    writer.finish().unwrap();

    let reader = ScenePackageReader::open_file(&temp_path).unwrap();
    let report = reader.validate().unwrap();
    assert!(!report.is_valid);
    assert!(report
        .errors
        .iter()
        .any(|e| e.contains("custom_skin_steve")));

    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_validate_dynamic_entity_slots_valid() {
    let temp_dir = std::env::temp_dir();
    let temp_path = temp_dir.join(format!(
        "test_validate_dyn_slots_valid_{}.mtkscene",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    let metadata = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
    let mut writer =
        MtkPackageFileWriter::create(&temp_path, PackageProfile::SceneInterchange, [0u8; 16])
            .unwrap();
    writer
        .add_json_chunk(*b"META", "manifest", &metadata, &ChunkWriteOptions::raw())
        .unwrap();

    let mut map = AtlasAddressMap::new();
    let chunk_meta = mtk_texture::AtlasChunkMeta {
        chunk_id: 0,
        category: "scene".to_string(),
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
    map.chunks.push(chunk_meta);

    let sprite_loc = mtk_texture::AtlasSpriteLocation {
        chunk_id: 0,
        pixel_rect: [0, 0, 64, 64],
        frame_0_uv_bounds: [0.0, 0.0, 1.0, 1.0],
        ..Default::default()
    };
    map.sprites.insert(
        mtk_resource::ResourceLocation::new("minecraft", "skin/player_hero"),
        sprite_loc,
    );

    writer
        .add_json_chunk(*b"MAPG", "atlas/mapping", &map, &ChunkWriteOptions::raw())
        .unwrap();
    writer
        .add_chunk(
            *b"TX2D",
            "atlas/textures/scene_chunk_001.png",
            &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
            &ChunkWriteOptions::raw(),
        )
        .unwrap();

    let model_db = BakedModelDatabase::new();
    let model_bytes = model_db.to_binary().unwrap();
    writer
        .add_chunk(
            *b"MODL",
            "models/database",
            &model_bytes,
            &ChunkWriteOptions::raw(),
        )
        .unwrap();

    let mut slots = HashMap::new();
    slots.insert("player_Hero".to_string(), (0xFFF0u16, 0u16));
    writer
        .add_json_chunk(*b"ESLT", "entity/slots", &slots, &ChunkWriteOptions::raw())
        .unwrap();
    writer.finish().unwrap();

    let reader = ScenePackageReader::open_file(&temp_path).unwrap();
    let report = reader.validate().unwrap();
    assert!(
        report.is_valid,
        "Expected valid report, but got errors: {:?}",
        report.errors
    );
    assert!(report.errors.is_empty());

    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_scene_package_reads_frozen_v11_golden_fixture() {
    let Some(fixture_path) = mtk_testkit::scene_v11_fixture() else {
        mtk_testkit::skip(
            "no v11 golden .mtkscene fixture available (set MTK_TEST_SCENE_V11 or place ../scene_v11.mtkscene)",
        );
        return;
    };
    let v11_bytes = std::fs::read(&fixture_path).expect("read v11 golden fixture");

    let reader = ScenePackageReader::from_bytes(v11_bytes.clone())
        .expect("Public Beta v11 golden .mtkscene fixture must remain readable");
    assert_eq!(reader.metadata().format_version, 11);
    assert_eq!(reader.metadata().voxel_count, 2);
    assert_eq!(reader.metadata().unique_states_count, 1);
    assert_eq!(reader.metadata().unique_biomes_count, 1);

    let validation = reader.validate().expect("validate v11 fixture");
    assert!(
        validation.is_valid,
        "v11 golden fixture validation errors: {:?}",
        validation.errors
    );

    let bundle = reader.unpack().expect("unpack v11 fixture");
    assert_eq!(bundle.metadata.format_version, 11);
    assert_eq!(bundle.sparse_voxels.len(), 2);
    let models = bundle.models.as_ref().expect("models present");
    assert!(models.get("minecraft:stone").is_some());
    assert!(bundle.atlas_mapping.is_some());
    assert_eq!(bundle.texture_names.len(), 4);

    // Also verify AssetBundle::open reads the v11 fixture identically
    let temp_path = std::env::temp_dir().join(format!(
        "test_v11_fixture_{}_{}.mtkscene",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&temp_path, &v11_bytes).expect("write temp v11 fixture");
    let asset_bundle = AssetBundle::open(&temp_path).expect("AssetBundle::open v11 fixture");
    assert_eq!(asset_bundle.manifest().format_version, 11);
    assert!(asset_bundle.models.is_some());
    assert!(asset_bundle.atlas_mapping.is_some());
    assert_eq!(asset_bundle.texture_names.len(), 4);
    let _ = std::fs::remove_file(&temp_path);
}
