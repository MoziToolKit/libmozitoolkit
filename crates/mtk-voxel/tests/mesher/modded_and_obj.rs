use mtk_cull::FaceCuller;
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher};
use mtk_voxel_storage::{block_index, SectionStorage};

#[test]
fn test_spawner_does_not_cull_underlying_block_face() {
    let mut sec = SectionStorage::new(glam::IVec3::new(0, 0, 0));
    let pal_stone = sec.palette.len() as u16;
    sec.palette.push("minecraft:cobblestone".to_string());
    sec.voxels[block_index(1, 1, 1)] = pal_stone;

    let pal_spawner = sec.palette.len() as u16;
    sec.palette.push("minecraft:spawner".to_string());
    sec.voxels[block_index(1, 2, 1)] = pal_spawner;
    sec.non_air_count = 2;

    let padded = mtk_voxel::build_section_padded_array(&sec, |_, _, _| "minecraft:air");
    let culler = FaceCuller::default();
    let config = MesherConfig::default();

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    // Cobblestone at (1, 1, 1) has Up neighbor spawner at (1, 2, 1).
    // Because spawner is non-occluding / non-opaque, cobblestone's Up face must NOT be culled!
    let has_up_face_at_y2 = (0..mesh.quad_count()).any(|q| {
        let q_indices = &mesh.indices[q * 4..q * 4 + 4];
        q_indices.iter().all(|&idx| {
            let pos = mesh.positions[idx as usize];
            (pos[1] - 2.0).abs() < 1e-4
                && pos[0] >= 1.0
                && pos[0] <= 2.0
                && pos[2] >= 1.0
                && pos[2] <= 2.0
        })
    });
    assert!(
        has_up_face_at_y2,
        "Cobblestone top face under spawner must NOT be culled (no hollow void underneath spawner)!"
    );
}

#[test]
fn test_mesher_mixed_vanilla_quad_and_obj_triangle_section() {
    use mtk_core::attribute_constants::*;
    use mtk_core::Direction;
    use mtk_model::{BakedModel, BakedObjFace};
    use std::sync::Arc;

    let mut tri_obj_model = BakedModel {
        block_state: "testmod:tri_widget".to_string(),
        is_cube: false,
        is_opaque: false,
        obj_faces: vec![BakedObjFace {
            direction: Direction::South,
            texture: "testmod:block/widget".to_string(),
            tint_index: -1,
            vertices: vec![
                glam::Vec3::new(0.1, 0.1, 0.5),
                glam::Vec3::new(0.9, 0.1, 0.5),
                glam::Vec3::new(0.5, 0.9, 0.5),
            ],
            uvs: vec![
                glam::Vec2::new(0.0, 1.0),
                glam::Vec2::new(1.0, 1.0),
                glam::Vec2::new(0.5, 0.0),
            ],
            normal: glam::Vec3::Z,
            atlas_uvs: None,
            atlas_chunk_id: None,
            atlas_texture_id: None,
        }],
        ..Default::default()
    };
    tri_obj_model.rebuild_face_buckets();

    let mut quad_obj_model = BakedModel {
        block_state: "testmod:quad_widget".to_string(),
        is_cube: false,
        is_opaque: false,
        obj_faces: vec![BakedObjFace {
            direction: Direction::Up,
            texture: "testmod:block/plate".to_string(),
            tint_index: -1,
            vertices: vec![
                glam::Vec3::new(0.0, 0.5, 0.0),
                glam::Vec3::new(0.0, 0.5, 1.0),
                glam::Vec3::new(1.0, 0.5, 1.0),
                glam::Vec3::new(1.0, 0.5, 0.0),
            ],
            uvs: vec![
                glam::Vec2::new(0.0, 0.0),
                glam::Vec2::new(0.0, 1.0),
                glam::Vec2::new(1.0, 1.0),
                glam::Vec2::new(1.0, 0.0),
            ],
            normal: glam::Vec3::Y,
            atlas_uvs: None,
            atlas_chunk_id: None,
            atlas_texture_id: None,
        }],
        ..Default::default()
    };
    quad_obj_model.rebuild_face_buckets();

    let tri_arc = Arc::new(tri_obj_model);
    let quad_arc = Arc::new(quad_obj_model);

    let mut sec = SectionStorage::new(glam::IVec3::ZERO);
    let pal_stone = sec.palette.len() as u16;
    sec.palette.push("minecraft:stone".to_string());
    let pal_tri = sec.palette.len() as u16;
    sec.palette.push("testmod:tri_widget".to_string());
    let pal_quad = sec.palette.len() as u16;
    sec.palette.push("testmod:quad_widget".to_string());

    sec.voxels[block_index(1, 1, 1)] = pal_stone;
    sec.voxels[block_index(3, 1, 1)] = pal_tri;
    sec.voxels[block_index(5, 1, 1)] = pal_quad;
    sec.non_air_count = 3;

    let padded = mtk_voxel::build_section_padded_array(&sec, |_, _, _| "minecraft:air");
    let culler = FaceCuller::default();
    let config = MesherConfig {
        weld_mode: mtk_voxel_storage::WeldMode::None,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |state| match state {
            "testmod:tri_widget" => ModelSource::from(Some(tri_arc.clone())),
            "testmod:quad_widget" => ModelSource::from(Some(quad_arc.clone())),
            _ => ModelSource::None,
        },
        &config,
    );

    // Stone (6 quads = 12 tris) + quad_obj (1 quad = 2 tris) + tri_obj (1 tri) = 15 triangles
    assert!(!mesh.is_quad_topology());
    assert!(mesh.quad_indices.is_none());
    assert_eq!(mesh.triangle_count(), 15);
    assert_eq!(mesh.face_materials.len(), 15);
    assert_eq!(mesh.face_tint_indices.len(), 15);
    assert_eq!(mesh.uvs.len(), 45);
    assert_eq!(mesh.colors.as_ref().unwrap().len(), 45);
    assert_eq!(
        mesh.get_custom_attribute(ATTR_SOURCE_TEXTURE_IDX)
            .unwrap()
            .len(),
        15
    );
    assert_eq!(mesh.get_custom_attribute(ATTR_AO).unwrap().len(), 45);
    assert_eq!(
        mesh.get_custom_attribute(ATTR_BIOME_TINT_COLOR)
            .unwrap()
            .len(),
        45
    );
    if let mtk_core::AttributeData::String(ref pal) = mesh
        .get_custom_attribute(ATTR_SOURCE_TEXTURE_PALETTE)
        .unwrap()
        .data
    {
        assert!(pal.iter().any(|s| s == "testmod:block/widget"));
        assert!(pal.iter().any(|s| s == "testmod:block/plate"));
        assert!(pal.iter().any(|s| s == "minecraft:block/stone"));
    } else {
        panic!("expected String palette");
    }
}

#[test]
fn test_waterlogged_modded_obj_block_emits_all_six_fluid_faces_and_does_not_cull_adjacent_water() {
    use mtk_model::{BakedModel, BakedObjFace};
    use std::sync::Arc;

    let make_track_model = |state: &str| {
        let mut model = BakedModel {
            block_state: state.to_string(),
            obj_faces: vec![BakedObjFace {
                direction: mtk_core::Direction::Up,
                texture: "testmod:block/track".to_string(),
                tint_index: -1,
                vertices: vec![
                    glam::Vec3::new(0.1, 0.1, 0.1),
                    glam::Vec3::new(0.1, 0.1, 0.9),
                    glam::Vec3::new(0.9, 0.1, 0.9),
                ],
                uvs: vec![
                    glam::Vec2::new(0.0, 0.0),
                    glam::Vec2::new(0.0, 1.0),
                    glam::Vec2::new(1.0, 1.0),
                ],
                normal: glam::Vec3::Y,
                atlas_uvs: None,
                atlas_chunk_id: None,
                atlas_texture_id: None,
            }],
            is_cube: false,
            is_opaque: false,
            ..Default::default()
        };
        model.rebuild_face_buckets();
        Arc::new(model)
    };

    let culler = FaceCuller::default();
    let config = MesherConfig {
        weld_mode: mtk_voxel_storage::WeldMode::None,
        ..Default::default()
    };

    // Case A: isolated waterlogged modded OBJ track in open air must emit all 6 fluid faces
    // (12 triangles) + 1 OBJ track triangle = 13 triangles (not just 2 top-face triangles).
    let wet_track = make_track_model("testmod:track[waterlogged=true]");
    let mut sec_wet = SectionStorage::new(glam::IVec3::ZERO);
    let pal_wet = sec_wet.palette.len() as u16;
    sec_wet
        .palette
        .push("testmod:track[waterlogged=true]".to_string());
    sec_wet.voxels[block_index(4, 4, 4)] = pal_wet;
    sec_wet.non_air_count = 1;
    let padded_wet = mtk_voxel::build_section_padded_array(&sec_wet, |_, _, _| "minecraft:air");
    let mesh_wet = SectionMesher::mesh_section(
        &padded_wet,
        &culler,
        |st| {
            if st == "testmod:track[waterlogged=true]" {
                ModelSource::from(Some(wet_track.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );
    assert_eq!(mesh_wet.triangle_count(), 13);

    // Case B: water next to a dry modded OBJ track must NOT have its touching side culled.
    let dry_track = make_track_model("testmod:track[waterlogged=false]");
    let mut sec_adj = SectionStorage::new(glam::IVec3::ZERO);
    let pal_water = sec_adj.palette.len() as u16;
    sec_adj.palette.push("minecraft:water[level=0]".to_string());
    let pal_dry = sec_adj.palette.len() as u16;
    sec_adj
        .palette
        .push("testmod:track[waterlogged=false]".to_string());
    sec_adj.voxels[block_index(4, 4, 4)] = pal_water;
    sec_adj.voxels[block_index(5, 4, 4)] = pal_dry;
    sec_adj.non_air_count = 2;
    let padded_adj = mtk_voxel::build_section_padded_array(&sec_adj, |_, _, _| "minecraft:air");
    let mesh_adj = SectionMesher::mesh_section(
        &padded_adj,
        &culler,
        |st| {
            if st == "testmod:track[waterlogged=false]" {
                ModelSource::from(Some(dry_track.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );
    // 6 water faces (12 triangles) + 1 OBJ track triangle = 13 triangles.
    assert_eq!(mesh_adj.triangle_count(), 13);
}

#[test]
fn test_empty_placeholder_entity_block_does_not_cull_adjacent_solid_block() {
    use mtk_model::{BlockModelJson, BlockStateDefinition, ModelBaker};

    let bs_def: BlockStateDefinition =
        serde_json::from_str(r#"{ "variants": { "": { "model": "testmod:block/blank" } } }"#)
            .unwrap();
    let blank_model: BlockModelJson = serde_json::from_str(
        r#"{ "parent": "minecraft:block/block", "textures": { "particle": "testmod:block/pt" } }"#,
    )
    .unwrap();
    let parent_block: BlockModelJson = serde_json::from_str(r#"{ "gui_light": "side" }"#).unwrap();

    let mut baker = ModelBaker::new();
    let empty_baked = std::sync::Arc::new(
        baker
            .bake_blockstate("testmod:entity_placeholder", Some(&bs_def), |id| match id {
                "testmod:block/blank" => Some(blank_model.clone()),
                "minecraft:block/block" | "block/block" => Some(parent_block.clone()),
                _ => None,
            })
            .unwrap(),
    );

    let mut section = SectionStorage::new(glam::IVec3::ZERO);
    let pal_stone = section.palette.len() as u16;
    section.palette.push("minecraft:stone".to_string());
    let pal_placeholder = section.palette.len() as u16;
    section
        .palette
        .push("testmod:entity_placeholder".to_string());
    section.voxels[block_index(4, 4, 4)] = pal_stone;
    section.voxels[block_index(5, 4, 4)] = pal_placeholder;
    section.non_air_count = 2;

    let padded = mtk_voxel::build_section_padded_array(&section, |_, _, _| "minecraft:air");
    let culler = FaceCuller::default();
    let config = MesherConfig {
        weld_mode: mtk_voxel_storage::WeldMode::None,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |st| {
            if st == "testmod:entity_placeholder" {
                ModelSource::from(Some(empty_baked.clone()))
            } else {
                ModelSource::None
            }
        },
        &config,
    );

    // Stone must retain all 6 faces (12 triangles) instead of having its +X face culled
    // by the empty placeholder entity block.
    assert_eq!(mesh.triangle_count(), 12);
}
