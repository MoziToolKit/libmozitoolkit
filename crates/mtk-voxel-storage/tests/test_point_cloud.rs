use glam::IVec3;
use mtk_voxel_storage::{
    ingest_from_source, CoordinateSystem, VoxelPointCloud, VoxelStorage, VoxelTransform,
};

#[test]
fn test_point_cloud_extraction_no_culling_and_roundtrip() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // Build a solid 3x3x3 cube of stone blocks
    // Internal 1x1x1 center block (1, 1, 1) is completely occluded from all 6 sides
    for x in 0..3 {
        for y in 0..3 {
            for z in 0..3 {
                world.set_block(x, y, z, "minecraft:stone", Some("minecraft:desert"));
            }
        }
    }
    world.set_block(
        10,
        10,
        10,
        "minecraft:diamond_block",
        Some("minecraft:plains"),
    );

    let config = VoxelTransform {
        ..Default::default()
    };

    // 1. Verify point cloud extraction contains ALL 28 blocks without culling
    let cloud = world.to_point_cloud(&config);
    assert_eq!(
        cloud.len(),
        28,
        "All 28 blocks including fully occluded ones must be present"
    );

    // Check that occluded center block (1, 1, 1) is unconditionally preserved
    let mut found_center = false;
    for i in 0..cloud.len() {
        if cloud.block_x[i] == 1 && cloud.block_y[i] == 1 && cloud.block_z[i] == 1 {
            assert_eq!(cloud.state_at(i).unwrap(), "minecraft:stone");
            assert_eq!(cloud.biome_at(i).unwrap(), "minecraft:desert");
            found_center = true;
            break;
        }
    }
    assert!(found_center, "Occluded center block must be in point cloud");

    // 2. Roundtrip: reconstruct VoxelStorage from point cloud
    let restored_world = VoxelStorage::from_point_cloud(&cloud);
    for x in 0..3 {
        for y in 0..3 {
            for z in 0..3 {
                assert_eq!(restored_world.get_block(x, y, z), "minecraft:stone");
                assert_eq!(restored_world.get_biome(x, y, z), "minecraft:desert");
            }
        }
    }
    assert_eq!(
        restored_world.get_block(10, 10, 10),
        "minecraft:diamond_block"
    );
    assert_eq!(restored_world.get_biome(10, 10, 10), "minecraft:plains");

    // 3. Reconstruction must rebuild section-level quart biomes and the shared derived
    // biome metadata instead of the old lossy ad-hoc column/override map.
    let sec = restored_world
        .sections
        .get(&IVec3::new(0, 0, 0))
        .expect("section must exist");
    assert!(
        sec.biomes.is_some(),
        "point-cloud reconstruction must rebuild SectionBiomes"
    );
    assert_eq!(
        restored_world
            .biome_column_map
            .get(&[0, 0])
            .map(String::as_str),
        Some("minecraft:desert")
    );
    assert_eq!(
        restored_world
            .biome_column_map
            .get(&[10, 10])
            .map(String::as_str),
        Some("minecraft:plains")
    );
    assert!(restored_world.primary_biome.is_some());
}

#[test]
fn test_point_cloud_mesh_data_conversion() {
    let mut cloud = VoxelPointCloud::new();
    cloud.push(
        [1.5, 2.5, 3.5],
        [1, 2, 3],
        "minecraft:oak_stairs[facing=east]".to_string(),
        "minecraft:forest".to_string(),
        15,
    );

    let mesh_data = cloud.to_mesh_data();
    assert_eq!(mesh_data.positions.len(), 1);
    assert_eq!(
        mesh_data.indices.len(),
        0,
        "Point cloud mesh data must have no face indices"
    );

    let restored_cloud =
        VoxelPointCloud::from_mesh_data(&mesh_data).expect("Must parse from MeshData");
    assert_eq!(restored_cloud.len(), 1);
    assert_eq!(restored_cloud.block_x[0], 1);
    assert_eq!(restored_cloud.block_y[0], 2);
    assert_eq!(restored_cloud.block_z[0], 3);
    assert_eq!(
        restored_cloud.state_at(0).unwrap(),
        "minecraft:oak_stairs[facing=east]"
    );
    assert_eq!(restored_cloud.biome_at(0).unwrap(), "minecraft:forest");
    assert_eq!(restored_cloud.light_levels[0], 15);
}

#[test]
fn test_point_cloud_voxel_source_ingestion() {
    let mut cloud = VoxelPointCloud::new();
    cloud.push(
        [0.5, 0.5, 0.5],
        [0, 0, 0],
        "minecraft:stone".to_string(),
        "minecraft:plains".to_string(),
        0,
    );
    cloud.push(
        [16.5, 0.5, 0.5],
        [16, 0, 0],
        "minecraft:gold_block".to_string(),
        "minecraft:desert".to_string(),
        0,
    );

    let mut source = cloud.as_source();
    let mut target = VoxelStorage::new();

    let count = ingest_from_source(&mut source, &mut target, None).expect("Ingest must succeed");
    assert_eq!(count, 2, "Should have loaded 2 sections");
    assert_eq!(target.get_block(0, 0, 0), "minecraft:stone");
    assert_eq!(target.get_block(16, 0, 0), "minecraft:gold_block");
}

#[test]
fn test_point_cloud_origin_centered_alignment() {
    let mut storage = VoxelStorage::new();
    storage.set_bounds(0, 0, 0, 10, 10, 10);
    storage.set_block(0, 0, 0, "minecraft:stone", None);
    storage.set_block(9, 9, 9, "minecraft:stone", None);

    let config = VoxelTransform {
        origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
        coordinate_system: CoordinateSystem::ZUpRightHanded,
        ..Default::default()
    };

    let cloud = storage.to_point_cloud(&config);
    assert_eq!(cloud.len(), 2);
    assert!(cloud.bounds.is_some());
    let bounds = cloud.bounds.unwrap();
    assert_eq!(bounds, [0, 0, 0, 10, 10, 10]);

    // For block (0, 0, 0): center in MC is (0.5, 0.5, 0.5)
    // Bounds center: cx = 5.0, by = 0.0, cz = 5.0
    // Centered MC: (0.5 - 5.0, 0.5 - 0.0, 0.5 - 5.0) = (-4.5, 0.5, -4.5)
    // Z-Up (x, -z, y): (-4.5, 4.5, 0.5)
    for i in 0..cloud.len() {
        if cloud.block_x[i] == 0 && cloud.block_y[i] == 0 && cloud.block_z[i] == 0 {
            let p_off = i * 3;
            assert!((cloud.positions[p_off] - (-4.5)).abs() < 1e-5);
            assert!((cloud.positions[p_off + 1] - 4.5).abs() < 1e-5);
            assert!((cloud.positions[p_off + 2] - 0.5).abs() < 1e-5);
        }
    }

    // Roundtrip back to storage should preserve exact bounds
    let restored = cloud.reconstruct_storage();
    assert_eq!(restored.get_bounds(), (0, 0, 0, 10, 10, 10));
}

#[test]
fn test_point_cloud_palette_indices_building() {
    let mut cloud = VoxelPointCloud::new();
    cloud.push(
        [0.0, 0.0, 0.0],
        [0, 0, 0],
        "minecraft:stone".into(),
        "minecraft:plains".into(),
        0,
    );
    cloud.push(
        [1.0, 0.0, 0.0],
        [1, 0, 0],
        "minecraft:dirt".into(),
        "minecraft:plains".into(),
        0,
    );
    cloud.push(
        [2.0, 0.0, 0.0],
        [2, 0, 0],
        "minecraft:stone".into(),
        "minecraft:desert".into(),
        0,
    );
    cloud.push(
        [3.0, 0.0, 0.0],
        [3, 0, 0],
        "minecraft:stone".into(),
        "minecraft:plains".into(),
        0,
    );

    let state_pal = cloud.state_palette.clone();
    let state_indices = cloud.state_indices.clone();
    assert_eq!(
        state_pal,
        vec!["minecraft:stone".to_string(), "minecraft:dirt".to_string()]
    );
    assert_eq!(state_indices, vec![0, 1, 0, 0]);

    let biome_pal = cloud.biome_palette.clone();
    let biome_indices = cloud.biome_indices.clone();
    assert_eq!(
        biome_pal,
        vec![
            "minecraft:plains".to_string(),
            "minecraft:desert".to_string()
        ]
    );
    assert_eq!(biome_indices, vec![0, 0, 1, 0]);
}

#[test]
fn test_point_cloud_explicit_bounds_clipping() {
    let mut storage = VoxelStorage::new();
    // Section 0 covers [0..16, 0..16, 0..16]
    // Set explicit bounds to [0, 0, 0] with size [5, 5, 5] (i.e. x,y,z in 0..5)
    storage.set_bounds(0, 0, 0, 5, 5, 5);

    // Place block inside bounds
    storage.set_block(2, 2, 2, "minecraft:stone", None);
    // Place blocks outside bounds but inside the same section (0, 0, 0)
    storage.set_block(6, 2, 2, "minecraft:dirt", None);
    storage.set_block(15, 15, 15, "minecraft:sand", None);

    // Also populate a neighbor section that is completely outside bounds
    storage.set_block(20, 2, 2, "minecraft:glass", None);

    let config = VoxelTransform {
        ..Default::default()
    };
    let cloud = storage.to_point_cloud(&config);

    // Only the block at (2, 2, 2) should be present
    assert_eq!(
        cloud.len(),
        1,
        "Only blocks within explicit bounds should be extracted"
    );
    assert_eq!(cloud.block_x[0], 2);
    assert_eq!(cloud.block_y[0], 2);
    assert_eq!(cloud.block_z[0], 2);
    assert_eq!(cloud.state_at(0).unwrap(), "minecraft:stone");
}

#[test]
fn test_point_cloud_block_entity_palette_and_roundtrip() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    world.set_block(0, 0, 0, "minecraft:stone", Some("minecraft:plains"));
    world.set_block(
        1,
        1,
        1,
        "minecraft:decorated_pot[facing=north]",
        Some("minecraft:desert"),
    );
    let pot = mtk_model::BlockEntityData::new_decorated_pot([
        Some("minecraft:angler_pottery_sherd"),
        Some("brick"),
        Some("blade"),
        Some("miner_pottery_pattern"),
    ]);
    world.set_block_entity(1, 1, 1, Some(pot.clone()));

    world.set_block(2, 2, 2, "minecraft:banner", Some("minecraft:plains"));
    let banner = mtk_model::BlockEntityData::new_banner(
        "blue",
        vec![("stripe_top", "white"), ("flower", "red")],
    );
    world.set_block_entity(2, 2, 2, Some(banner.clone()));

    // Repeated banner to verify deduplication in entity_palette
    world.set_block(3, 3, 3, "minecraft:banner", Some("minecraft:plains"));
    world.set_block_entity(3, 3, 3, Some(banner.clone()));

    let config = VoxelTransform {
        ..Default::default()
    };
    let cloud = world.to_point_cloud(&config);

    assert_eq!(cloud.len(), 4);
    assert!(cloud.has_entities());
    // 2 unique block entities: pot and banner
    assert_eq!(
        cloud.entity_palette.len(),
        2,
        "Repeated banner must be deduplicated in entity_palette"
    );
    assert_eq!(cloud.entity_indices.len(), 4);

    // Stone at (0,0,0) has no entity -> index -1
    let stone_idx = (0..4).find(|&i| cloud.block_x[i] == 0).unwrap();
    assert_eq!(cloud.entity_indices[stone_idx], -1);
    assert_eq!(cloud.entity_at(stone_idx), None);

    // Both banners have identical entity index >= 0
    let b1_idx = (0..4).find(|&i| cloud.block_x[i] == 2).unwrap();
    let b2_idx = (0..4).find(|&i| cloud.block_x[i] == 3).unwrap();
    assert!(cloud.entity_indices[b1_idx] >= 0);
    assert_eq!(cloud.entity_indices[b1_idx], cloud.entity_indices[b2_idx]);

    // MeshData roundtrip
    let mesh_data = cloud.to_mesh_data();
    let restored_cloud =
        VoxelPointCloud::from_mesh_data(&mesh_data).expect("Must parse from MeshData");
    assert_eq!(restored_cloud.entity_palette, cloud.entity_palette);
    assert_eq!(restored_cloud.entity_indices, cloud.entity_indices);

    // Storage roundtrip
    let restored_world = restored_cloud.reconstruct_storage();
    assert_eq!(restored_world.get_block_entity(1, 1, 1), Some(&pot));
    assert_eq!(restored_world.get_block_entity(2, 2, 2), Some(&banner));
    assert_eq!(restored_world.get_block_entity(3, 3, 3), Some(&banner));
    assert_eq!(restored_world.get_block_entity(0, 0, 0), None);
}

#[test]
fn test_point_cloud_and_sparse_payload_static_entity_roundtrip() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // Co-located block at (2, 3, 4) plus a hanging painting & an item frame at the same block_pos.
    world.set_block(2, 3, 4, "minecraft:torch", Some("minecraft:plains"));
    let painting = mtk_model::StaticEntityData {
        entity_uuid: None,
        pos: [2.5, 3.5, 4.96875],
        block_pos: [2, 3, 4],
        facing: mtk_core::Direction::North,
        kind: mtk_model::StaticEntityKind::Painting {
            variant: "minecraft:kebab".to_string(),
        },
    };
    let frame = mtk_model::StaticEntityData {
        entity_uuid: None,
        pos: [2.03125, 3.5, 4.5],
        block_pos: [2, 3, 4],
        facing: mtk_core::Direction::East,
        kind: mtk_model::StaticEntityKind::ItemFrame {
            glowing: true,
            invisible: false,
            fixed: false,
            item_rotation: 3,
            item: Some(mtk_model::FramedItemData {
                item_id: "minecraft:diamond_sword".to_string(),
                ..Default::default()
            }),
        },
    };
    world.add_static_entity(painting.clone());
    world.add_static_entity(frame.clone());

    let config = VoxelTransform {
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        ..Default::default()
    };
    let cloud = world.to_point_cloud(&config);
    assert_eq!(
        cloud.len(),
        3,
        "torch + painting + item_frame must all be points"
    );

    // Verify painting point sits at its exact floating-point center position, not integer block center.
    let painting_idx = (0..cloud.len())
        .find(|&i| cloud.state_at(i) == Some("minecraft:painting"))
        .expect("painting point must exist");
    let px = cloud.positions[painting_idx * 3];
    let py = cloud.positions[painting_idx * 3 + 1];
    let pz = cloud.positions[painting_idx * 3 + 2];
    assert!((px - 2.5).abs() < 1e-5 && (py - 3.5).abs() < 1e-5 && (pz - 4.96875).abs() < 1e-5);

    // SparseVoxelPayload (.mtkscene VOXL chunk) roundtrip preserves float center + co-located block!
    let sparse =
        mtk_voxel_storage::SparseVoxelPayload::from_point_cloud(&cloud).expect("to sparse");
    let cloud_from_sparse = sparse.to_point_cloud(Some(&config));
    assert_eq!(cloud_from_sparse.positions, cloud.positions);

    let restored = sparse.reconstruct_storage();
    assert_eq!(
        restored.get_block(2, 3, 4),
        "minecraft:torch",
        "static entities must not clobber co-located blocks"
    );
    let sec = restored
        .sections
        .get(&glam::IVec3::ZERO)
        .expect("section 0 must exist");
    assert_eq!(sec.static_entities, vec![painting, frame]);
}
