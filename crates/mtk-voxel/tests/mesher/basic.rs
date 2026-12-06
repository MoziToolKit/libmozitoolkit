use crate::common;
use glam::IVec3;
use mtk_cull::FaceCuller;
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher};
use mtk_voxel_storage::VoxelStorage;

#[test]
fn test_solid_cube_culling_in_mesher() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // 2 adjacent solid cubes at (0,0,0) and (1,0,0)
    world.set_block(0, 0, 0, "minecraft:stone", None);
    world.set_block(1, 0, 0, "minecraft:stone", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    // Two touching cubes have 2 * 6 - 2 = 10 visible faces = 20 triangles
    assert_eq!(mesh.face_count(), 10);
    assert_eq!(mesh.triangle_count(), 20);
    assert_eq!(mesh.vertex_count(), 12); // Welded: 12 vertices

    let unwelded_config = MesherConfig {
        weld_mode: mtk_voxel_storage::WeldMode::None,
        enable_greedy_meshing: false,
        ..Default::default()
    };
    let unwelded_mesh =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &unwelded_config);
    assert_eq!(unwelded_mesh.vertex_count(), 40);
}

#[test]
fn test_fluid_and_solid_meshing() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    world.set_block(0, 0, 0, "minecraft:stone", None);
    world.set_block(0, 1, 0, "minecraft:water", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    // The water block on top of stone should generate visible fluid faces,
    // and the bottom of water against solid stone should be occluded!
    assert!(mesh.face_count() > 0);
}

#[cfg(feature = "parallel")]
#[test]
fn test_parallel_batch_mesher() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 32, 16, 16);

    world.set_block(0, 0, 0, "minecraft:oak_planks", None);
    world.set_block(16, 0, 0, "minecraft:stone", None);

    let p0 = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let p1 = mtk_voxel::get_section_padded_array(&world, IVec3::new(1, 0, 0));

    let culler = FaceCuller::default();
    let config = MesherConfig {
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let results = SectionMesher::mesh_sections_parallel_with_source_and_progress(
        &[p0, p1],
        &culler,
        |_| ModelSource::None,
        &config,
        Some(2),
        None,
    )
    .expect("Parallel meshing should succeed");

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].0, IVec3::new(0, 0, 0));
    assert_eq!(results[1].0, IVec3::new(1, 0, 0));
    assert!(!results[0].1.is_empty());
    assert!(!results[1].1.is_empty());
}

#[test]
fn test_mesher_custom_attributes() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(0, 0, 0, "minecraft:stone", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    assert_eq!(mesh.face_count(), 6);

    let expected_attrs = [
        "mtk_source_textures",
        "mtk_source_texture_idx",
        "mtk_atlas_chunk_id",
        "mtk_uv_transform",
        "mtk_biome_tint_data",
        "mtk_biome_tint_color",
        "mtk_block_x",
        "mtk_block_y",
        "mtk_block_z",
    ];

    for attr_name in &expected_attrs {
        assert!(
            mesh.has_custom_attribute(attr_name),
            "Mesh should contain custom attribute: {}",
            attr_name
        );
    }

    let obsolete_attrs = [
        "mtk_material_slot",
        "mtk_atlas_texture_id",
        "mtk_uv_mode",
        "mtk_colormap_uv",
        "mtk_anim_total_frames",
    ];
    for attr_name in &obsolete_attrs {
        assert!(
            !mesh.has_custom_attribute(attr_name),
            "Mesh should NOT contain obsolete attribute: {}",
            attr_name
        );
    }

    // Regression gate: the mesher must never re-emit any attribute that the native
    // core declares retired (`mtk-core::attributes::RETIRED_MESH_ATTRIBUTES`).
    for retired in mtk_core::RETIRED_MESH_ATTRIBUTES {
        assert!(
            !mesh.has_custom_attribute(retired),
            "Mesher must never emit retired attribute: {}",
            retired
        );
    }
}
#[test]
fn test_alternate_blocks_variant_sampling() {
    use mtk_model::{BakedElement, BakedFace, BakedModel, BakedVariantGroup};
    use std::sync::Arc;

    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // Place 16 dirt blocks along a row
    for x in 0..16 {
        world.set_block(x, 0, 0, "minecraft:dirt", None);
    }

    // Create 4 distinct variants of a unit cube model, distinguished by texture
    let mut variants = Vec::new();
    for i in 0..4 {
        let mut faces_map = std::collections::HashMap::new();
        faces_map.insert(
            mtk_core::Direction::Up,
            BakedFace {
                direction: mtk_core::Direction::Up,
                cullface: Some(mtk_core::Direction::Up),
                texture: format!("minecraft:block/dirt_var_{}", i),
                vertices: [
                    glam::Vec3::new(0.0, 1.0, 0.0),
                    glam::Vec3::new(0.0, 1.0, 1.0),
                    glam::Vec3::new(1.0, 1.0, 1.0),
                    glam::Vec3::new(1.0, 1.0, 0.0),
                ],
                uvs: [
                    glam::Vec2::new(0.0, 0.0),
                    glam::Vec2::new(0.0, 1.0),
                    glam::Vec2::new(1.0, 1.0),
                    glam::Vec2::new(1.0, 0.0),
                ],
                ..Default::default()
            },
        );
        let mut m = BakedModel {
            block_state: "minecraft:dirt".to_string(),
            elements: vec![BakedElement {
                from_pos: [0.0, 0.0, 0.0],
                to_pos: [16.0, 16.0, 16.0],
                faces: faces_map,
            }],
            obj_faces: Vec::new(),
            faces: std::array::from_fn(|_| BakedFace::default()),
            is_cube: true,
            is_opaque: true,
            is_emissive: false,
            cull_meta: None,
            culled_faces: Default::default(),
            unculled_faces: Vec::new(),
            ..Default::default()
        };
        m.rebuild_face_buckets();
        variants.push(m);
    }

    let group = Arc::new(BakedVariantGroup::new(
        "minecraft:dirt".to_string(),
        variants,
        vec![1, 1, 1, 1],
    ));

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        origin_centered: false,
        weld_mode: mtk_voxel_storage::WeldMode::None,
        enable_alternate_blocks: true,
        ..Default::default()
    };

    let mesh =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::Variant(&group), &config);

    let sampled_textures: std::collections::HashSet<String> =
        common::face_texture_keys(&mesh).into_iter().collect();

    // Out of 16 blocks, multiple variants must have been sampled (not just 1 static variant!)
    assert!(
        sampled_textures.len() > 1,
        "Expected multiple variants to be sampled across 16 blocks, got {:?}",
        sampled_textures
    );

    // When enable_alternate_blocks is FALSE, only primary variant (dirt_var_0) must be sampled
    let disabled_config = MesherConfig {
        origin_centered: false,
        weld_mode: mtk_voxel_storage::WeldMode::None,
        enable_alternate_blocks: false,
        ..Default::default()
    };
    let mesh_disabled = SectionMesher::mesh_section(
        &padded,
        &culler,
        |_| ModelSource::Variant(&group),
        &disabled_config,
    );
    let disabled_textures: std::collections::HashSet<String> =
        common::face_texture_keys(&mesh_disabled)
            .into_iter()
            .collect();
    assert_eq!(disabled_textures.len(), 1);
    assert!(disabled_textures.contains("minecraft:block/dirt_var_0"));
}

#[test]
fn test_plant_position_offsets() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    // Place a flower at (3, 5, 7) and a vertical duplicate at (3, 6, 7)
    world.set_block(3, 5, 7, "minecraft:poppy", None);
    world.set_block(3, 6, 7, "minecraft:poppy", None);
    world.set_block(8, 5, 2, "minecraft:poppy", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();

    // 1. With plant offsets enabled
    let config_enabled = MesherConfig {
        origin_centered: false,
        weld_mode: mtk_voxel_storage::WeldMode::None,
        enable_random_offsets: true,
        ..Default::default()
    };
    let mesh_enabled =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config_enabled);

    // Poppy at (3, 5, 7) and (3, 6, 7):
    let offset_3_7 = mtk_core::get_block_offset(mtk_core::OffsetType::XZ, 3, 5, 7);
    assert!(offset_3_7.x.abs() > 0.001 || offset_3_7.z.abs() > 0.001);
    assert!(offset_3_7.x >= -0.25 && offset_3_7.x <= 0.25);
    assert!(offset_3_7.z >= -0.25 && offset_3_7.z <= 0.25);
    assert_eq!(offset_3_7.y, 0.0);

    // Check that vertices at (3, 5, 7) are shifted by offset_3_7
    let mut found_shifted = false;
    for pos in &mesh_enabled.positions {
        if (pos[1] - 5.0).abs() < 1.01 {
            let frac_x = pos[0] - 3.0;
            if (frac_x - (0.0 + offset_3_7.x)).abs() < 1e-4
                || (frac_x - (1.0 + offset_3_7.x)).abs() < 1e-4
            {
                found_shifted = true;
                break;
            }
        }
    }
    assert!(
        found_shifted,
        "Plant vertices should be shifted by offset_3_7"
    );

    // 2. With plant offsets disabled
    let config_disabled = MesherConfig {
        origin_centered: false,
        weld_mode: mtk_voxel_storage::WeldMode::None,
        enable_random_offsets: false,
        ..Default::default()
    };
    let mesh_disabled =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config_disabled);

    // All vertex fractional coordinates must be exact integers (0.0 or 1.0 relative to block pos)
    for pos in &mesh_disabled.positions {
        let fx = (pos[0] - pos[0].round()).abs();
        let fz = (pos[2] - pos[2].round()).abs();
        assert!(
            fx < 1e-4,
            "Expected integer X coordinates without offset, got {}",
            pos[0]
        );
        assert!(
            fz < 1e-4,
            "Expected integer Z coordinates without offset, got {}",
            pos[2]
        );
    }
}
