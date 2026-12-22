use mtk_voxel_storage::{BlockEntityData, CoordinateSystem, SparseVoxelPayload, VoxelTransform};

#[test]
fn test_sparse_voxel_payload_push_and_roundtrip() {
    let mut payload = SparseVoxelPayload::new();
    payload.push(
        10,
        64,
        -20,
        "minecraft:stone",
        "minecraft:plains",
        None,
        Some(15),
    );
    payload.push(
        10,
        65,
        -20,
        "minecraft:white_banner[rotation=2]",
        "minecraft:plains",
        Some(&BlockEntityData::new_banner(
            "white",
            vec![("stripe_top", "blue")],
        )),
        Some(14),
    );
    payload.push(
        11,
        65,
        -20,
        "minecraft:decorated_pot[facing=north]",
        "minecraft:plains",
        Some(&BlockEntityData::new_decorated_pot([
            Some("angler"),
            None,
            None,
            None,
        ])),
        None,
    );

    assert_eq!(payload.len(), 3);
    assert_eq!(payload.state_palette.len(), 3);
    assert_eq!(payload.biome_palette.len(), 1);
    assert_eq!(payload.entity_palette.len(), 2);

    // Verify typed lookup
    let be1 = payload.entity_data_at(1).expect("Must find banner");
    match be1 {
        BlockEntityData::Banner { base_color, .. } => {
            assert_eq!(base_color, "white");
        }
        _ => panic!("Expected Banner"),
    }

    // Convert to point cloud and verify
    let cloud = payload.to_point_cloud(None);
    assert_eq!(cloud.len(), 3);
    assert_eq!(cloud.entity_palette.len(), 2);
    assert_eq!(cloud.state_at(0), Some("minecraft:stone"));
    assert_eq!(
        cloud.state_at(1),
        Some("minecraft:white_banner[rotation=2]")
    );
    assert!(cloud.entity_at(1).unwrap().contains("\"minecraft:banner\""));

    // Roundtrip from point cloud back to sparse payload
    let payload2 =
        SparseVoxelPayload::from_point_cloud(&cloud).expect("Must convert from point cloud");
    assert_eq!(payload.len(), payload2.len());
    assert_eq!(payload.state_palette, payload2.state_palette);
    assert_eq!(payload.entity_palette, payload2.entity_palette);
    assert_eq!(payload.columns.x, payload2.columns.x);
    assert_eq!(payload.columns.y, payload2.columns.y);
    assert_eq!(payload.columns.z, payload2.columns.z);
}

#[test]
fn test_sparse_voxel_json_serde() {
    let mut payload = SparseVoxelPayload::new();
    payload.bounds = [0, 0, 0, 16, 16, 16];
    payload.push(
        5,
        10,
        15,
        "minecraft:oak_sign[rotation=4]",
        "minecraft:the_end",
        Some(&BlockEntityData::new_skull(
            mtk_model::skull::SkullKind::Skeleton,
            Some(4),
            None,
        )),
        Some(15),
    );

    let json = payload.to_json().expect("Serialize sparse payload to json");
    assert!(json.contains("minecraft:skull"));

    let deserialized = SparseVoxelPayload::from_json(&json).expect("Deserialize json");
    assert_eq!(payload, deserialized);
}

#[test]
fn test_to_point_cloud_origin_centered_auto_bounds() {
    let mut payload = SparseVoxelPayload::new();
    payload.bounds = [10, 20, 30, 10, 10, 10]; // center_x = 10 + 5 = 15, base_y = 20, center_z = 30 + 5 = 35
    payload.push(
        10,
        20,
        30,
        "minecraft:stone",
        "minecraft:plains",
        None,
        None,
    );

    let config = VoxelTransform {
        origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
        selection_bounds: None,
        coordinate_system: CoordinateSystem::Minecraft,
    };

    let cloud = payload.to_point_cloud(Some(&config));
    // pos.x = 10.5 - 15.0 = -4.5
    // pos.y = 20.5 - 20.0 = 0.5
    // pos.z = 30.5 - 35.0 = -4.5
    assert!((cloud.positions[0] - (-4.5)).abs() < 1e-4);
    assert!((cloud.positions[1] - 0.5).abs() < 1e-4);
    assert!((cloud.positions[2] - (-4.5)).abs() < 1e-4);
}
