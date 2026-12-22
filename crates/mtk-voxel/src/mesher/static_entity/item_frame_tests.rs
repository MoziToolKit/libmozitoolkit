use super::*;
use crate::mesher::SectionMesher;
use mtk_core::constants::voxel::PADDED_VOLUME;
use mtk_cull::FaceCuller;
use mtk_model::StaticEntityKind;

#[test]
fn item_frame_base_transform_matches_vanilla_for_all_six_directions() {
    let local_wall_point = Vec3::new(0.0, 0.0, 0.5);
    let bp = [10, 20, 30];

    let north = item_frame_base_transform(bp, Direction::North).transform_point3(local_wall_point);
    assert!(
        north.abs_diff_eq(Vec3::new(10.5, 20.5, 31.0), 1e-5),
        "north={north}"
    );

    let south = item_frame_base_transform(bp, Direction::South).transform_point3(local_wall_point);
    assert!(
        south.abs_diff_eq(Vec3::new(10.5, 20.5, 30.0), 1e-5),
        "south={south}"
    );

    let up = item_frame_base_transform(bp, Direction::Up).transform_point3(local_wall_point);
    assert!(up.abs_diff_eq(Vec3::new(10.5, 20.0, 30.5), 1e-5), "up={up}");

    let down = item_frame_base_transform(bp, Direction::Down).transform_point3(local_wall_point);
    assert!(
        down.abs_diff_eq(Vec3::new(10.5, 21.0, 30.5), 1e-5),
        "down={down}"
    );

    let east = item_frame_base_transform(bp, Direction::East).transform_point3(local_wall_point);
    assert!(
        east.abs_diff_eq(Vec3::new(10.0, 20.5, 30.5), 1e-5),
        "east={east}"
    );

    let west = item_frame_base_transform(bp, Direction::West).transform_point3(local_wall_point);
    assert!(
        west.abs_diff_eq(Vec3::new(11.0, 20.5, 30.5), 1e-5),
        "west={west}"
    );
}

#[test]
fn item_frame_item_transform_applies_fixed_scale_and_rotation() {
    let base = item_frame_base_transform([0, 0, 0], Direction::North);
    let block_fixed = ModelTransform {
        rotation: [0.0, 0.0, 0.0],
        translation: [0.0, 0.0, 0.0],
        scale: [0.5, 0.5, 0.5],
    };
    let tf = item_frame_item_transform(base, false, 0, block_fixed);
    let center = tf.transform_point3(Vec3::splat(0.5));
    assert!(
        center.abs_diff_eq(Vec3::new(0.5, 0.5, 0.9375), 1e-5),
        "center={center}"
    );

    let corner = tf.transform_point3(Vec3::ONE);
    assert!(
        corner.abs_diff_eq(Vec3::new(0.625, 0.625, 0.9375 + 0.125), 1e-5),
        "corner={corner}"
    );
}

#[test]
fn item_frame_with_player_head_emits_skull_geometry_through_voxel_pipeline() {
    let padded = PaddedVoxelArray {
        coord: IVec3::ZERO,
        palette: vec!["minecraft:air".to_string()],
        padded_voxels: vec![0u16; PADDED_VOLUME],
        is_empty: false,
        biome_data: None,
        biome_column_names: None,
        block_entities: Default::default(),
        static_entities: vec![StaticEntityData {
            entity_uuid: None,
            pos: [1.5, 2.5, 3.96875],
            block_pos: [1, 2, 3],
            facing: Direction::North,
            kind: StaticEntityKind::ItemFrame {
                glowing: false,
                invisible: true,
                fixed: false,
                item_rotation: 2,
                item: Some(FramedItemData {
                    item_id: "minecraft:player_head".to_string(),
                    block_entity: Some(mtk_model::BlockEntityData::new_skull(
                        mtk_model::SkullKind::Player,
                        None,
                        None,
                    )),
                    ..Default::default()
                }),
            },
        }],
    };

    let culler = FaceCuller::default();
    let config = MesherConfig {
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        ..Default::default()
    };
    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    assert!(
        mesh.face_count() >= 6,
        "framed player head must emit skull geometry via BuiltinModelRegistry"
    );
}

#[test]
fn item_frame_copper_golem_statue_preserves_block_state_pose() {
    let mesh_for_pose = |pose: Option<&str>| {
        let mut props = std::collections::BTreeMap::new();
        if let Some(p) = pose {
            props.insert("copper_golem_pose".to_string(), p.to_string());
        }
        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec!["minecraft:air".to_string()],
            padded_voxels: vec![0u16; PADDED_VOLUME],
            is_empty: false,
            biome_data: None,
            biome_column_names: None,
            block_entities: Default::default(),
            static_entities: vec![StaticEntityData {
                entity_uuid: None,
                pos: [1.5, 2.5, 3.96875],
                block_pos: [1, 2, 3],
                facing: Direction::North,
                kind: StaticEntityKind::ItemFrame {
                    glowing: false,
                    invisible: true,
                    fixed: false,
                    item_rotation: 0,
                    item: Some(FramedItemData {
                        item_id: "minecraft:weathered_copper_golem_statue".to_string(),
                        block_state_properties: props,
                        ..Default::default()
                    }),
                },
            }],
        };
        let culler = FaceCuller::default();
        let config = MesherConfig {
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
            ..Default::default()
        };
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config)
    };

    let standing = mesh_for_pose(Some("standing"));
    let star = mesh_for_pose(Some("star"));
    assert!(
        standing.face_count() >= 24 && star.face_count() >= 24,
        "both copper golem statue poses must emit full builtin geometry"
    );
    // Star pose raises/spreads the arms horizontally, producing a strictly wider X span than standing.
    let x_span = |m: &MeshData| {
        let min_x = m
            .positions
            .iter()
            .map(|p| p[0])
            .fold(f32::INFINITY, f32::min);
        let max_x = m
            .positions
            .iter()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        max_x - min_x
    };
    assert!(
        x_span(&star) > x_span(&standing) + 0.05,
        "star pose ({}) must be wider than standing pose ({})",
        x_span(&star),
        x_span(&standing)
    );
}

#[test]
fn item_frame_filled_map_overrides_with_zero_overlap_dedicated_model() {
    use mtk_core::constants::atlas::{dynamic_map_texture_key, DEFAULT_DYNAMIC_MAPS_CHUNK_ID};
    use mtk_texture::{AtlasAddressMap, DynamicAtlasManager};
    use std::sync::Arc;

    let mut map_mgr = DynamicAtlasManager::new_maps();
    let map_key = dynamic_map_texture_key(42);
    let (cid, slot) = map_mgr.allocate_slot(&map_key);
    assert_eq!(cid, DEFAULT_DYNAMIC_MAPS_CHUNK_ID);
    map_mgr
        .blit_skin_rgba(
            cid,
            slot,
            &vec![200u8; mtk_core::MAP_RGBA8_BYTE_LEN],
            128,
            128,
        )
        .unwrap();

    let mut atlas = AtlasAddressMap::new();
    map_mgr.register_to_address_map(&mut atlas);

    let build_mesh = |invisible: bool, item_rotation: u8| {
        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec!["minecraft:air".to_string()],
            padded_voxels: vec![0u16; PADDED_VOLUME],
            is_empty: false,
            biome_data: None,
            biome_column_names: None,
            block_entities: Default::default(),
            static_entities: vec![StaticEntityData {
                entity_uuid: None,
                pos: [2.5, 3.5, 4.03125],
                block_pos: [2, 3, 4],
                facing: Direction::South,
                kind: StaticEntityKind::ItemFrame {
                    glowing: false,
                    invisible,
                    fixed: false,
                    item_rotation,
                    item: Some(FramedItemData {
                        item_id: "minecraft:filled_map".to_string(),
                        map_id: Some(42),
                        ..Default::default()
                    }),
                },
            }],
        };
        let config = MesherConfig {
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
            atlas_address_map: Some(Arc::new(atlas.clone())),
            ..Default::default()
        };
        SectionMesher::mesh_section(
            &padded,
            &FaceCuller::default(),
            |_| ModelSource::None,
            &config,
        )
    };

    // Visible framed map: exactly 6 watertight quads (1 map front + 5 birch wood backing/rim)
    let visible_mesh = build_mesh(false, 0);
    assert_eq!(visible_mesh.quad_count(), 6);
    assert!(visible_mesh.has_dynamic_entity_chunks());
    assert_eq!(
        visible_mesh
            .face_materials
            .iter()
            .filter(|&&m| m == DEFAULT_DYNAMIC_MAPS_CHUNK_ID)
            .count(),
        1
    );

    // Invisible framed map: exactly 1 map front quad
    let invisible_mesh = build_mesh(true, 0);
    assert_eq!(invisible_mesh.quad_count(), 1);
    assert_eq!(
        invisible_mesh.face_materials,
        vec![DEFAULT_DYNAMIC_MAPS_CHUNK_ID]
    );

    // 90° clockwise rotation changes UV corner ordering
    let rotated_mesh = build_mesh(true, 1);
    assert_eq!(rotated_mesh.quad_count(), 1);
    assert_ne!(invisible_mesh.uvs, rotated_mesh.uvs);
}
