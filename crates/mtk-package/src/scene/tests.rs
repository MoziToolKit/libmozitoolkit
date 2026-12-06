use mtk_model::{BakedModelDatabase, BlockEntityData};
use mtk_voxel_storage::SparseVoxelPayload;

use super::reader::ScenePackageReader;
use super::writer::{write_scene_package, SceneWriteRequest};
use crate::container::MtkPackageReader;
use crate::schema::{PackageManifest, SCENE_PACKAGE_FORMAT_VERSION};

#[test]
fn test_scene_package_roundtrip() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_scene_{}_{}.mtkscene",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    let mut voxels = SparseVoxelPayload::new();
    voxels.bounds = [0, 0, 0, 16, 16, 16];
    voxels.push(
        1,
        2,
        3,
        "minecraft:stone",
        "minecraft:plains",
        None,
        Some(15),
    );
    voxels.push(
        1,
        3,
        3,
        "minecraft:white_banner[rotation=2]",
        "minecraft:plains",
        Some(&BlockEntityData::new_banner(
            "white",
            vec![("stripe_top", "blue")],
        )),
        Some(14),
    );

    let mut metadata = PackageManifest::new_scene(voxels.bounds, voxels.len());
    metadata.unique_states_count = voxels.state_palette.len();
    metadata.unique_biomes_count = voxels.biome_palette.len();
    metadata.unique_entities_count = voxels.entity_palette.len();

    let dummy_png = vec![137, 80, 78, 71, 13, 10, 26, 10]; // PNG header stub
    let textures = vec![("atlas_0.png".to_string(), dummy_png.clone())];

    let mut model_db = BakedModelDatabase::new();
    model_db.insert(
        "minecraft:stone".to_string(),
        mtk_model::BakedModel {
            block_state: "minecraft:stone".to_string(),
            is_cube: true,
            is_opaque: true,
            ..Default::default()
        },
    );

    let mut write_req = SceneWriteRequest::new(&metadata, &voxels, &textures);
    write_req.models = Some(&model_db);
    write_scene_package(&temp_path, write_req).expect("Write scene package");

    let reader = ScenePackageReader::open_file(&temp_path).expect("Open scene package");
    assert_eq!(reader.metadata().voxel_count, 2);
    assert_eq!(reader.metadata().bounds, [0, 0, 0, 16, 16, 16]);
    assert!(!reader.has_ctm_rules());
    assert!(reader.read_ctm_solver().unwrap().is_none());

    let read_models = reader
        .read_models()
        .expect("Read models")
        .expect("Models present");
    assert_eq!(read_models.len(), 1);
    assert!(read_models.get("minecraft:stone").is_some());

    let read_voxels = reader.read_sparse_voxels().expect("Read sparse voxels");
    assert_eq!(read_voxels.len(), 2);
    assert_eq!(read_voxels.state_palette, voxels.state_palette);
    assert_eq!(read_voxels.columns.x, voxels.columns.x);

    let read_textures = reader.read_atlas_textures().expect("Read textures");
    assert_eq!(read_textures.len(), 1);
    assert!(read_textures.contains_key("atlas/textures/atlas_0.png"));
    assert_eq!(
        read_textures.get("atlas/textures/atlas_0.png").unwrap(),
        &dummy_png
    );

    // Verify cohesive unpack() delivers the full bundle in one pass
    let bundle = reader.unpack().expect("Unpack scene bundle");
    assert_eq!(bundle.sparse_voxels.len(), 2);
    assert_eq!(bundle.texture_names.len(), 1);
    assert_eq!(bundle.texture_names[0], "atlas/textures/atlas_0.png");
    assert_eq!(bundle.metadata.format_version, SCENE_PACKAGE_FORMAT_VERSION);

    let _ = std::fs::remove_file(&temp_path);
}

/// The `entity/slots` chunk is a JSON object; `HashMap` order would make two exports of the same
/// scene produce different bytes.
#[test]
fn dynamic_entity_slots_are_written_in_key_order() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_dyn_slots_order_{}.mtkscene",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    let metadata = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 0);
    let voxels = SparseVoxelPayload::new();
    let mut slots = std::collections::HashMap::new();
    slots.insert("zzz:last".to_string(), (2u16, 3u16));
    slots.insert("aaa:first".to_string(), (0u16, 1u16));
    slots.insert("mmm:middle".to_string(), (1u16, 2u16));

    let mut request = SceneWriteRequest::new(&metadata, &voxels, &[]);
    request.dynamic_entity_slots = Some(&slots);
    write_scene_package(&temp_path, request).unwrap();

    let reader = MtkPackageReader::open_file(&temp_path).unwrap();
    let json = reader.read_chunk_decompressed("entity/slots").unwrap();
    let json = String::from_utf8(json).unwrap();

    let first = json.find("aaa:first").expect("first key");
    let middle = json.find("mmm:middle").expect("middle key");
    let last = json.find("zzz:last").expect("last key");
    assert!(
        first < middle && middle < last,
        "entity/slots must be serialized in key order, got: {json}"
    );

    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_scene_package_large_palette_roundtrip() {
    const COUNT: usize = 69_932;
    let temp_path = std::env::temp_dir().join(format!(
        "test_scene_large_palette_{}_{}.mtkscene",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    let state_palette: Vec<String> = (0..COUNT).map(|i| format!("modded:block_{i}")).collect();
    let mut positions = Vec::with_capacity(COUNT * 3);
    let mut block_x = Vec::with_capacity(COUNT);
    let mut block_y = Vec::with_capacity(COUNT);
    let mut block_z = Vec::with_capacity(COUNT);
    let mut state_indices = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        positions.extend_from_slice(&[i as f32 + 0.5, 0.5, 0.5]);
        block_x.push(i as i32);
        block_y.push(0);
        block_z.push(0);
        state_indices.push(i as i32);
    }

    let cloud = mtk_voxel_storage::VoxelPointCloud {
        positions,
        block_x,
        block_y,
        block_z,
        state_palette,
        state_indices,
        biome_palette: vec!["minecraft:plains".to_string()],
        biome_indices: vec![0; COUNT],
        entity_palette: vec![],
        entity_indices: vec![-1; COUNT],
        light_levels: vec![],
        bounds: Some([0, 0, 0, COUNT as i32, 1, 1]),
    };

    let voxels = SparseVoxelPayload::from_point_cloud(&cloud).expect("convert large point cloud");
    let mut metadata = PackageManifest::new_scene(voxels.bounds, voxels.len());
    metadata.unique_states_count = voxels.state_palette.len();
    metadata.unique_biomes_count = voxels.biome_palette.len();
    metadata.unique_entities_count = voxels.entity_palette.len();

    let dummy_png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let textures = vec![("atlas_0.png".to_string(), dummy_png)];
    let write_req = SceneWriteRequest::new(&metadata, &voxels, &textures);
    write_scene_package(&temp_path, write_req).expect("write large-palette scene package");

    let reader = ScenePackageReader::open_file(&temp_path).expect("open large-palette scene");
    assert_eq!(
        reader.metadata().format_version,
        SCENE_PACKAGE_FORMAT_VERSION
    );
    assert_eq!(reader.metadata().unique_states_count, COUNT);

    let read_voxels = reader.read_sparse_voxels().expect("read sparse voxels");
    assert_eq!(read_voxels.len(), COUNT);
    assert_eq!(read_voxels.state_palette.len(), COUNT);
    assert_eq!(read_voxels.state_palette[COUNT - 1], "modded:block_69931");
    assert_eq!(
        read_voxels.columns.state_indices[COUNT - 1],
        (COUNT - 1) as u32
    );

    let _ = std::fs::remove_file(&temp_path);
}
