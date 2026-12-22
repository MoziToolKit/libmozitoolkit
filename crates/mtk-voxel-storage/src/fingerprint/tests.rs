use glam::IVec3;
use mtk_core::Direction;
use mtk_model::{
    normalize_canonical_blockstate, BannerPatternLayer, BlockEntityData, FramedItemData,
    StaticEntityData, StaticEntityKind,
};

use crate::{block_index, SectionStorage, VoxelPointCloud, VoxelStorage, VoxelTransform};

use super::*;

#[test]
fn test_fingerprint_hasher_canonical_float_and_hex_roundtrip() {
    let mut h_pos = FingerprintHasher::new();
    h_pos.write_f32_canonical(0.0);
    h_pos.write_str("overworld");
    h_pos.write_opt_str(Some("fp-v1"));

    let mut h_neg = FingerprintHasher::new();
    h_neg.write_f32_canonical(-0.0);
    h_neg.write_str("overworld");
    h_neg.write_opt_str(Some("fp-v1"));

    assert_eq!(
        h_pos.finish(),
        h_neg.finish(),
        "-0.0 and +0.0 must produce identical canonical digests"
    );

    let mut h_diff = FingerprintHasher::new();
    h_diff.write_f32_canonical(0.0);
    h_diff.write_str("overworld");
    h_diff.write_opt_str(None);
    assert_ne!(h_pos.finish(), h_diff.finish());

    let digest = h_pos.finish();
    let hex = FingerprintHasher::format_hex(digest);
    assert!(hex.starts_with("0x") && hex.len() == 18);
    assert_eq!(FingerprintHasher::parse_hex(&hex), Some(digest));
    assert_eq!(FingerprintHasher::parse_hex(&hex[2..]), Some(digest));
    assert_eq!(FingerprintHasher::parse_hex("not-hex"), None);
    assert_eq!(FingerprintHasher::parse_hex(""), None);
}

#[test]
fn test_air_family_normalization_matches_ssot() {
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
    let mut storage = VoxelStorage::new();
    let min_pos = IVec3::new(0, 64, 0);
    let size = IVec3::new(16, 16, 16);

    let sec_coord = IVec3::new(0, 4, 0);
    let mut sec = SectionStorage::new(sec_coord);
    sec.set_local(0, 0, 0, "minecraft:stone");
    sec.set_local(5, 2, 7, "minecraft:oak_stairs[facing=north]");
    sec.set_local(15, 15, 15, "minecraft:dirt");
    sec.set_local(1, 1, 1, "minecraft:cave_air");
    storage.sections.insert(sec_coord, sec);

    let hash_storage =
        compute_sparse_state_hash_for_storage(&storage, min_pos, size, "minecraft:overworld");
    assert_ne!(hash_storage, 0);

    let cloud = VoxelPointCloud::extract_from_storage(&storage, &VoxelTransform::default());
    assert_eq!(cloud.len(), 3);

    let hash_cloud =
        compute_sparse_state_hash_for_point_cloud(&cloud, min_pos, size, "minecraft:overworld");
    assert_eq!(
        hash_storage, hash_cloud,
        "sparse hash from VoxelStorage and VoxelPointCloud must be identical"
    );

    let mut shuffled_cloud = cloud.clone();
    shuffled_cloud.block_x.swap(0, 2);
    shuffled_cloud.block_y.swap(0, 2);
    shuffled_cloud.block_z.swap(0, 2);
    shuffled_cloud.state_indices.swap(0, 2);
    shuffled_cloud.biome_indices.swap(0, 2);
    if !shuffled_cloud.entity_indices.is_empty() {
        shuffled_cloud.entity_indices.swap(0, 2);
    }
    assert_eq!(
        hash_storage,
        compute_sparse_state_hash_for_point_cloud(
            &shuffled_cloud,
            min_pos,
            size,
            "minecraft:overworld"
        )
    );

    let mut modified_cloud = cloud.clone();
    modified_cloud
        .state_palette
        .push("minecraft:gold_block".to_string());
    modified_cloud.state_indices[0] = (modified_cloud.state_palette.len() - 1) as i32;
    assert_ne!(
        hash_storage,
        compute_sparse_state_hash_for_point_cloud(
            &modified_cloud,
            min_pos,
            size,
            "minecraft:overworld"
        )
    );

    let mut deleted_cloud = cloud.clone();
    deleted_cloud.block_x.pop();
    deleted_cloud.block_y.pop();
    deleted_cloud.block_z.pop();
    deleted_cloud.state_indices.pop();
    deleted_cloud.biome_indices.pop();
    assert_ne!(
        hash_storage,
        compute_sparse_state_hash_for_point_cloud(
            &deleted_cloud,
            min_pos,
            size,
            "minecraft:overworld"
        )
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
fn test_sparse_state_hash_includes_static_and_block_entities() {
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
    sec.set_block_entity(block_index(2, 0, 2) as u16, Some(banner));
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
    storage.add_static_entity(painting);
    storage.add_static_entity(frame);

    let hash_storage =
        compute_sparse_state_hash_for_storage(&storage, min_pos, size, "minecraft:overworld");
    assert_ne!(hash_storage, hash_no_static);

    let cloud = VoxelPointCloud::extract_from_storage(&storage, &VoxelTransform::default());
    assert_eq!(cloud.len(), 4);
    assert_eq!(
        hash_storage,
        compute_sparse_state_hash_for_point_cloud(&cloud, min_pos, size, "minecraft:overworld")
    );

    let mut storage_mut_se = storage.clone();
    storage_mut_se
        .sections
        .get_mut(&sec_coord)
        .unwrap()
        .static_entities[0]
        .kind = StaticEntityKind::Painting {
        variant: "minecraft:aztec".to_string(),
    };
    assert_ne!(
        hash_storage,
        compute_sparse_state_hash_for_storage(
            &storage_mut_se,
            min_pos,
            size,
            "minecraft:overworld"
        )
    );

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
    assert_ne!(
        hash_storage,
        compute_sparse_state_hash_for_storage(
            &storage_mut_be,
            min_pos,
            size,
            "minecraft:overworld"
        )
    );
}
