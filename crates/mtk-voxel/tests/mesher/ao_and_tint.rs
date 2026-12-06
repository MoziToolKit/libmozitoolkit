use glam::IVec3;
use mtk_cull::FaceCuller;
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher};
use mtk_voxel_storage::{block_index, SectionStorage, VoxelStorage};

#[test]
fn test_dirt_path_mesh_ao_neighbor_shading() {
    use glam::{Vec2, Vec3};
    use mtk_core::Direction;
    use mtk_model::{BakedElement, BakedFace, BakedModel};
    use std::collections::HashMap;

    // Build a mock dirt_path model with Y = 15/16 height
    let mut faces = HashMap::new();
    let top_y = 15.0 / 16.0;
    faces.insert(
        Direction::Up,
        BakedFace {
            direction: Direction::Up,
            texture: "minecraft:block/dirt_path_top".to_string(),
            vertices: [
                Vec3::new(0.0, top_y, 0.0), // v0 (-X, -Z)
                Vec3::new(0.0, top_y, 1.0), // v1 (-X, +Z)
                Vec3::new(1.0, top_y, 1.0), // v2 (+X, +Z)
                Vec3::new(1.0, top_y, 0.0), // v3 (+X, -Z)
            ],
            uvs: [
                Vec2::new(0.0, 0.0),
                Vec2::new(0.0, 1.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(1.0, 0.0),
            ],
            normal: Vec3::Y,
            ..Default::default()
        },
    );

    let mut model_dirt_path = BakedModel {
        block_state: "minecraft:dirt_path".to_string(),
        elements: vec![BakedElement {
            from_pos: [0.0, 0.0, 0.0],
            to_pos: [16.0, 15.0, 16.0],
            faces,
        }],
        culled_faces: Default::default(),
        unculled_faces: Vec::new(),
        ..Default::default()
    };
    model_dirt_path.rebuild_face_buckets();

    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // Place dirt_path at (2, 2, 2), and solid stone adjacent to it on the East side (3, 2, 2)
    world.set_block(2, 2, 2, "minecraft:dirt_path", None);
    world.set_block(3, 2, 2, "minecraft:stone", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        enable_ao: true,
        weld_mode: mtk_voxel_storage::WeldMode::None,
        ..Default::default()
    };

    let model_dirt_path_arc = std::sync::Arc::new(model_dirt_path);
    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |st| {
            if st.contains("dirt_path") {
                ModelSource::from(Some(model_dirt_path_arc.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );

    let ao_attr = mesh
        .get_custom_attribute(mtk_core::attribute_constants::ATTR_AO)
        .expect("mtk_ao must be emitted when enable_ao is true");
    let ao_values = match &ao_attr.data {
        mtk_core::AttributeData::Float(v) => v,
        other => panic!("Expected Float for mtk_ao, got {:?}", other),
    };
    assert!(!mesh.positions.is_empty());

    // Find the dirt_path top face at Y = 2.0 + 15/16 = 2.9375
    let mut found_top_face = false;
    for quad_idx in 0..mesh.positions.len() / 4 {
        let base = quad_idx * 4;
        let v0 = mesh.positions[base];
        let v1 = mesh.positions[base + 1];
        let v2 = mesh.positions[base + 2];
        let v3 = mesh.positions[base + 3];

        // Check if this is the dirt path top face at Y ~ 2.9375
        if (v0[1] - (2.0 + top_y)).abs() < 1e-3
            && (v1[1] - (2.0 + top_y)).abs() < 1e-3
            && (v2[1] - (2.0 + top_y)).abs() < 1e-3
            && (v3[1] - (2.0 + top_y)).abs() < 1e-3
        {
            found_top_face = true;
            let c0 = ao_values[base];
            let c1 = ao_values[base + 1];
            let c2 = ao_values[base + 2];
            let c3 = ao_values[base + 3];

            // v0 (-X, -Z) and v1 (-X, +Z) are away from East neighbor -> brightness 1.0
            let exp_full = 1.0;
            // v2 (+X, +Z) and v3 (+X, -Z) are adjacent to East solid stone -> brightness 0.8 (Minecraft BlockModelLighter)
            let exp_shaded = 0.8;
            assert!(
                (c0 - exp_full).abs() < 1e-3,
                "v0 should have full brightness {}, got {}",
                exp_full,
                c0
            );
            assert!(
                (c1 - exp_full).abs() < 1e-3,
                "v1 should have full brightness {}, got {}",
                exp_full,
                c1
            );

            // v2 (+X, +Z) and v3 (+X, -Z) are adjacent to East solid stone -> brightness 0.8
            assert!(
                (c2 - exp_shaded).abs() < 1e-3,
                "v2 should have shaded brightness {}, got {}",
                exp_shaded,
                c2
            );
            assert!(
                (c3 - exp_shaded).abs() < 1e-3,
                "v3 should have shaded brightness {}, got {}",
                exp_shaded,
                c3
            );
        }
    }

    assert!(found_top_face, "Dirt path top face must be emitted");
}

#[test]
fn test_dirt_path_adjacent_no_occlusion() {
    use glam::{Vec2, Vec3};
    use mtk_core::Direction;
    use mtk_model::{BakedElement, BakedFace, BakedModel};
    use std::collections::HashMap;

    let mut faces = HashMap::new();
    let top_y = 15.0 / 16.0;
    faces.insert(
        Direction::Up,
        BakedFace {
            direction: Direction::Up,
            texture: "minecraft:block/dirt_path_top".to_string(),
            vertices: [
                Vec3::new(0.0, top_y, 0.0),
                Vec3::new(0.0, top_y, 1.0),
                Vec3::new(1.0, top_y, 1.0),
                Vec3::new(1.0, top_y, 0.0),
            ],
            uvs: [
                Vec2::new(0.0, 0.0),
                Vec2::new(0.0, 1.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(1.0, 0.0),
            ],
            normal: Vec3::Y,
            ..Default::default()
        },
    );

    let mut model_dirt_path = BakedModel {
        block_state: "minecraft:dirt_path".to_string(),
        elements: vec![BakedElement {
            from_pos: [0.0, 0.0, 0.0],
            to_pos: [16.0, 15.0, 16.0],
            faces,
        }],
        culled_faces: Default::default(),
        unculled_faces: Vec::new(),
        ..Default::default()
    };
    model_dirt_path.rebuild_face_buckets();

    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // Place 2 adjacent dirt_path blocks at (2, 2, 2) and (3, 2, 2)
    world.set_block(2, 2, 2, "minecraft:dirt_path", None);
    world.set_block(3, 2, 2, "minecraft:dirt_path", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        enable_ao: true,
        weld_mode: mtk_voxel_storage::WeldMode::None,
        ..Default::default()
    };

    let model_dirt_path_arc = std::sync::Arc::new(model_dirt_path);
    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |st| {
            if st.contains("dirt_path") {
                ModelSource::from(Some(model_dirt_path_arc.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );

    let ao_attr = mesh
        .get_custom_attribute(mtk_core::attribute_constants::ATTR_AO)
        .expect("mtk_ao must be emitted when enable_ao is true");
    let ao_values = match &ao_attr.data {
        mtk_core::AttributeData::Float(v) => v,
        other => panic!("Expected Float for mtk_ao, got {:?}", other),
    };

    // Every emitted vertex on dirt_path top faces must be 1.0 (unoccluded by its path neighbor!)
    for (quad_idx, &ao_val) in ao_values.iter().enumerate() {
        assert!(
            (ao_val - 1.0).abs() < 1e-3,
            "Adjacent dirt_path vertex {} must have 1.0 brightness without black border, got {}",
            quad_idx,
            ao_val
        );
    }
}
#[test]
fn test_mesher_average_color_and_tint_injection() {
    use mtk_material::hex_to_linear_rgba;
    use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation, SpriteKind};

    let mut address_map = AtlasAddressMap::new();

    // 1. Stone with average_color "#787878"
    let stone_loc = mtk_resource::ResourceLocation::parse("minecraft:block/stone").unwrap();
    address_map.sprites.insert(
        stone_loc,
        AtlasSpriteLocation {
            category: "blocks".to_string(),
            sprite_kind: SpriteKind::StaticAtlas,
            chunk_id: 0,
            texture_id: 1,
            frame_0_uv_bounds: [0.0, 0.0, 0.5, 0.5],
            average_color: Some("#787878".to_string()),
            ..Default::default()
        },
    );

    // 2. Cobblestone without average_color (legacy cache fallback to white)
    let cobble_loc = mtk_resource::ResourceLocation::parse("minecraft:block/cobblestone").unwrap();
    address_map.sprites.insert(
        cobble_loc,
        AtlasSpriteLocation {
            category: "blocks".to_string(),
            sprite_kind: SpriteKind::StaticAtlas,
            chunk_id: 0,
            texture_id: 2,
            frame_0_uv_bounds: [0.5, 0.0, 1.0, 0.5],
            average_color: None,
            ..Default::default()
        },
    );

    // 3. Grass block top with average_color "#808080" (tinted)
    let grass_top_loc =
        mtk_resource::ResourceLocation::parse("minecraft:block/grass_block_top").unwrap();
    address_map.sprites.insert(
        grass_top_loc,
        AtlasSpriteLocation {
            category: "blocks".to_string(),
            sprite_kind: SpriteKind::StaticAtlas,
            chunk_id: 0,
            texture_id: 3,
            frame_0_uv_bounds: [0.0, 0.5, 0.5, 1.0],
            average_color: Some("#808080".to_string()),
            ..Default::default()
        },
    );

    let mut sec = SectionStorage::new(glam::IVec3::new(0, 0, 0));
    // Put stone at (1, 1, 1)
    let pal_stone = sec.palette.len() as u16;
    sec.palette.push("minecraft:stone".to_string());
    sec.voxels[block_index(1, 1, 1)] = pal_stone;

    // Put cobblestone at (3, 1, 1)
    let pal_cobble = sec.palette.len() as u16;
    sec.palette.push("minecraft:cobblestone".to_string());
    sec.voxels[block_index(3, 1, 1)] = pal_cobble;

    // Put grass_block at (5, 1, 1)
    let pal_grass = sec.palette.len() as u16;
    sec.palette.push("minecraft:grass_block".to_string());
    sec.voxels[block_index(5, 1, 1)] = pal_grass;

    sec.non_air_count = 3;

    let padded = mtk_voxel::build_section_padded_array(&sec, |_, _, _| "minecraft:air");
    let culler = FaceCuller::default();
    let config = MesherConfig {
        atlas_address_map: Some(std::sync::Arc::new(address_map)),
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    assert!(mesh.colors.is_some(), "mesh.colors must be populated");
    let colors = mesh.colors.as_ref().unwrap();
    // 3 cubes * 6 faces * 4 corners = 72 colors
    assert_eq!(colors.len(), 72);

    // Verify stone faces have linear "#787878"
    let expected_stone = hex_to_linear_rgba("#787878");
    for i in 0..24 {
        for c in 0..3 {
            assert!(
                (colors[i][c] - expected_stone[c]).abs() < 1e-3,
                "Stone corner {} channel {} expected {}, got {}",
                i,
                c,
                expected_stone[c],
                colors[i][c]
            );
        }
        assert_eq!(colors[i][3], 1.0);
    }

    // Verify cobblestone faces without average_color fallback to pure white [1, 1, 1, 1]
    for i in 24..48 {
        assert_eq!(
            colors[i],
            [1.0, 1.0, 1.0, 1.0],
            "Legacy chunk without average_color must fallback to pure white"
        );
    }

    // Verify grass block has tinted top face (greenish, where G > R and G > B)
    let mut found_tinted_green = false;
    for i in 48..72 {
        let col = colors[i];
        if col[1] > col[0] && col[1] > col[2] {
            found_tinted_green = true;
            break;
        }
    }
    assert!(
        found_tinted_green,
        "Grass block top face must be tinted green"
    );
}

#[test]
fn test_mesher_baked_model_atlas_uvs_average_color() {
    use mtk_core::Direction;
    use mtk_material::hex_to_linear_rgba;
    use mtk_model::{BakedFace, BakedModel};
    use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation, SpriteKind};
    use std::sync::Arc;

    let mut address_map = AtlasAddressMap::new();

    // Dirt with average_color "#866043"
    let dirt_loc = mtk_resource::ResourceLocation::parse("minecraft:block/dirt").unwrap();
    address_map.sprites.insert(
        dirt_loc,
        AtlasSpriteLocation {
            category: "blocks".to_string(),
            sprite_kind: SpriteKind::StaticAtlas,
            chunk_id: 14,
            texture_id: 3972,
            frame_0_uv_bounds: [0.0, 0.0, 0.5, 0.5],
            average_color: Some("#866043".to_string()),
            ..Default::default()
        },
    );

    let mut model = BakedModel {
        block_state: "minecraft:dirt".to_string(),
        ..Default::default()
    };
    let face = BakedFace {
        direction: Direction::Up,
        texture: "minecraft:block/dirt".to_string(),
        uv_rot: 0.0,
        uv_bounds: [0.0, 0.0, 1.0, 1.0],
        tint_index: -1,
        cullface: None,
        vertices: [
            glam::Vec3::new(0.0, 1.0, 0.0),
            glam::Vec3::new(1.0, 1.0, 0.0),
            glam::Vec3::new(1.0, 1.0, 1.0),
            glam::Vec3::new(0.0, 1.0, 1.0),
        ],
        uvs: [
            glam::Vec2::new(0.0, 0.0),
            glam::Vec2::new(1.0, 0.0),
            glam::Vec2::new(1.0, 1.0),
            glam::Vec2::new(0.0, 1.0),
        ],
        normal: glam::Vec3::new(0.0, 1.0, 0.0),
        atlas_uvs: Some([
            glam::Vec2::new(0.0, 0.0),
            glam::Vec2::new(0.1, 0.0),
            glam::Vec2::new(0.1, 0.1),
            glam::Vec2::new(0.0, 0.1),
        ]),
        atlas_chunk_id: Some(14),
        atlas_texture_id: Some(3972),
    };
    model.culled_faces[Direction::Up.to_index()].push(face);
    let model_arc = Arc::new(model);

    let mut sec = SectionStorage::new(glam::IVec3::new(0, 0, 0));
    let pal_dirt = sec.palette.len() as u16;
    sec.palette.push("minecraft:dirt".to_string());
    sec.voxels[block_index(1, 1, 1)] = pal_dirt;
    sec.non_air_count = 1;

    let padded = mtk_voxel::build_section_padded_array(&sec, |_, _, _| "minecraft:air");
    let culler = FaceCuller::default();
    let config = MesherConfig {
        atlas_address_map: Some(std::sync::Arc::new(address_map)),
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |state| {
            if state == "minecraft:dirt" {
                ModelSource::from(Some(model_arc.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );

    assert!(mesh.colors.is_some(), "mesh.colors must be present");
    let colors = mesh.colors.as_ref().unwrap();
    assert_eq!(colors.len(), 4, "Must have 4 vertex colors for 1 face");

    let expected_dirt = hex_to_linear_rgba("#866043");
    for i in 0..4 {
        for c in 0..3 {
            assert!(
                (colors[i][c] - expected_dirt[c]).abs() < 1e-3,
                "Dirt corner {} channel {} expected {}, got {}",
                i,
                c,
                expected_dirt[c],
                colors[i][c]
            );
        }
        assert_eq!(colors[i][3], 1.0);
    }
}
