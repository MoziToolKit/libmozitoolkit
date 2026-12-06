use super::*;

#[test]
fn test_air_family_normalization_matches_java_ssot() {
    // Air family states collapse to canonical "minecraft:air"
    for raw in [
        "minecraft:air",
        "minecraft:cave_air",
        "minecraft:void_air",
        "minecraft:structure_void",
        "cave_air",
        "void_air",
        "structure_void",
    ] {
        assert_eq!(
            normalize_canonical_blockstate(raw),
            "minecraft:air",
            "raw state {raw} must canonicalise to air"
        );
    }

    // Authentic block states preserve their full identifier and property strings.
    for raw in [
        "minecraft:bubble_column",
        "minecraft:bubble_column[drag=true]",
        "minecraft:bubble_column[drag=false]",
        "minecraft:light[level=15,waterlogged=true]",
        "minecraft:light[level=15,waterlogged=false]",
        "minecraft:barrier",
        "minecraft:barrier[waterlogged=true]",
        "minecraft:oak_stairs[facing=north]",
    ] {
        assert_eq!(
            normalize_canonical_blockstate(raw),
            raw,
            "raw state {raw} must be preserved authentically"
        );
    }
}

#[test]
fn test_sparse_state_hash_storage_matches_point_cloud() {
    use mtk_voxel_storage::{SectionStorage, VoxelPointCloud, VoxelStorage};

    let mut storage = VoxelStorage::new();
    let min_pos = IVec3::new(0, 64, 0);
    let size = IVec3::new(16, 16, 16);

    let sec_coord = IVec3::new(0, 4, 0); // y=64..79
    let mut sec = SectionStorage::new(sec_coord);
    sec.set_local(0, 0, 0, "minecraft:stone");
    sec.set_local(5, 2, 7, "minecraft:oak_stairs[facing=north]");
    sec.set_local(15, 15, 15, "minecraft:dirt");
    sec.set_local(1, 1, 1, "minecraft:cave_air"); // Air should be skipped
    storage.sections.insert(sec_coord, sec);

    let hash_storage =
        compute_sparse_state_hash_for_storage(&storage, min_pos, size, "minecraft:overworld");
    assert_ne!(hash_storage, 0);

    // Extract point cloud from storage
    let cloud = VoxelPointCloud::extract_from_storage(
        &storage,
        &mtk_voxel_storage::VoxelTransform::default(),
    );
    assert_eq!(cloud.len(), 3); // exactly 3 non-air blocks

    let hash_cloud =
        compute_sparse_state_hash_for_point_cloud(&cloud, min_pos, size, "minecraft:overworld");

    // Point cloud and storage must produce the exact same sparse hash!
    assert_eq!(
        hash_storage, hash_cloud,
        "sparse hash from VoxelStorage and VoxelPointCloud must be identical"
    );

    // Now test shuffling the point cloud order: hash must still be identical!
    let mut shuffled_cloud = cloud.clone();
    // swap point 0 and point 2
    shuffled_cloud.block_x.swap(0, 2);
    shuffled_cloud.block_y.swap(0, 2);
    shuffled_cloud.block_z.swap(0, 2);
    shuffled_cloud.state_indices.swap(0, 2);
    shuffled_cloud.biome_indices.swap(0, 2);
    if !shuffled_cloud.entity_indices.is_empty() {
        shuffled_cloud.entity_indices.swap(0, 2);
    }

    let hash_shuffled = compute_sparse_state_hash_for_point_cloud(
        &shuffled_cloud,
        min_pos,
        size,
        "minecraft:overworld",
    );
    assert_eq!(
        hash_storage, hash_shuffled,
        "shuffled point cloud must produce the exact same canonical sparse hash"
    );

    // Modifying any block must change the hash!
    let mut modified_cloud = cloud.clone();
    modified_cloud
        .state_palette
        .push("minecraft:gold_block".to_string());
    modified_cloud.state_indices[0] = (modified_cloud.state_palette.len() - 1) as i32;
    let hash_modified = compute_sparse_state_hash_for_point_cloud(
        &modified_cloud,
        min_pos,
        size,
        "minecraft:overworld",
    );
    assert_ne!(
        hash_storage, hash_modified,
        "modifying block must alter the hash"
    );

    // Deleting a block must change the hash!
    let mut deleted_cloud = cloud.clone();
    deleted_cloud.block_x.pop();
    deleted_cloud.block_y.pop();
    deleted_cloud.block_z.pop();
    deleted_cloud.state_indices.pop();
    deleted_cloud.biome_indices.pop();
    let hash_deleted = compute_sparse_state_hash_for_point_cloud(
        &deleted_cloud,
        min_pos,
        size,
        "minecraft:overworld",
    );
    assert_ne!(
        hash_storage, hash_deleted,
        "deleting block must alter the hash"
    );
}

#[test]
fn test_reference_sparse_state_hash() {
    let min_pos = IVec3::new(0, 64, 0);
    let size = IVec3::new(2, 2, 2);

    let entries = vec![
        SparseBlockEntry {
            rel_x: 0,
            rel_y: 0,
            rel_z: 0,
            state: "minecraft:stone",
            biome: "minecraft:plains",
            entity_json: None,
        },
        SparseBlockEntry {
            rel_x: 1,
            rel_y: 1,
            rel_z: 1,
            state: "minecraft:oak_stairs[facing=north]",
            biome: "minecraft:plains",
            entity_json: None,
        },
    ];

    let hash = compute_sparse_state_hash(min_pos, size, "minecraft:overworld", entries, &[]);
    assert_ne!(hash, 0);
    // Deterministic reference check for SPARSE_CANONICAL_VERSION = 0x04
    let hash_repeat = compute_sparse_state_hash(
        min_pos,
        size,
        "minecraft:overworld",
        [
            SparseBlockEntry {
                rel_x: 0,
                rel_y: 0,
                rel_z: 0,
                state: "minecraft:stone",
                biome: "minecraft:plains",
                entity_json: None,
            },
            SparseBlockEntry {
                rel_x: 1,
                rel_y: 1,
                rel_z: 1,
                state: "minecraft:oak_stairs[facing=north]",
                biome: "minecraft:plains",
                entity_json: None,
            },
        ],
        &[],
    );
    assert_eq!(hash, hash_repeat);
}

#[test]
fn test_sparse_state_hash_includes_static_and_block_entities_across_all_paths() {
    use mtk_core::Direction;
    use mtk_model::{
        BannerPatternLayer, BlockEntityData, FramedItemData, StaticEntityData, StaticEntityKind,
    };
    use mtk_voxel_storage::{block_index, SectionStorage, VoxelPointCloud, VoxelStorage};

    let min_pos = IVec3::new(0, 64, 0);
    let size = IVec3::new(4, 4, 4);

    let mut storage = VoxelStorage::new();
    let sec_coord = IVec3::new(0, 4, 0);
    let mut sec = SectionStorage::new(sec_coord);
    sec.set_local(0, 0, 0, "minecraft:stone");
    sec.set_local(2, 0, 2, "minecraft:white_banner[rotation=0]");
    let banner = BlockEntityData::Banner {
        base_color: "white".to_string(),
        patterns: vec![BannerPatternLayer {
            pattern: "minecraft:stripe_top".to_string(),
            color: "red".to_string(),
        }],
    };
    sec.set_block_entity(block_index(2, 0, 2) as u16, Some(banner.clone()));
    storage.sections.insert(sec_coord, sec);

    let hash_no_static =
        compute_sparse_state_hash_for_storage(&storage, min_pos, size, "minecraft:overworld");

    let painting = StaticEntityData {
        entity_uuid: Some("uuid-paint-1".to_string()),
        pos: [1.5, 65.5, 1.0],
        block_pos: [1, 65, 1],
        facing: Direction::North,
        kind: StaticEntityKind::Painting {
            variant: "minecraft:kebab".to_string(),
        },
    };
    let frame = StaticEntityData {
        entity_uuid: Some("uuid-frame-1".to_string()),
        pos: [1.5, 65.5, 1.96875],
        block_pos: [1, 65, 1],
        facing: Direction::South,
        kind: StaticEntityKind::ItemFrame {
            glowing: false,
            invisible: false,
            fixed: false,
            item_rotation: 1,
            item: Some(FramedItemData {
                item_id: "minecraft:diamond".to_string(),
                ..Default::default()
            }),
        },
    };
    storage.add_static_entity(painting.clone());
    storage.add_static_entity(frame.clone());

    let hash_storage =
        compute_sparse_state_hash_for_storage(&storage, min_pos, size, "minecraft:overworld");
    assert_ne!(
        hash_storage, hash_no_static,
        "adding static visual entities must change canonical state hash"
    );

    // Point cloud must produce the exact same hash (including both BlockEntity and StaticEntity)
    let cloud = VoxelPointCloud::extract_from_storage(
        &storage,
        &mtk_voxel_storage::VoxelTransform::default(),
    );
    assert_eq!(cloud.len(), 4); // 2 blocks + 2 static entities
    let hash_cloud =
        compute_sparse_state_hash_for_point_cloud(&cloud, min_pos, size, "minecraft:overworld");
    assert_eq!(
        hash_storage, hash_cloud,
        "VoxelPointCloud with block + static entities must match VoxelStorage hash"
    );

    // Raw path with reversed static entity order must also produce the exact same hash
    let total_voxels = (size.x * size.y * size.z) as usize;
    let mut raw_states = vec![0u32; total_voxels];
    let state_palette = vec![
        "minecraft:air".to_string(),
        "minecraft:stone".to_string(),
        "minecraft:white_banner[rotation=0]".to_string(),
    ];
    raw_states[0] = 1; // (0, 0, 0)
    raw_states[2 * 4 + 2] = 2; // (2, 0, 2) in Y-Z-X order: y=0, z=2, x=2
    let raw_biomes = vec![0u32];
    let biome_palette = vec!["minecraft:plains".to_string()];
    let banner_json = banner.to_visual_json();
    let mut entity_map = std::collections::HashMap::new();
    entity_map.insert(IVec3::new(2, 0, 2), banner_json.as_str());

    let hash_raw_reversed = compute_sparse_state_hash_from_raw(
        min_pos,
        size,
        "minecraft:overworld",
        &raw_states,
        &state_palette,
        &raw_biomes,
        &biome_palette,
        &entity_map,
        &[frame.clone(), painting.clone()],
    );
    assert_eq!(
        hash_storage, hash_raw_reversed,
        "compute_sparse_state_hash_from_raw must match storage regardless of static entity order"
    );

    // Mutating the painting variant must change the hash
    let mut storage_mut_se = storage.clone();
    storage_mut_se
        .sections
        .get_mut(&sec_coord)
        .unwrap()
        .static_entities[0]
        .kind = StaticEntityKind::Painting {
        variant: "minecraft:aztec".to_string(),
    };
    let hash_mut_se = compute_sparse_state_hash_for_storage(
        &storage_mut_se,
        min_pos,
        size,
        "minecraft:overworld",
    );
    assert_ne!(
        hash_storage, hash_mut_se,
        "modifying a painting variant must change canonical state hash"
    );

    // Mutating the banner BlockEntity NBT must change the hash
    let mut storage_mut_be = storage.clone();
    storage_mut_be
        .sections
        .get_mut(&sec_coord)
        .unwrap()
        .set_block_entity(
            block_index(2, 0, 2) as u16,
            Some(BlockEntityData::Banner {
                base_color: "red".to_string(),
                patterns: vec![],
            }),
        );
    let hash_mut_be = compute_sparse_state_hash_for_storage(
        &storage_mut_be,
        min_pos,
        size,
        "minecraft:overworld",
    );
    assert_ne!(
        hash_storage, hash_mut_be,
        "modifying a block entity's visual NBT must change canonical state hash"
    );
}
