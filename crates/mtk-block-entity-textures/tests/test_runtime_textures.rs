//! Runtime texture integration: the provider (not `mtk-voxel`) owns the atlas, so the
//! skull/banner assertions live next to the implementation.

use std::collections::HashSet;

use glam::IVec3;
use mtk_block_entity_textures::BlockEntityTextures;
use mtk_voxel::{MesherConfig, TextureResolveMode, VoxelWorld};
use mtk_voxel_storage::block_index;

/// Unique `(chunk_id, slot)` pairs currently allocated (pinned banner slots included).
fn allocated_slot_count(world: &VoxelWorld) -> usize {
    world
        .dynamic_entity_slots()
        .into_values()
        .collect::<HashSet<_>>()
        .len()
}

#[test]
fn test_player_skull_dynamic_atlas_meshing_and_uv_remapping() {
    let textures = BlockEntityTextures::default();
    let mut world = VoxelWorld::new(None, None, None);

    let hash = "5813943ca53225ee0ee814321cba1e420ea21f7c55f2998f9306cfad6655f69e";
    let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([128, 64, 32, 255]));
    let mut png_buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png_buf, image::ImageFormat::Png)
        .expect("PNG encoding should succeed");
    let png_bytes = png_buf.into_inner();

    textures.register_memory_skin(hash, png_bytes);
    world.set_block_entity_textures(Some(Box::new(textures)));

    let skull_entity = mtk_model::BlockEntityData::new_skull(
        mtk_model::skull::SkullKind::Player,
        Some(0),
        Some(mtk_model::skull::PlayerProfileData::new(
            Some("Steve".to_string()),
            Some("00000000-0000-0000-0000-000000000000".to_string()),
            Some(format!("http://textures.minecraft.net/texture/{}", hash)),
            None,
        )),
    );

    world.set_block(2, 2, 2, "minecraft:player_head[rotation=0]", None);
    let sec_coord = IVec3::new(0, 0, 0);
    let sec = world.storage.sections.get_mut(&sec_coord).unwrap();
    let local_idx = block_index(2, 2, 2) as u16;
    sec.set_block_entity(local_idx, Some(skull_entity));

    let mesh = world.rebuild_all().expect("Rebuild should succeed").clone();
    assert!(mesh.face_count() > 0);

    // Verify dynamic skin atlas allocated slot and blitted pixels
    // 16 pinned slots for vanilla banners + 1 player skull
    assert_eq!(allocated_slot_count(&world), 17);
    let atlas_rgba = world
        .dynamic_entity_atlas_rgba()
        .expect("Atlas RGBA must exist");
    assert_eq!(atlas_rgba.len(), 1024 * 1024 * 4);

    // Verify skull face material slot is 0xFFF0
    assert!(
        mesh.face_materials
            .contains(&mtk_texture::DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID),
        "Mesh must contain dynamic entity material slot 0xFFF0"
    );

    // Verify skull UVs are remapped into allocated slot bounds (slot 16)
    let dynamic_slot = mtk_texture::DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID;
    let (_, slot_idx) = *world.dynamic_entity_slots().get(hash).expect("Skull slot");
    assert_eq!(slot_idx, 16);
    let expected = mtk_texture::DynamicAtlasChunk::slot_info(slot_idx).uv_bounds;

    let mut dynamic_face_found = false;
    for (f_idx, &mat) in mesh.face_materials.iter().enumerate() {
        if mat == dynamic_slot {
            dynamic_face_found = true;
            for tri in 0..2 {
                let v_start = (f_idx * 2 + tri) * 3;
                for i in 0..3 {
                    let idx = mesh.indices[v_start + i] as usize;
                    let uv = mesh.uvs[idx];
                    assert!(
                        uv[0] >= expected[0] - 1e-4 && uv[0] <= expected[2] + 1e-4,
                        "U must be within slot {} bounds (got {})",
                        slot_idx,
                        uv[0]
                    );
                    assert!(
                        uv[1] >= expected[1] - 1e-4 && uv[1] <= expected[3] + 1e-4,
                        "V must be within slot {} bounds (got {})",
                        slot_idx,
                        uv[1]
                    );
                }
            }
        }
    }
    assert!(dynamic_face_found, "Must have checked dynamic face UVs");
}

#[test]
fn test_banner_dynamic_atlas_meshing_and_baking() {
    let textures = BlockEntityTextures::default();
    let mut world = VoxelWorld::new(None, None, None);
    world.set_block_entity_textures(Some(Box::new(textures)));

    // Place standing red banner (plain, no patterns)
    world.set_block(2, 2, 2, "minecraft:red_banner[rotation=0]", None);

    // Place wall banner with patterns
    let banner_entity = mtk_model::BlockEntityData::new_banner(
        "white",
        vec![("stripe_top", "blue"), ("flower", "red")],
    );
    world.set_block(2, 2, 3, "minecraft:white_wall_banner[facing=north]", None);
    let sec_coord = IVec3::new(0, 0, 0);
    let sec = world.storage.sections.get_mut(&sec_coord).unwrap();
    let local_idx = block_index(2, 2, 3) as u16;
    sec.set_block_entity(local_idx, Some(banner_entity.clone()));

    let mesh = world.rebuild_all().expect("Rebuild should succeed").clone();
    assert!(mesh.face_count() > 0);

    // 16 pinned slots for vanilla banners + 1 custom patterned banner = 17
    assert_eq!(allocated_slot_count(&world), 17);

    // Red banner slot is 14
    let red_slot = 14;
    let expected_red = mtk_texture::DynamicAtlasChunk::slot_info(red_slot).uv_bounds;

    // Patterned banner slot is 16
    let pat_key = "minecraft:banner/white+stripe_top#blue+flower#red";
    let (cid, pat_slot) = *world
        .dynamic_entity_slots()
        .get(pat_key)
        .expect("Patterned banner slot");
    assert_eq!(cid, 0xFFF0);
    assert_eq!(pat_slot, 16);
    let expected_pat = mtk_texture::DynamicAtlasChunk::slot_info(pat_slot).uv_bounds;

    let dynamic_chunk_id = mtk_texture::DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID;
    let mut red_cloth_found = false;
    let mut pat_cloth_found = false;

    for f_idx in 0..mesh.face_count() {
        let mat = mesh.face_materials[f_idx];
        if mat == dynamic_chunk_id {
            let mut is_red = true;
            let mut is_pat = true;
            for i in 0..4 {
                let uv = mesh.uvs[f_idx * 4 + i];
                if uv[0] < expected_red[0] - 1e-4
                    || uv[0] > expected_red[2] + 1e-4
                    || uv[1] < expected_red[1] - 1e-4
                    || uv[1] > expected_red[3] + 1e-4
                {
                    is_red = false;
                }
                if uv[0] < expected_pat[0] - 1e-4
                    || uv[0] > expected_pat[2] + 1e-4
                    || uv[1] < expected_pat[1] - 1e-4
                    || uv[1] > expected_pat[3] + 1e-4
                {
                    is_pat = false;
                }
            }
            if is_red {
                red_cloth_found = true;
            }
            if is_pat {
                pat_cloth_found = true;
            }
        }
    }

    assert!(
        red_cloth_found,
        "Must have found red banner cloth in dynamic slot 14"
    );
    assert!(
        pat_cloth_found,
        "Must have found patterned banner cloth in dynamic slot 16"
    );
}

#[test]
fn test_plain_banner_without_block_entity_meshing() {
    let mut addr_map = mtk_texture::AtlasAddressMap::new();
    let banner_base_id =
        mtk_resource::ResourceLocation::parse("minecraft:entity/banner/banner_base").unwrap();
    let banner_base_loc = mtk_texture::AtlasSpriteLocation {
        chunk_id: 0,
        category: "banner_patterns".to_string(),
        is_animated: false,
        sprite_kind: mtk_texture::SpriteKind::StaticAtlas,
        texture_id: 0,
        uv_bounds: [0.0, 0.0, 0.5, 0.5],
        frame_0_uv_bounds: [0.0, 0.0, 0.5, 0.5],
        local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
        frame_uv_step: [0.0, 0.0],
        pixel_rect: [0, 0, 64, 64],
        strip_pixel_rect: [0, 0, 64, 64],
        frame_size: [64, 64],
        frame_count: 1,
        animation: None,
        has_normal: false,
        has_specular: false,
        has_overlay: false,
        average_color: None,
        slot_index: None,
        ..Default::default()
    };
    addr_map.sprites.insert(banner_base_id, banner_base_loc);

    let config = MesherConfig {
        atlas_address_map: Some(std::sync::Arc::new(addr_map)),
        ..Default::default()
    };
    let mut world = VoxelWorld::new(Some(config), None, None);
    world.set_block_entity_textures(Some(Box::new(BlockEntityTextures::default())));

    // The provider owns the 16 pinned vanilla banner slots; the first prepare publishes them
    // into the world's atlas map even though no *new* sprite was added.
    world.prepare_block_entity_textures(None, TextureResolveMode::Cached, None);
    let map = world.config.atlas_address_map.as_ref().unwrap();
    assert!(map.lookup_str("minecraft:banner/red").is_some());
    assert!(map.lookup_str("minecraft:banner/blue").is_some());

    // Place a plain red banner and blue wall banner WITHOUT any block entities
    world.set_block(1, 1, 1, "minecraft:red_banner[rotation=4]", None);
    world.set_block(3, 1, 3, "minecraft:blue_wall_banner[facing=north]", None);

    let mesh = world.rebuild_all().expect("Rebuild should succeed").clone();
    assert!(mesh.face_count() > 0);

    let dynamic_chunk_id = mtk_texture::DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID;
    let mut red_cloth_found = false;
    let mut blue_cloth_found = false;
    let expected_red = mtk_texture::DynamicAtlasChunk::slot_info(14).uv_bounds;
    let expected_blue = mtk_texture::DynamicAtlasChunk::slot_info(11).uv_bounds;

    for f_idx in 0..mesh.face_count() {
        let mat = mesh.face_materials[f_idx];
        if mat == dynamic_chunk_id {
            let mut is_red = true;
            let mut is_blue = true;
            for i in 0..4 {
                let uv = mesh.uvs[f_idx * 4 + i];
                if uv[0] < expected_red[0] - 1e-4
                    || uv[0] > expected_red[2] + 1e-4
                    || uv[1] < expected_red[1] - 1e-4
                    || uv[1] > expected_red[3] + 1e-4
                {
                    is_red = false;
                }
                if uv[0] < expected_blue[0] - 1e-4
                    || uv[0] > expected_blue[2] + 1e-4
                    || uv[1] < expected_blue[1] - 1e-4
                    || uv[1] > expected_blue[3] + 1e-4
                {
                    is_blue = false;
                }
            }
            if is_red {
                red_cloth_found = true;
            }
            if is_blue {
                blue_cloth_found = true;
            }
        }
    }

    assert!(
        red_cloth_found,
        "Plain standing red banner cloth must map to slot 14 on dynamic atlas"
    );
    assert!(
        blue_cloth_found,
        "Plain wall blue banner cloth must map to slot 11 on dynamic atlas"
    );
}

#[test]
fn test_allow_network_preserved_across_set_skin_cache_dir() {
    let temp_dir =
        std::env::temp_dir().join(format!("mtk_test_runtime_offline_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    let mut textures = BlockEntityTextures::default();
    textures.set_allow_network(false);
    textures.set_skin_cache_dir(Some(temp_dir.clone()));

    let mut world = VoxelWorld::new(None, None, None);
    world.set_block_entity_textures(Some(Box::new(textures)));

    let uncached_entity = mtk_model::BlockEntityData::new_skull(
        mtk_model::skull::SkullKind::Player,
        Some(0),
        Some(mtk_model::skull::PlayerProfileData::new(
            Some("OfflineTest".to_string()),
            Some("00000000-0000-0000-0000-000000000000".to_string()),
            Some("http://127.0.0.1:59996/offline_test.png".to_string()),
            None,
        )),
    );
    world.set_block(1, 1, 1, "minecraft:player_head[rotation=0]", None);
    let sec_coord = IVec3::new(0, 0, 0);
    let sec = world.storage.sections.get_mut(&sec_coord).unwrap();
    sec.set_block_entity(block_index(1, 1, 1) as u16, Some(uncached_entity));

    // Blocking resolution must not allocate or fetch the uncached skull when allow_network=false.
    let added = world.ensure_dynamic_entities_resolved_sync();
    let _ = added;
    assert_eq!(allocated_slot_count(&world), 16);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_dynamic_atlas_survives_set_config_and_hot_reload_assets() {
    let textures = BlockEntityTextures::default();
    let hash = "5813943ca53225ee0ee814321cba1e420ea21f7c55f2998f9306cfad6655f69e";
    let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([64, 128, 255, 255]));
    let mut png_buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png_buf, image::ImageFormat::Png)
        .expect("PNG encoding should succeed");
    textures.register_memory_skin(hash, png_buf.into_inner());

    let mut base_map = mtk_texture::AtlasAddressMap::new();
    let banner_base_id =
        mtk_resource::ResourceLocation::parse("minecraft:entity/banner/banner_base").unwrap();
    base_map.sprites.insert(
        banner_base_id,
        mtk_texture::AtlasSpriteLocation {
            chunk_id: 0,
            category: "banner_patterns".to_string(),
            is_animated: false,
            sprite_kind: mtk_texture::SpriteKind::StaticAtlas,
            texture_id: 0,
            uv_bounds: [0.0, 0.0, 0.5, 0.5],
            frame_0_uv_bounds: [0.0, 0.0, 0.5, 0.5],
            local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
            frame_uv_step: [0.0, 0.0],
            pixel_rect: [0, 0, 64, 64],
            strip_pixel_rect: [0, 0, 64, 64],
            frame_size: [64, 64],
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

    let initial_map = std::sync::Arc::new(base_map.clone());
    let config = MesherConfig {
        atlas_address_map: Some(initial_map),
        ..Default::default()
    };
    let mut world = VoxelWorld::new(Some(config), None, None);
    world.set_block_entity_textures(Some(Box::new(textures)));

    world.set_block(1, 1, 1, "minecraft:white_banner[rotation=0]", None);
    let skull_entity = mtk_model::BlockEntityData::new_skull(
        mtk_model::skull::SkullKind::Player,
        Some(0),
        Some(mtk_model::skull::PlayerProfileData::new(
            Some("Steve".to_string()),
            Some("00000000-0000-0000-0000-000000000000".to_string()),
            Some(format!("http://textures.minecraft.net/texture/{}", hash)),
            None,
        )),
    );
    world.set_block(2, 1, 2, "minecraft:player_head[rotation=0]", None);
    let sec_coord = IVec3::new(0, 0, 0);
    let sec = world.storage.sections.get_mut(&sec_coord).unwrap();
    sec.set_block_entity(block_index(2, 1, 2) as u16, Some(skull_entity));

    let dynamic_chunk = mtk_texture::DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID;

    let mesh1 = world.rebuild_all().expect("Initial rebuild must succeed");
    assert!(mesh1.face_materials.contains(&dynamic_chunk));
    assert!(world.has_dynamic_entity_chunks());

    // Replacing MesherConfig (as LiveSyncSession::hot_reload does) supplies a fresh
    // AtlasAddressMap without dynamic slots; the provider must re-register them.
    let reloaded_cfg = MesherConfig {
        atlas_address_map: Some(std::sync::Arc::new(base_map.clone())),
        ..Default::default()
    };
    world.set_config(reloaded_cfg);
    world.clear_cache();

    let mesh2 = world
        .rebuild_all()
        .expect("Rebuild after set_config must succeed");
    assert!(
        mesh2.face_materials.contains(&dynamic_chunk),
        "face_materials must keep 0xFFF0 after set_config"
    );
    assert!(
        world.has_dynamic_entity_chunks(),
        "Dynamic entity chunks must survive set_config"
    );

    // hot_reload_assets also swaps atlas_address_map with a fresh map.
    world.hot_reload_assets(None, Some(std::sync::Arc::new(base_map)), None);
    let mesh3 = world
        .rebuild_all()
        .expect("Rebuild after hot_reload_assets must succeed");
    assert!(
        mesh3.face_materials.contains(&dynamic_chunk),
        "face_materials must keep 0xFFF0 after hot_reload_assets"
    );
    assert!(
        world.has_dynamic_entity_chunks(),
        "Dynamic entity chunks must survive hot_reload_assets"
    );
}

#[test]
fn test_mixed_profile_item_frame_and_placed_skull_share_slot_and_dirty_all_sections() {
    let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([40, 180, 220, 255]));
    let mut png_buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png_buf, image::ImageFormat::Png)
        .expect("PNG encoding should succeed");
    let png = png_buf.into_inner();
    let mut textures = BlockEntityTextures::default();
    textures.set_allow_network(false);
    // Simulate a live-sync download triggered by the item frame's name-only profile (`player_mozi1924`).
    textures.register_memory_skin("player_mozi1924", png);

    let mut world = VoxelWorld::new(Some(MesherConfig::default()), None, None);
    world.set_block_entity_textures(Some(Box::new(textures)));

    // Section (0, 0, 0): Item frame holding a name-only player head (`{"name": "mozi1924"}`).
    world
        .storage
        .add_static_entity(mtk_model::StaticEntityData {
            entity_uuid: Some("frame-mozi".to_string()),
            pos: [2.5, 2.5, 2.96875],
            block_pos: [2, 2, 2],
            facing: mtk_core::Direction::North,
            kind: mtk_model::StaticEntityKind::ItemFrame {
                glowing: false,
                invisible: true,
                fixed: false,
                item_rotation: 0,
                item: Some(mtk_model::FramedItemData {
                    item_id: "minecraft:player_head".to_string(),
                    block_entity: Some(mtk_model::BlockEntityData::new_skull(
                        mtk_model::skull::SkullKind::Player,
                        None,
                        Some(mtk_model::skull::PlayerProfileData::new(
                            Some("mozi1924".to_string()),
                            None,
                            None,
                            None,
                        )),
                    )),
                    ..Default::default()
                }),
            },
        });

    // Section (1, 0, 0): Placed player head block with both `name` and `id` (UUID).
    // Its canonical texture key is `minecraft:skin/uuid_57f9521d328b352d92d9bf04e54322df`,
    // whereas the item frame's key is `minecraft:skin/player_mozi1924`.
    let uuid = "57f9521d-328b-352d-92d9-bf04e54322df";
    world.set_block(18, 2, 2, "minecraft:player_head[rotation=3]", None);
    let sec_b = IVec3::new(1, 0, 0);
    world
        .storage
        .sections
        .get_mut(&sec_b)
        .unwrap()
        .set_block_entity(
            block_index(2, 2, 2) as u16,
            Some(mtk_model::BlockEntityData::new_skull(
                mtk_model::skull::SkullKind::Player,
                Some(3),
                Some(mtk_model::skull::PlayerProfileData::new(
                    Some("mozi1924".to_string()),
                    Some(uuid.to_string()),
                    None,
                    None,
                )),
            )),
        );

    // Clear dirty set to verify `ensure_dynamic_entities_resolved()` marks BOTH sections dirty.
    world.storage.dirty_sections.clear();
    let added = world.ensure_dynamic_entities_resolved();
    assert!(
        added,
        "resolving mixed-profile skulls must report added=true"
    );

    let slots = world.dynamic_entity_slots();
    let frame_slot = slots
        .get("player_mozi1924")
        .expect("item frame key player_mozi1924 must be allocated");
    let block_slot = slots
        .get("uuid_57f9521d328b352d92d9bf04e54322df")
        .expect("placed block key uuid_57f9521d... must be aliased to the same slot");
    assert_eq!(
        frame_slot, block_slot,
        "both profiles must share one dynamic slot"
    );

    let atlas = world
        .config
        .atlas_address_map
        .as_ref()
        .expect("atlas_address_map must be published");
    assert!(
        atlas
            .resolve_texture_key("minecraft:skin/player_mozi1924")
            .is_some(),
        "atlas must resolve item frame skin key"
    );
    assert!(
        atlas
            .resolve_texture_key("minecraft:skin/uuid_57f9521d328b352d92d9bf04e54322df")
            .is_some(),
        "atlas must resolve placed block UUID skin key"
    );
    assert!(
        world.storage.dirty_sections.contains(&IVec3::new(0, 0, 0))
            && world.storage.dirty_sections.contains(&sec_b),
        "both sections containing the shared skin must be marked dirty: {:?}",
        world.storage.dirty_sections
    );
}

#[test]
fn test_filled_map_uses_dedicated_dynamic_map_atlas_separate_from_entities() {
    use mtk_core::constants::atlas::{
        DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID, DEFAULT_DYNAMIC_MAPS_CHUNK_ID,
    };
    use mtk_core::Direction;
    use mtk_model::{FramedItemData, StaticEntityData, StaticEntityKind};

    let config = MesherConfig {
        atlas_address_map: Some(std::sync::Arc::new(mtk_texture::AtlasAddressMap::new())),
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        ..Default::default()
    };
    let mut world = VoxelWorld::new(Some(config), None, None);
    world.set_block_entity_textures(Some(Box::new(BlockEntityTextures::default())));

    // Populate a filled map (id=7) with distinct red RGBA8 pixels and mount it in an item frame.
    let mut rgba = vec![0u8; 128 * 128 * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        *px = [220, 40, 30, 255];
    }
    world.storage.set_filled_map(7, rgba);
    world.storage.add_static_entity(StaticEntityData {
        entity_uuid: None,
        pos: [2.5, 3.5, 4.03125],
        block_pos: [2, 3, 4],
        facing: Direction::South,
        kind: StaticEntityKind::ItemFrame {
            glowing: false,
            invisible: false,
            fixed: false,
            item_rotation: 0,
            item: Some(FramedItemData {
                item_id: "minecraft:filled_map".to_string(),
                map_id: Some(7),
                ..Default::default()
            }),
        },
    });

    let mesh = world.rebuild_all().expect("rebuild_all must succeed");
    assert_eq!(
        mesh.quad_count(),
        6,
        "visible framed map must emit 6 watertight quads (1 map front + 5 birch backing/rim)"
    );
    assert!(
        mesh.face_materials.contains(&DEFAULT_DYNAMIC_MAPS_CHUNK_ID),
        "map front face must use dedicated map chunk 0xFFE0"
    );
    assert!(
        !mesh
            .face_materials
            .contains(&DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID),
        "filled map must NOT mix into entity chunk 0xFFF0"
    );

    let atlases = world.dynamic_entity_atlases();
    let map_buf = atlases
        .iter()
        .find(|(cid, _)| *cid == DEFAULT_DYNAMIC_MAPS_CHUNK_ID)
        .map(|(_, buf)| *buf)
        .expect("dedicated map chunk 0xFFE0 buffer must be present");
    assert_eq!(map_buf.len(), 1024 * 1024 * 4);
    assert_eq!(&map_buf[0..4], &[220, 40, 30, 255]);
}

#[test]
fn inline_base64_png_skull_resolves_locally_while_external_url_falls_back_to_steve_or_alex() {
    use std::sync::Arc;

    use mtk_model::skull::{PlayerProfileData, SkullKind};
    use mtk_model::BlockEntityData;
    use mtk_resource::ResourceLocation;
    use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation, DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID};

    // Build two distinct valid 64x64 PNGs: red (inline base64) and green (local disk cache).
    let encode_solid_png = |rgba: [u8; 4]| -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba(rgba));
        let mut png_bytes = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .expect("encode PNG");
        png_bytes
    };
    let inline_png_bytes = encode_solid_png([240, 32, 32, 255]);
    let cached_png_bytes = encode_solid_png([32, 220, 64, 255]);

    // Simple RFC 4648 standard base64 encoder for test fixture.
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::new();
    for chunk in inline_png_bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        b64.push(B64[((n >> 18) & 63) as usize] as char);
        b64.push(B64[((n >> 12) & 63) as usize] as char);
        b64.push(if chunk.len() > 1 {
            B64[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        b64.push(if chunk.len() > 2 {
            B64[(n & 63) as usize] as char
        } else {
            '='
        });
    }

    let mut atlas = AtlasAddressMap::new();
    atlas.sprites.insert(
        ResourceLocation::parse("minecraft:entity/player/wide/steve").unwrap(),
        AtlasSpriteLocation {
            chunk_id: 0,
            uv_bounds: [0.0, 0.0, 0.25, 0.25],
            frame_0_uv_bounds: [0.0, 0.0, 0.25, 0.25],
            ..Default::default()
        },
    );
    atlas.sprites.insert(
        ResourceLocation::parse("minecraft:entity/player/slim/alex").unwrap(),
        AtlasSpriteLocation {
            chunk_id: 0,
            uv_bounds: [0.25, 0.0, 0.5, 0.25],
            frame_0_uv_bounds: [0.25, 0.0, 0.5, 0.25],
            ..Default::default()
        },
    );

    // Pre-populate a local disk skin cache for an external texture URL.
    let cache_dir = std::env::temp_dir().join(format!(
        "mtk_offline_skin_cache_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&cache_dir);
    std::fs::create_dir_all(&cache_dir).expect("create temp skin cache dir");
    let cached_hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    std::fs::write(
        cache_dir.join(format!("{cached_hash}.png")),
        &cached_png_bytes,
    )
    .expect("write cached skin PNG");

    let cfg = MesherConfig {
        atlas_address_map: Some(Arc::new(atlas)),
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        deduplicate_coplanar_faces: false,
        ..Default::default()
    };

    let mut textures = BlockEntityTextures::default();
    textures.set_allow_network(false);
    textures.set_skin_cache_dir(Some(cache_dir.clone()));

    let mut world = VoxelWorld::new(Some(cfg), None, None);
    world.set_block_entity_textures(Some(Box::new(textures)));

    let sec_coord = IVec3::new(0, 0, 0);

    // Block 1: pure inline base64 PNG player head -> must load locally into 0xFFF0 even offline.
    let inline_profile = PlayerProfileData::new(None, None, None, Some(b64));
    world.set_block(1, 0, 1, "minecraft:player_head[rotation=0]", None);
    world
        .storage
        .sections
        .get_mut(&sec_coord)
        .unwrap()
        .set_block_entity(
            block_index(1, 0, 1) as u16,
            Some(BlockEntityData::new_skull(
                SkullKind::Player,
                Some(0),
                Some(inline_profile.clone()),
            )),
        );

    // Block 2: external URL that hits local disk cache -> must load locally into 0xFFF0 even offline.
    let cached_profile = PlayerProfileData::new(
        Some("CachedPlayer".to_string()),
        None,
        Some(format!(
            "http://textures.minecraft.net/texture/{cached_hash}"
        )),
        None,
    );
    world.set_block(3, 0, 1, "minecraft:player_head[rotation=0]", None);
    world
        .storage
        .sections
        .get_mut(&sec_coord)
        .unwrap()
        .set_block_entity(
            block_index(3, 0, 1) as u16,
            Some(BlockEntityData::new_skull(
                SkullKind::Player,
                Some(0),
                Some(cached_profile.clone()),
            )),
        );

    // Block 3: uncached odd-UUID profile -> must NOT fetch offline, must deterministically fall back to Alex!
    let offline_alex_profile = PlayerProfileData::new(
        Some("OfflineAlex".to_string()),
        Some("00000000-0000-0000-0000-000000000001".to_string()),
        None,
        None,
    );
    world.set_block(5, 0, 1, "minecraft:player_head[rotation=0]", None);
    world
        .storage
        .sections
        .get_mut(&sec_coord)
        .unwrap()
        .set_block_entity(
            block_index(5, 0, 1) as u16,
            Some(BlockEntityData::new_skull(
                SkullKind::Player,
                Some(0),
                Some(offline_alex_profile.clone()),
            )),
        );

    // Block 4: uncached external URL -> must NOT fetch offline, must NOT allocate dynamic slot, falls back to static chunk 0.
    let uncached_url_profile = PlayerProfileData::new(
        Some("UncachedExternal".to_string()),
        None,
        Some(
            "http://textures.minecraft.net/texture/ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
                .to_string(),
        ),
        None,
    );
    world.set_block(7, 0, 1, "minecraft:player_head[rotation=0]", None);
    world
        .storage
        .sections
        .get_mut(&sec_coord)
        .unwrap()
        .set_block_entity(
            block_index(7, 0, 1) as u16,
            Some(BlockEntityData::new_skull(
                SkullKind::Player,
                Some(0),
                Some(uncached_url_profile.clone()),
            )),
        );

    let mesh = world.rebuild_all().expect("mesh world").clone();
    let slots = world.dynamic_entity_slots();
    assert!(
        slots.contains_key(&inline_profile.skin_key()),
        "inline base64 PNG skull must allocate a local slot in 0xFFF0"
    );
    assert!(
        slots.contains_key(&cached_profile.skin_key()),
        "disk-cached external skull must load from local skin_cache_dir even offline"
    );
    assert!(
        !slots.contains_key(&offline_alex_profile.skin_key()),
        "uncached UUID skull must NOT allocate a dynamic slot when offline"
    );
    assert!(
        !slots.contains_key(&uncached_url_profile.skin_key()),
        "uncached external URL skull must NOT allocate a dynamic slot when offline"
    );

    assert!(
        mesh.face_materials
            .contains(&DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID),
        "inline and cached skulls must bind dynamic chunk 0xFFF0"
    );
    assert!(
        mesh.face_materials.contains(&0),
        "offline uncached player heads must fall back to static atlas chunk 0 (Steve/Alex)"
    );

    // Verify Block 3 (x in [5, 6]) lands inside Alex UV rect [0.25, 0.5] x [0.0, 0.25],
    // and Block 4 (x in [7, 8]) lands inside Steve/Alex UV rect [0.0, 0.5] x [0.0, 0.25] on chunk 0.
    assert_eq!(mesh.uv_layout, mtk_core::UvLayout::PerLoop);
    let mut alex_face_count = 0usize;
    let mut url_fallback_face_count = 0usize;
    for (f_idx, &mat) in mesh.face_materials.iter().enumerate() {
        if mat != 0 {
            continue;
        }
        let v0 = mesh.positions[mesh.indices[f_idx * 6] as usize];
        let is_alex_block = v0[0] >= 5.0 && v0[0] <= 6.0;
        let is_url_block = v0[0] >= 7.0 && v0[0] <= 8.0;
        if is_alex_block {
            alex_face_count += 1;
        } else if is_url_block {
            url_fallback_face_count += 1;
        }
        for corner in 0..4 {
            let uv = mesh.uvs[f_idx * 4 + corner];
            if is_alex_block {
                assert!(
                    uv[0] >= 0.25 - 1e-4 && uv[0] <= 0.5 + 1e-4,
                    "expected Alex fallback U in [0.25, 0.5], got {}",
                    uv[0]
                );
            } else {
                assert!(
                    uv[0] >= -1e-4 && uv[0] <= 0.5 + 1e-4,
                    "expected Steve/Alex fallback U in [0.0, 0.5], got {}",
                    uv[0]
                );
            }
            assert!(
                uv[1] >= -1e-4 && uv[1] <= 0.25 + 1e-4,
                "expected Steve/Alex fallback V in [0.0, 0.25], got {}",
                uv[1]
            );
        }
    }
    assert!(
        alex_face_count > 0,
        "expected fallback Alex faces on chunk 0"
    );
    assert!(
        url_fallback_face_count > 0,
        "expected fallback external-URL faces on chunk 0"
    );

    let _ = std::fs::remove_dir_all(&cache_dir);
}
