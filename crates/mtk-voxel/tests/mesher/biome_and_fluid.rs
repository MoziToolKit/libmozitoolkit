use glam::IVec3;
use mtk_cull::FaceCuller;
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher};
use mtk_voxel_storage::{SectionBiomes, SectionStorage, VoxelStorage};

#[test]
fn test_grass_block_meshing_no_duplicate_overlay_faces() {
    use mtk_core::Direction;
    use mtk_model::{BakedElement, BakedFace, BakedModel};
    use std::collections::HashMap;
    use std::sync::Arc;

    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(0, 0, 0, "minecraft:grass_block[snowy=false]", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();

    // Construct a simulated grass_block BakedModel with 2 elements:
    // Element 0: 6 canonical faces (down=dirt, up=grass_block_top, 4x grass_block_side)
    // Element 1: 4 overlay decal faces (4x grass_block_side_overlay)
    let mut el0_faces = HashMap::new();
    for dir in Direction::ALL {
        let tex = match dir {
            Direction::Down => "minecraft:block/dirt",
            Direction::Up => "minecraft:block/grass_block_top",
            _ => "minecraft:block/grass_block_side",
        };
        el0_faces.insert(
            dir,
            BakedFace {
                direction: dir,
                texture: tex.to_string(),
                tint_index: if dir == Direction::Up { 0 } else { -1 },
                cullface: Some(dir),
                vertices: [glam::Vec3::ZERO; 4],
                uvs: [glam::Vec2::ZERO; 4],
                ..Default::default()
            },
        );
    }

    let mut el1_faces = HashMap::new();
    for dir in [
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
    ] {
        el1_faces.insert(
            dir,
            BakedFace {
                direction: dir,
                texture: "minecraft:block/grass_block_side_overlay".to_string(),
                tint_index: 0,
                cullface: Some(dir),
                vertices: [glam::Vec3::ZERO; 4],
                uvs: [glam::Vec2::ZERO; 4],
                ..Default::default()
            },
        );
    }

    let grass_model = Arc::new(BakedModel {
        block_state: "minecraft:grass_block[snowy=false]".to_string(),
        elements: vec![
            BakedElement {
                from_pos: [0.0, 0.0, 0.0],
                to_pos: [16.0, 16.0, 16.0],
                faces: el0_faces,
            },
            BakedElement {
                from_pos: [0.0, 0.0, 0.0],
                to_pos: [16.0, 16.0, 16.0],
                faces: el1_faces,
            },
        ],
        obj_faces: Vec::new(),
        faces: std::array::from_fn(|_| BakedFace::default()),
        is_cube: true,
        is_opaque: true,
        is_emissive: false,
        cull_meta: None,
        culled_faces: Default::default(),
        unculled_faces: Default::default(),
        ..Default::default()
    });

    let config = MesherConfig {
        weld_mode: mtk_voxel_storage::WeldMode::None,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |name| {
            if name.contains("grass_block") {
                ModelSource::from(Some(grass_model.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );

    // Exactly 6 cube faces should be emitted; the 4 overlay decal faces must be skipped!
    assert_eq!(
        mesh.face_count(),
        6,
        "Must emit exactly 6 faces, not 10 faces!"
    );
    assert_eq!(mesh.triangle_count(), 12);
    assert_eq!(mesh.vertex_count(), 24);

    // Verify tint data attributes
    let tint_data_attr = mesh
        .get_custom_attribute("mtk_biome_tint_data")
        .expect("Must have mtk_biome_tint_data");
    let tint_data = match &tint_data_attr.data {
        mtk_core::AttributeData::Float4(v) => v,
        _ => panic!("Expected Float4"),
    };
    assert_eq!(tint_data.len(), 6);

    // Face order is not part of the attribute contract; classify by tint payload.
    let up_faces = tint_data
        .iter()
        .filter(|td| td[0] == 1.0 && td[1] == 1.0 && td[2] == 1.0 && td[3] == 1.0)
        .count();
    let down_faces = tint_data.iter().filter(|td| td[2] == 0.0).count();
    let side_faces = tint_data
        .iter()
        .filter(|td| td[0] == 0.0 && td[1] == 1.0 && td[2] == 1.0 && td[3] == 1.0)
        .count();

    assert_eq!(up_faces, 1, "Exactly one grass top face must be tinted");
    assert_eq!(down_faces, 1, "Dirt bottom face must be untinted");
    assert_eq!(
        side_faces, 4,
        "All four side faces must tint only the overlay"
    );
}

#[test]
fn test_biome_transition_smoothing() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    // Left half (x in 0..8): plains, Right half (x in 8..16): desert
    for x in 0..16 {
        for z in 0..16 {
            let biome = if x < 8 {
                "minecraft:plains"
            } else {
                "minecraft:desert"
            };
            world.set_block(x, 0, z, "minecraft:grass_block", Some(biome));
        }
    }

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    assert!(
        padded.biome_data.is_some(),
        "Padded array must contain smoothed biome data"
    );

    let biome_cols = padded.biome_data.as_ref().unwrap();
    assert_eq!(biome_cols.len(), 256);

    let plains_pal = mtk_material::get_biome_palette("plains");
    let desert_pal = mtk_material::get_biome_palette("desert");

    // Deep in plains (x = 0, z = 8)
    let col_plains = &biome_cols[8];
    // Deep in desert (x = 15, z = 8)
    let col_desert = &biome_cols[15 * 16 + 8];
    // On the transition boundary (x = 7, z = 8 and x = 8, z = 8)
    let col_trans_7 = &biome_cols[7 * 16 + 8];
    let col_trans_8 = &biome_cols[8 * 16 + 8];

    // Colormap UVs must smoothly transition
    let _plains_uv = plains_pal.colormap_uv();
    let _desert_uv = desert_pal.colormap_uv();

    assert!(col_plains.colormap_uv[0] > col_desert.colormap_uv[0]);
    assert!(col_trans_7.colormap_uv[0] <= col_plains.colormap_uv[0] + 1e-4);
    assert!(col_trans_7.colormap_uv[0] >= col_trans_8.colormap_uv[0] - 1e-4);
    assert!(col_trans_8.colormap_uv[0] >= col_desert.colormap_uv[0] - 1e-4);

    // Mesh the section and verify mtk_biome_tint_color
    let culler = FaceCuller::default();
    let config = MesherConfig::default();
    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    assert!(
        mesh.get_custom_attribute("mtk_colormap_uv").is_none(),
        "mtk_colormap_uv must be retired"
    );

    let color_attr = mesh
        .get_custom_attribute("mtk_biome_tint_color")
        .expect("Must have mtk_biome_tint_color");
    let colors = match &color_attr.data {
        mtk_core::AttributeData::Float4(v) => v,
        _ => panic!("Expected Float4"),
    };
    assert!(!colors.is_empty());

    // Verify there are multiple distinct intermediate values in mtk_biome_tint_color across the transition!
    let mut distinct_col = std::collections::HashSet::new();
    for col in colors {
        distinct_col.insert((
            (col[0] * 100.0).round() as i32,
            (col[1] * 100.0).round() as i32,
        ));
    }
    assert!(
        distinct_col.len() > 2,
        "Transition zone must produce continuous blended gradient values, not a binary step!"
    );
}

#[test]
fn test_selection_boundary_no_color_bleeding() {
    let mut world = VoxelStorage::new();
    // Selection with non-zero world coordinates
    let min_x = 100;
    let min_y = 64;
    let min_z = 200;
    let size_x = 16;
    let size_y = 16;
    let size_z = 16;

    world.set_bounds(min_x, min_y, min_z, size_x, size_y, size_z);

    // Populate every block in the selection with desert biome
    for x in 0..16 {
        for z in 0..16 {
            world.set_block(
                min_x + x,
                min_y,
                min_z + z,
                "minecraft:grass_block",
                Some("minecraft:desert"),
            );
        }
    }

    let sec_coord = IVec3::new(min_x >> 4, min_y >> 4, min_z >> 4);
    let padded = mtk_voxel::get_section_padded_array(&world, sec_coord);
    assert!(padded.biome_data.is_some());

    let biome_cols = padded.biome_data.as_ref().unwrap();
    let desert_pal = mtk_material::get_biome_palette("desert");
    let desert_uv = desert_pal.colormap_uv();
    let desert_grass = desert_pal.grass_linear();

    // Verify all 256 columns, especially boundary columns, have ZERO bleeding into default Plains
    for lx in 0..16 {
        for lz in 0..16 {
            let col = &biome_cols[lx * 16 + lz];
            assert!(
                (col.colormap_uv[0] - desert_uv[0]).abs() < 1e-4,
                "Col ({}, {}) colormap_uv[0] was {}, expected desert {}",
                lx,
                lz,
                col.colormap_uv[0],
                desert_uv[0]
            );
            assert!(
                (col.colormap_uv[1] - desert_uv[1]).abs() < 1e-4,
                "Col ({}, {}) colormap_uv[1] was {}, expected desert {}",
                lx,
                lz,
                col.colormap_uv[1],
                desert_uv[1]
            );
            assert!(
                (col.grass_color[0] - desert_grass[0]).abs() < 1e-4,
                "Col ({}, {}) grass_color was contaminated by bleeding",
                lx,
                lz
            );
        }
    }
}

#[test]
fn test_waterlogged_isolated_block_meshing() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // An isolated kelp block in air at (2, 2, 2) (canonical vanilla state without explicit waterlogged)
    world.set_block(2, 2, 2, "minecraft:kelp[age=0]", None);
    // An isolated waterlogged slab in air at (5, 5, 5)
    world.set_block(
        5,
        5,
        5,
        "minecraft:oak_slab[type=bottom,waterlogged=true]",
        None,
    );

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig::default();

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    // Both isolated kelp and isolated waterlogged slab MUST emit water geometry
    // into the mesh even without pre-baked element models!
    // Specifically, water top, bottom, and side faces should be emitted in open air.
    assert!(mesh.face_count() > 0);
    // 2 isolated waterlogged blocks in air with fallback unit cube:
    // - kelp: 6 fluid faces + 6 solid faces (its own occlusion shape is empty)
    // - bottom slab: 5 fluid faces (the fluid bottom is coplanar with the slab bottom and
    //   is self-occluded by vanilla `isFaceOccludedBySelf`) + 6 solid faces
    // Total: 11 + 12 = 23.
    assert_eq!(mesh.face_count(), 23);
}

#[test]
fn test_waterlogged_isolated_block_with_baked_model() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // An isolated waterlogged slab in air at (5, 5, 5)
    world.set_block(
        5,
        5,
        5,
        "minecraft:oak_slab[type=bottom,waterlogged=true]",
        None,
    );

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig::default();

    // Create a mock baked model for the slab (without waterlogged in its block_state)
    let face = mtk_model::BakedFace {
        direction: mtk_core::Direction::Up,
        vertices: [
            glam::Vec3::new(0.0, 0.5, 0.0),
            glam::Vec3::new(0.0, 0.5, 1.0),
            glam::Vec3::new(1.0, 0.5, 1.0),
            glam::Vec3::new(1.0, 0.5, 0.0),
        ],
        texture: "minecraft:block/oak_planks".to_string(),
        ..Default::default()
    };
    let mut faces_map = std::collections::HashMap::new();
    faces_map.insert(mtk_core::Direction::Up, face);
    let mut slab_model = mtk_model::BakedModel {
        block_state: "minecraft:oak_slab[type=bottom]".to_string(),
        elements: vec![mtk_model::BakedElement {
            from_pos: [0.0, 0.0, 0.0],
            to_pos: [16.0, 8.0, 16.0],
            faces: faces_map,
        }],
        obj_faces: Vec::new(),
        faces: std::array::from_fn(|_| mtk_model::BakedFace::default()),
        is_cube: false,
        is_opaque: false,
        is_emissive: false,
        cull_meta: None,
        culled_faces: Default::default(),
        unculled_faces: Vec::new(),
        ..Default::default()
    };
    slab_model.rebuild_face_buckets();
    let slab_arc = std::sync::Arc::new(slab_model);

    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |state| {
            if state.contains("oak_slab") {
                ModelSource::from(Some(slab_arc.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );

    // 1 solid model face + 5 fluid faces. The fluid bottom face is coplanar with the
    // waterlogged bottom slab and is self-occluded like vanilla `FluidRenderer`.
    assert_eq!(mesh.face_count(), 6);
}
#[test]
fn test_submerged_seagrass_and_kelp_seamless_meshing() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // Seabed: dirt at (1, 0, 1)
    world.set_block(1, 0, 1, "minecraft:dirt", None);
    // Seagrass at (1, 1, 1) (vanilla state string without waterlogged=true)
    world.set_block(1, 1, 1, "minecraft:seagrass", None);
    // Water above seagrass at (1, 2, 1)
    world.set_block(1, 2, 1, "minecraft:water[level=0]", None);
    // Water adjacent to seagrass at (1, 1, 2)
    world.set_block(1, 1, 2, "minecraft:water[level=0]", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        weld_mode: mtk_voxel_storage::WeldMode::None,
        mesh_fluids: true,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    // Seagrass at (1, 1, 1) must emit water geometry merged with water above and adjacent.
    // The mutual face between seagrass (1, 1, 1) and water above (1, 2, 1) must be CULLED.
    // The mutual face between seagrass (1, 1, 1) and water adjacent (1, 1, 2) must be CULLED.
    assert!(mesh.face_count() > 0);

    // Verify there is no horizontal water face at y=2.0 between seagrass and water above
    for (i, norm) in mesh.normals.iter().enumerate().step_by(4) {
        let p0 = mesh.positions[mesh.indices[i / 4 * 6] as usize];
        // If normal is (0, 1, 0) or (0, -1, 0) and at x=1, z=1
        if (p0[0] - 1.0).abs() < 0.1 && (p0[2] - 1.0).abs() < 0.1 {
            // Internal horizontal boundary at y=2.0 between (1,1,1) and (1,2,1) MUST NOT exist
            assert!(
                !((p0[1] - 2.0).abs() < 1e-3 && norm[1].abs() > 0.9),
                "Internal dividing water face at y=2.0 between seagrass and water above must be culled!"
            );
        }
    }
}

#[test]
fn test_3d_caves_and_cliffs_biome_tinting() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    let mut sec = SectionStorage::new(IVec3::new(0, 0, 0));
    let mut biomes = SectionBiomes::uniform("minecraft:lush_caves");
    for qx in 0..4 {
        for qz in 0..4 {
            for qy in 2..4 {
                biomes.set_quart_biome(qx, qy, qz, "minecraft:dark_forest");
            }
        }
    }
    assert!(biomes.varies_vertically());
    sec.biomes = Some(biomes);

    sec.set_local(4, 1, 4, "minecraft:grass_block");
    sec.set_local(4, 12, 4, "minecraft:grass_block");
    world.sections.insert(IVec3::new(0, 0, 0), sec);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    assert!(padded.biome_data.is_some());
    let biome_cols = padded.biome_data.as_ref().unwrap();
    assert_eq!(
        biome_cols.len(),
        1024,
        "3D biome section must generate 1024 quart entries"
    );

    let bottom_idx = (4 << 4) | 4;
    let top_idx = (3 << 8) | (4 << 4) | 4;
    let bottom_col = &biome_cols[bottom_idx];
    let top_col = &biome_cols[top_idx];

    assert_ne!(bottom_col.grass_color, top_col.grass_color);

    let culler = FaceCuller::default();
    let config = MesherConfig::default();
    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    assert!(mesh.face_count() > 0);
}
