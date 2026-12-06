use crate::common;
use glam::IVec3;
use mtk_cull::FaceCuller;
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher};
use mtk_voxel_storage::{block_index, BlockEntityData, SectionStorage, VoxelStorage};

#[test]
fn test_cache_driven_animated_texture_routing_block_models() {
    use mtk_core::Direction;
    use mtk_model::{BakedFace, BakedModel};
    use mtk_texture::{AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation, SpriteKind};
    use std::sync::Arc;

    // 1. Construct AtlasAddressMap with static chunk (0) and animated chunk (1)
    let mut address_map = AtlasAddressMap::new();
    address_map.chunks.push(AtlasChunkMeta {
        chunk_id: 0,
        category: "blocks".to_string(),
        is_animated: false,
        category_chunk_index: 1,
        width: 1024,
        height: 1024,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        has_orm: false,
        has_aux: false,
        has_tint: false,
        pbr: None,
        textures: Vec::new(),
    });
    address_map.chunks.push(AtlasChunkMeta {
        chunk_id: 1,
        category: "blocks".to_string(),
        is_animated: true,
        category_chunk_index: 1,
        width: 1024,
        height: 4096,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        has_orm: false,
        has_aux: false,
        has_tint: false,
        pbr: None,
        textures: Vec::new(),
    });

    let anim_textures = [
        "minecraft:block/water_still",
        "minecraft:block/water_flow",
        "minecraft:block/kelp",
        "minecraft:block/nether_portal",
        "minecraft:block/magma",
        "minecraft:block/command_block_front",
        "minecraft:block/fire_0",
    ];

    for &tex in &anim_textures {
        let loc = mtk_resource::ResourceLocation::parse(tex).unwrap();
        // Insert static Frame 0 sprite into static map
        address_map.sprites.insert(
            loc.clone(),
            AtlasSpriteLocation {
                category: "blocks".to_string(),
                sprite_kind: SpriteKind::StaticAtlas,
                chunk_id: 0,
                texture_id: 10,
                is_animated: false,
                frame_0_uv_bounds: [0.0, 0.0, 0.1, 0.1],
                local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
                uv_bounds: [0.0, 0.0, 0.1, 0.1],
                frame_uv_step: [0.0, 0.0],
                pixel_rect: [0, 0, 16, 16],
                strip_pixel_rect: [0, 0, 16, 16],
                frame_size: [16, 16],
                frame_count: 1,
                animation: None,
                has_normal: false,
                has_specular: false,
                has_overlay: false,
                average_color: None,
                slot_index: None,
                ..Default::default()
            },
        );
        // Insert vertical strip sprite into animated cache
        address_map.anim_sprites.insert(
            loc.clone(),
            AtlasSpriteLocation {
                category: "blocks".to_string(),
                sprite_kind: SpriteKind::AnimatedAtlas,
                chunk_id: 1, // Animated Chunk ID
                texture_id: 20,
                is_animated: true,
                frame_0_uv_bounds: [0.0, 0.0, 0.1, 0.025],
                local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
                uv_bounds: [0.0, 0.0, 0.1, 0.1],
                frame_uv_step: [0.0, 0.025],
                pixel_rect: [0, 0, 16, 16],
                strip_pixel_rect: [0, 0, 16, 64],
                frame_size: [16, 16],
                frame_count: 4,
                animation: None,
                has_normal: false,
                has_specular: false,
                has_overlay: false,
                average_color: None,
                slot_index: None,
                ..Default::default()
            },
        );
    }

    // Static only sprite: stone
    let stone_loc = mtk_resource::ResourceLocation::parse("minecraft:block/stone").unwrap();
    address_map.sprites.insert(
        stone_loc.clone(),
        AtlasSpriteLocation {
            category: "blocks".to_string(),
            sprite_kind: SpriteKind::StaticAtlas,
            chunk_id: 0,
            texture_id: 30,
            is_animated: false,
            frame_0_uv_bounds: [0.2, 0.2, 0.3, 0.3],
            local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
            uv_bounds: [0.2, 0.2, 0.3, 0.3],
            frame_uv_step: [0.0, 0.0],
            pixel_rect: [32, 32, 16, 16],
            strip_pixel_rect: [32, 32, 16, 16],
            frame_size: [16, 16],
            frame_count: 1,
            animation: None,
            has_normal: false,
            has_specular: false,
            has_overlay: false,
            average_color: None,
            slot_index: None,
            ..Default::default()
        },
    );

    let atlas_arc = Arc::new(address_map);

    // 2. Build mock baked models with pre-baked static atlas_uvs
    let create_mock_model = |block_name: &str, tex_name: &str| -> Arc<BakedModel> {
        let mut model = BakedModel {
            block_state: block_name.to_string(),
            ..Default::default()
        };
        let face = BakedFace {
            direction: Direction::Up,
            texture: tex_name.to_string(),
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
            // Pre-baked static UVs (pointing to chunk 0 in cache)
            atlas_uvs: Some([
                glam::Vec2::new(0.0, 0.0),
                glam::Vec2::new(0.1, 0.0),
                glam::Vec2::new(0.1, 0.1),
                glam::Vec2::new(0.0, 0.1),
            ]),
            atlas_chunk_id: Some(0),
            atlas_texture_id: Some(10),
        };
        let mut faces_map = std::collections::HashMap::new();
        faces_map.insert(Direction::Up, face);
        model.elements = vec![mtk_model::BakedElement {
            from_pos: [0.0, 0.0, 0.0],
            to_pos: [16.0, 16.0, 16.0],
            faces: faces_map,
        }];
        model.rebuild_face_buckets();
        Arc::new(model)
    };

    let model_kelp = create_mock_model("minecraft:kelp", "minecraft:block/kelp");
    let model_portal =
        create_mock_model("minecraft:nether_portal", "minecraft:block/nether_portal");
    let model_magma = create_mock_model("minecraft:magma_block", "block/magma");
    let model_cmd = create_mock_model(
        "minecraft:command_block",
        "minecraft:block/command_block_front",
    );
    let model_fire = create_mock_model("minecraft:fire", "minecraft:block/fire_0");
    let model_stone = create_mock_model("minecraft:stone", "minecraft:block/stone");

    // 3. Populate VoxelStorage
    let mut storage = VoxelStorage::new();
    storage.set_bounds(0, 0, 0, 16, 16, 16);
    storage.set_block(1, 1, 1, "minecraft:kelp", None);
    storage.set_block(2, 1, 1, "minecraft:nether_portal", None);
    storage.set_block(3, 1, 1, "minecraft:magma_block", None);
    storage.set_block(4, 1, 1, "minecraft:command_block", None);
    storage.set_block(5, 1, 1, "minecraft:fire", None);
    storage.set_block(6, 1, 1, "minecraft:stone", None);

    let padded = mtk_voxel::get_section_padded_array(&storage, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();

    let model_resolver = |state: &str| -> ModelSource<'_> {
        if state.contains("kelp") {
            ModelSource::from(Some(model_kelp.clone()))
        } else if state.contains("nether_portal") {
            ModelSource::from(Some(model_portal.clone()))
        } else if state.contains("magma") {
            ModelSource::from(Some(model_magma.clone()))
        } else if state.contains("command_block") {
            ModelSource::from(Some(model_cmd.clone()))
        } else if state.contains("fire") {
            ModelSource::from(Some(model_fire.clone()))
        } else if state.contains("stone") {
            ModelSource::from(Some(model_stone.clone()))
        } else {
            ModelSource::None
        }
    };

    // --- TEST CASE A: enable_animated_textures = true ---
    let config_anim = MesherConfig {
        atlas_address_map: Some(atlas_arc.clone()),
        enable_animated_textures: true,
        ..Default::default()
    };
    let mesh_anim = SectionMesher::mesh_section(&padded, &culler, model_resolver, &config_anim);

    // Extract chunk_id for each emitted face from mesh_anim.custom_attributes
    let face_chunk_attr = mesh_anim
        .custom_attributes
        .get("mtk_atlas_chunk_id")
        .expect("mtk_atlas_chunk_id attr must exist");
    let chunk_ids = match &face_chunk_attr.data {
        mtk_core::AttributeData::Int32(ids) => ids,
        _ => panic!("Expected Int32 attribute data"),
    };

    let tex_keys = common::face_texture_keys(&mesh_anim);

    assert_eq!(chunk_ids.len(), tex_keys.len());
    assert!(!chunk_ids.is_empty(), "Faces should be emitted");

    for (tex, &cid) in tex_keys.iter().zip(chunk_ids.iter()) {
        if anim_textures
            .iter()
            .any(|&a| tex == a || tex.ends_with(a) || a.ends_with(tex.as_str()))
        {
            assert_eq!(cid, 1, "Texture {} must route to animated chunk 1", tex);
        } else if tex.contains("stone") {
            assert_eq!(cid, 0, "Stone texture {} must route to static chunk 0", tex);
        }
    }

    // --- TEST CASE B: enable_animated_textures = false (Manual Gate) ---
    let config_static = MesherConfig {
        atlas_address_map: Some(atlas_arc.clone()),
        enable_animated_textures: false,
        ..Default::default()
    };
    let mesh_static = SectionMesher::mesh_section(&padded, &culler, model_resolver, &config_static);
    let static_chunk_attr = mesh_static
        .custom_attributes
        .get("mtk_atlas_chunk_id")
        .expect("mtk_atlas_chunk_id attr must exist");
    let static_chunk_ids = match &static_chunk_attr.data {
        mtk_core::AttributeData::Int32(ids) => ids,
        _ => panic!("Expected Int32 attribute data"),
    };

    for (idx, &cid) in static_chunk_ids.iter().enumerate() {
        assert_eq!(
            cid, 0,
            "Face index {} must fallback to static chunk 0 when enable_animated_textures is false",
            idx
        );
    }
}
#[test]
fn test_decorated_pot_block_entity_meshing() {
    let mut sec = SectionStorage::new(IVec3::new(0, 0, 0));
    let local_idx = block_index(2, 2, 2) as u16;

    // Register decorated pot in palette
    let pal_idx = sec.palette.len() as u16;
    sec.palette
        .push("minecraft:decorated_pot[facing=north]".to_string());
    sec.voxels[local_idx as usize] = pal_idx;
    sec.non_air_count = 1;

    // Attach BlockEntityData
    let pot_entity = BlockEntityData::DecoratedPot {
        sherds: [
            Some("minecraft:angler_pottery_sherd".to_string()),
            None,
            Some("miner".to_string()),
            Some("blade_pottery_sherd".to_string()),
        ],
    };
    sec.set_block_entity(local_idx, Some(pot_entity));

    let padded = mtk_voxel::build_section_padded_array(&sec, |_, _, _| "minecraft:air");
    assert!(padded.block_entities.contains_key(&local_idx));

    let culler = FaceCuller::default();
    let config = MesherConfig::default();

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    assert!(
        mesh.face_count() >= 16,
        "Decorated pot must have all faces emitted (got {})",
        mesh.face_count()
    );

    // Verify positions are centered around (2, 2, 2)
    for pos in &mesh.positions {
        assert!(pos[0] >= 2.0 && pos[0] <= 3.0);
        assert!(pos[1] >= 2.0 && pos[1] <= 3.3); // Rim goes slightly above Y=3.0 (up to 20/16 = 1.25)
        assert!(pos[2] >= 2.0 && pos[2] <= 3.0);
    }
}

#[test]
fn test_generic_block_entity_meshing_skull_and_pot() {
    let mut sec = SectionStorage::new(IVec3::new(0, 0, 0));

    // 1. Decorated Pot at (2, 2, 2)
    let pot_idx = block_index(2, 2, 2) as u16;
    let pot_pal = sec.palette.len() as u16;
    sec.palette
        .push("minecraft:decorated_pot[facing=north]".to_string());
    sec.voxels[pot_idx as usize] = pot_pal;

    let pot_entity = BlockEntityData::new_decorated_pot([
        Some("minecraft:angler_pottery_sherd"),
        None,
        Some("miner"),
        Some("blade"),
    ]);
    sec.set_block_entity(pot_idx, Some(pot_entity));

    // 2. Player Skull at (5, 5, 5)
    let skull_idx = block_index(5, 5, 5) as u16;
    let skull_pal = sec.palette.len() as u16;
    sec.palette
        .push("minecraft:player_head[rotation=4]".to_string());
    sec.voxels[skull_idx as usize] = skull_pal;

    let skull_entity = mtk_model::BlockEntityData::new_skull(
        mtk_model::skull::SkullKind::Player,
        Some(4),
        Some(mtk_model::skull::PlayerProfileData::new(
            Some("Steve".to_string()),
            None,
            Some("http://textures.minecraft.net/texture/cust123".to_string()),
            None,
        )),
    );
    sec.set_block_entity(skull_idx, Some(skull_entity));

    sec.non_air_count = 2;

    let padded = mtk_voxel::build_section_padded_array(&sec, |_, _, _| "minecraft:air");
    assert_eq!(padded.block_entities.len(), 2);

    let culler = FaceCuller::default();
    let config = MesherConfig::default();

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    // Ensure both block entities emitted mesh faces
    assert!(
        mesh.face_count() >= 22,
        "Section must contain faces from both pot and skull (got {})",
        mesh.face_count()
    );
    assert_eq!(mesh.face_materials.len(), mesh.face_count());
}

#[test]
fn test_non_player_skull_textures_not_clobbered() {
    let mut baker = mtk_model::ModelBaker::new();

    // 1. Zombie head without block entity profile (typical modern 1.13+ save where NBT lacks SkullType)
    let dummy_be = mtk_model::BlockEntityData::new_skull(
        mtk_model::skull::SkullKind::Skeleton, // Default fallback from NBT without SkullType
        None,
        None,
    );
    let zombie_model = baker
        .bake_blockstate_with_entity("minecraft:zombie_head", Some(&dummy_be), None, |_| None)
        .expect("Zombie head baking must succeed");

    let tex_names: Vec<String> = zombie_model
        .unculled_faces
        .iter()
        .map(|f| f.texture.clone())
        .collect();
    assert!(
        tex_names.iter().any(|t| t.contains("zombie")),
        "Zombie head faces must use zombie texture, got: {:?}",
        tex_names
    );
    assert!(
        !tex_names.iter().any(|t| t.contains("skeleton/skeleton")),
        "Zombie head faces must NOT be clobbered by skeleton texture"
    );

    // 2. Creeper head without profile
    let creeper_model = baker
        .bake_blockstate_with_entity("minecraft:creeper_head", Some(&dummy_be), None, |_| None)
        .expect("Creeper head baking must succeed");
    let creeper_tex: Vec<String> = creeper_model
        .unculled_faces
        .iter()
        .map(|f| f.texture.clone())
        .collect();
    assert!(
        creeper_tex.iter().any(|t| t.contains("creeper")),
        "Creeper head faces must use creeper texture, got: {:?}",
        creeper_tex
    );

    // 3. Pre-1.20.5 ground skull rotation from block entity (Rot = 4 => 270 deg)
    let rot_be =
        mtk_model::BlockEntityData::new_skull(mtk_model::skull::SkullKind::Skeleton, Some(4), None);
    let rot_model = baker
        .bake_blockstate_with_entity("minecraft:skeleton_skull", Some(&rot_be), None, |_| None)
        .expect("Skeleton skull baking must succeed");
    assert!(!rot_model.unculled_faces.is_empty());
}
