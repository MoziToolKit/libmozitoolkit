use super::region::region_coord_for_section;
use super::*;
use mtk_voxel_storage::{VoxelPointCloud, VoxelStorage};

#[test]
fn region_coord_handles_negative_sections_with_euclidean_division() {
    assert_eq!(region_coord_for_section(IVec3::new(0, 0, 0), 4), (0, 0));
    assert_eq!(region_coord_for_section(IVec3::new(3, 5, 3), 4), (0, 0));
    assert_eq!(region_coord_for_section(IVec3::new(4, -2, 0), 4), (1, 0));
    assert_eq!(region_coord_for_section(IVec3::new(-1, 0, -1), 4), (-1, -1));
    assert_eq!(region_coord_for_section(IVec3::new(-4, 0, -4), 4), (-1, -1));
    assert_eq!(region_coord_for_section(IVec3::new(-5, 0, -5), 4), (-2, -2));
}

#[test]
fn invalid_region_size_returns_error() {
    let mut world = VoxelWorld::new(None, None, None);
    assert!(matches!(
        world.active_regions(0, None),
        Err(VoxelError::InvalidRegionSize(0))
    ));
    assert!(matches!(
        world.assemble_region(0, 0, -2),
        Err(VoxelError::InvalidRegionSize(-2))
    ));
    assert!(matches!(
        world.rebuild_dirty_regions(0),
        Err(VoxelError::InvalidRegionSize(0))
    ));
    assert!(matches!(
        world.extract_region_point_cloud(0, 0, 0),
        Err(VoxelError::InvalidRegionSize(0))
    ));
}

#[test]
fn active_regions_and_center_outward_ordering() {
    let mut storage = VoxelStorage::new();
    storage.set_block(0, 0, 0, "minecraft:stone", None); // chunk (0, 0) -> region (0, 0)
    storage.set_block(64, 0, 0, "minecraft:stone", None); // chunk (4, 0) -> region (1, 0)
    storage.set_block(128, 0, 0, "minecraft:stone", None); // chunk (8, 0) -> region (2, 0)
    let world = VoxelWorld::from_storage(storage, None, None, None);

    assert_eq!(
        world.active_regions(4, None).unwrap(),
        vec![(0, 0), (1, 0), (2, 0)]
    );
    // Center at chunk (8, 0) -> region (2, 0) comes first, then (1, 0), then (0, 0)
    assert_eq!(
        world.active_regions(4, Some((8, 0))).unwrap(),
        vec![(2, 0), (1, 0), (0, 0)]
    );
}

#[test]
fn rebuild_sections_only_and_assemble_region_partitions_geometry() {
    let mut storage = VoxelStorage::new();
    storage.set_block(0, 0, 0, "minecraft:stone", None); // region (0, 0)
    storage.set_block(64, 0, 0, "minecraft:dirt", None); // region (1, 0)
    let mut world = VoxelWorld::from_storage(storage, None, None, None);

    let sections = world.rebuild_sections_only(None).unwrap();
    assert_eq!(sections, 2);
    assert!(world.get_world_mesh().is_none());

    let r0 = world
        .assemble_region(0, 0, 4)
        .unwrap()
        .expect("region (0, 0) mesh");
    let r1 = world
        .assemble_region(1, 0, 4)
        .unwrap()
        .expect("region (1, 0) mesh");
    let r_empty = world.assemble_region(9, 9, 4).unwrap();
    assert!(r_empty.is_none());
    assert_eq!(r0.face_count(), 6);
    assert_eq!(r1.face_count(), 6);
}

#[test]
fn rebuild_dirty_regions_only_rebuilds_affected_and_handles_emptied_region() {
    let mut storage = VoxelStorage::new();
    storage.set_block(0, 0, 0, "minecraft:stone", None); // region (0, 0)
    storage.set_block(64, 0, 0, "minecraft:stone", None); // region (1, 0)
    let cfg = crate::types::MesherConfig {
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        ..Default::default()
    };
    let mut world = VoxelWorld::from_storage(storage, Some(cfg), None, None);
    world.rebuild_sections_only(None).unwrap();

    // Remove the single block in region (1, 0)
    world.storage.set_block(64, 0, 0, "minecraft:air", None);
    let updated = world.rebuild_dirty_regions(4).unwrap();

    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].0, (1, 0));
    assert!(
        updated[0].1.is_none(),
        "emptied region should return None so host deletes its mesh object"
    );
}

#[test]
fn replace_region_from_point_cloud_handles_deletion_and_cross_boundary_drag() {
    let mut storage = VoxelStorage::new();
    storage.set_block(15, 0, 0, "minecraft:stone", None); // chunk (0, 0) -> region (0, 0) at border
    storage.set_block(16, 0, 0, "minecraft:dirt", None); // chunk (1, 0) -> region (1, 0) with rc=1
    storage.set_block(17, 0, 0, "minecraft:oak_planks", None); // chunk (1, 0) -> region (1, 0)
    let mut world = VoxelWorld::from_storage(storage, None, None, None);
    world.rebuild_sections_only(None).unwrap();

    // Extract region (0, 0) point cloud (1 block at x=15)
    let cloud_r0 = world.extract_region_point_cloud(0, 0, 1).unwrap();
    assert_eq!(cloud_r0.len(), 1);
    assert_eq!(cloud_r0.block_x, vec![15]);

    // Simulate user deleting x=15 and dragging a new block across the boundary to x=18 (region 1, 0)
    let mut edited = VoxelPointCloud::new();
    edited.push(
        [18.5, 0.5, 0.5],
        [18, 0, 0],
        "minecraft:gold_block".to_string(),
        "minecraft:plains".to_string(),
        0,
    );

    let report = world
        .replace_region_from_point_cloud(0, 0, 1, &edited)
        .unwrap();
    assert!(report.dirty_sections > 0);
    assert_eq!(report.rebalance_cloud_regions, vec![(0, 0), (1, 0)]);

    // Region (0, 0) should now be empty; region (1, 0) should preserve x=16, x=17 AND gain x=18!
    assert_eq!(world.storage.get_block(15, 0, 0), "minecraft:air");
    assert_eq!(world.storage.get_block(16, 0, 0), "minecraft:dirt");
    assert_eq!(world.storage.get_block(17, 0, 0), "minecraft:oak_planks");
    assert_eq!(world.storage.get_block(18, 0, 0), "minecraft:gold_block");

    let updated = world.rebuild_dirty_regions(1).unwrap();
    let updated_coords: Vec<(i32, i32)> = updated.iter().map(|(c, _)| *c).collect();
    assert!(updated_coords.contains(&(0, 0)));
    assert!(updated_coords.contains(&(1, 0)));
}

#[test]
fn matches_meshing_config_detects_flag_changes() {
    let cfg = crate::types::MesherConfig::default();
    let world = VoxelWorld::new(Some(cfg.clone()), None, None);
    assert!(world.matches_meshing_config(&cfg, None));
    assert!(world.matches_meshing_config(&cfg, Some(false)));
    assert!(!world.matches_meshing_config(&cfg, Some(true)));

    let mut modified = cfg.clone();
    modified.enable_greedy_meshing = !cfg.enable_greedy_meshing;
    assert!(!world.matches_meshing_config(&modified, None));

    let mut ao_changed = cfg;
    ao_changed.enable_ao = !ao_changed.enable_ao;
    assert!(!world.matches_meshing_config(&ao_changed, None));
}
