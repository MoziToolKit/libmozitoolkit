use super::*;

#[test]
fn test_raw_sparse_state_hash_matches_core_storage_hash_with_entities() {
    use mtk_core::Direction;
    use mtk_model::{
        BannerPatternLayer, BlockEntityData, FramedItemData, StaticEntityData, StaticEntityKind,
    };
    use mtk_voxel_storage::{
        block_index, compute_sparse_state_hash_for_storage, SectionStorage, VoxelStorage,
    };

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

    let total_voxels = (size.x * size.y * size.z) as usize;
    let mut raw_states = vec![0u32; total_voxels];
    let state_palette = vec![
        "minecraft:air".to_string(),
        "minecraft:stone".to_string(),
        "minecraft:white_banner[rotation=0]".to_string(),
    ];
    raw_states[0] = 1;
    raw_states[2 * 4 + 2] = 2;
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
        &[frame, painting],
    );
    assert_eq!(
        hash_storage, hash_raw_reversed,
        "compute_sparse_state_hash_from_raw must match core storage hash regardless of static entity order"
    );
}
