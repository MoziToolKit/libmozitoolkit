use glam::IVec3;
use mtk_ctm::{CtmRule, CtmSolver};
use mtk_cull::FaceCuller;
use mtk_resource::ResourceLocation;
use mtk_texture::{AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation, SpriteKind};
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher};
use mtk_voxel_storage::VoxelStorage;
use std::sync::Arc;

mod common;

#[test]
fn test_ctm_horizontal_meshing_with_atlas() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    // Place 3 bookshelves in a horizontal line along X: (1, 1, 1), (2, 1, 1), (3, 1, 1)
    world.set_block(1, 1, 1, "minecraft:bookshelf", None);
    world.set_block(2, 1, 1, "minecraft:bookshelf", None);
    world.set_block(3, 1, 1, "minecraft:bookshelf", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();

    // Create CTM rule for horizontal connection
    let ctm_props = r#"
matchBlocks=minecraft:bookshelf
method=horizontal
tiles=0-3
"#;
    let rule =
        CtmRule::parse_properties("optifine/ctm/bookshelf.properties", "minecraft", ctm_props)
            .unwrap();
    let solver = Arc::new(CtmSolver::new(vec![rule]));

    // Create AtlasAddressMap with 4 tiles
    let mut atlas = AtlasAddressMap::new();
    atlas.chunks.push(AtlasChunkMeta {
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

    for i in 0..4 {
        let loc = ResourceLocation::new("minecraft", format!("optifine/ctm/{}", i));
        let uv = [0.25 * i as f32, 0.0, 0.25 * (i + 1) as f32, 1.0];
        let rect = [256 * i, 0, 256, 256];
        atlas.sprites.insert(
            loc,
            AtlasSpriteLocation {
                chunk_id: 0,
                category: "blocks".to_string(),
                is_animated: false,
                sprite_kind: SpriteKind::StaticAtlas,
                texture_id: i,
                uv_bounds: uv,
                frame_0_uv_bounds: uv,
                local_uv_bounds: [0.0, 0.0, 1.0, 1.0],
                frame_uv_step: [0.0, 0.0],
                pixel_rect: rect,
                strip_pixel_rect: rect,
                frame_size: [256, 256],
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
    }

    let config = MesherConfig {
        ctm_solver: Some(solver),
        atlas_address_map: Some(Arc::new(atlas)),
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);

    assert!(!mesh.positions.is_empty());
    assert_eq!(mesh.positions.len(), 16); // 2 connected cubes welded vertices
    assert_eq!(mesh.uvs.len(), 56); // 14 quads * 4 loop corner UVs
                                    // All face materials should be chunk_id = 0
    assert!(mesh.face_materials.iter().all(|&mat| mat == 0));
}

#[test]
fn test_ctm_full_47_tile_resolution() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    // Place a 3x3 plane of glass in XZ at Y=1
    for x in 1..=3 {
        for z in 1..=3 {
            world.set_block(x, 1, z, "minecraft:glass", None);
        }
    }

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();

    let ctm_props = r#"
matchBlocks=minecraft:glass
method=ctm
tiles=0-46
"#;
    let rule =
        CtmRule::parse_properties("optifine/ctm/glass.properties", "minecraft", ctm_props).unwrap();
    let solver = Arc::new(CtmSolver::new(vec![rule]));

    let config = MesherConfig {
        ctm_solver: Some(solver),
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    assert!(!mesh.positions.is_empty());
}

#[test]
fn test_ctm_meshing_without_atlas() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    // Place 3 bookshelves in a line along X: (1, 1, 1), (2, 1, 1), (3, 1, 1)
    world.set_block(1, 1, 1, "minecraft:bookshelf", None);
    world.set_block(2, 1, 1, "minecraft:bookshelf", None);
    world.set_block(3, 1, 1, "minecraft:bookshelf", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();

    let ctm_props = r#"
matchBlocks=minecraft:bookshelf
method=horizontal
tiles=0-3
"#;
    let rule =
        CtmRule::parse_properties("optifine/ctm/bookshelf.properties", "minecraft", ctm_props)
            .unwrap();
    let solver = Arc::new(CtmSolver::new(vec![rule]));

    // Headless meshing without an atlas map (atlas_address_map is None).
    let config = MesherConfig {
        ctm_solver: Some(solver),
        atlas_address_map: None,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    assert!(!mesh.positions.is_empty());

    // Verify the canonical palette + indices pair resolves to optifine/ctm sub-tiles
    let keys = common::face_texture_keys(&mesh);
    assert!(!keys.is_empty());
    let has_ctm = keys.iter().any(|k| k.contains("optifine/ctm/"));
    assert!(
        has_ctm,
        "At least some faces must resolve to CTM sub-tiles, found: {:?}",
        keys
    );
}

/// The mesher now decides per blockstate whether any CTM rule can possibly match, so unrelated
/// rules cost nothing. That shortcut must be exact: an unrelated solver has to produce a mesh
/// identical to no solver at all.
#[test]
fn unrelated_ctm_rules_leave_the_mesh_unchanged() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    for x in 0..4 {
        for z in 0..4 {
            world.set_block(x, 1, z, "minecraft:stone", None);
            world.set_block(x, 2, z, "minecraft:glass", None);
        }
    }

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();

    let rule = CtmRule::parse_properties(
        "optifine/ctm/bookshelf.properties",
        "minecraft",
        "matchBlocks=minecraft:bookshelf\nmethod=horizontal\ntiles=0-3\n",
    )
    .unwrap();
    let config_with_ctm = MesherConfig {
        ctm_solver: Some(Arc::new(CtmSolver::new(vec![rule]))),
        ..Default::default()
    };
    let config_without_ctm = MesherConfig::default();

    let with_ctm =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config_with_ctm);
    let without_ctm =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config_without_ctm);

    assert_eq!(with_ctm.positions, without_ctm.positions);
    assert_eq!(with_ctm.normals, without_ctm.normals);
    assert_eq!(with_ctm.uvs, without_ctm.uvs);
    assert_eq!(with_ctm.indices, without_ctm.indices);
    assert_eq!(with_ctm.face_materials, without_ctm.face_materials);
    assert_eq!(with_ctm.face_tint_indices, without_ctm.face_tint_indices);
}

#[test]
fn test_ctm_compact_emits_quadrant_subquads_only_on_connected_faces() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    // Two adjacent glass blocks along X: (2,2,2) and (3,2,2)
    world.set_block(2, 2, 2, "minecraft:glass", None);
    world.set_block(3, 2, 2, "minecraft:glass", None);

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let rule = CtmRule::parse_properties(
        "optifine/ctm/compact/glass.properties",
        "minecraft",
        "matchBlocks=minecraft:glass\nmethod=ctm_compact\ntiles=0-4\n",
    )
    .unwrap();

    let config = MesherConfig {
        ctm_solver: Some(Arc::new(CtmSolver::new(vec![rule]))),
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    // Two adjacent blocks have 10 exposed outer faces:
    // - 2 end caps (West of x=2, East of x=3): isolated (all 4 quadrants == tile 0) -> 1 quad each = 2 quads
    // - 8 side faces (North, South, Up, Down on each of 2 blocks): connected on 1 side -> 4 sub-quads each = 32 quads
    // Total = 34 quads!
    assert_eq!(
        mesh.face_count(),
        34,
        "Expected 2 single-quad end caps + 8*4 quadrant-split side faces = 34 quads"
    );
}

#[test]
fn test_ctm_biome_filter_and_tint_block_override_in_mesher() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(2, 2, 2, "minecraft:stone", Some("minecraft:desert"));
    world.set_block(6, 2, 2, "minecraft:stone", Some("minecraft:plains"));

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let rule = CtmRule::parse_properties(
        "optifine/ctm/desert_stone.properties",
        "minecraft",
        "matchBlocks=minecraft:stone\nmethod=fixed\ntiles=0\nbiomes=minecraft:desert\ntintBlock=minecraft:grass_block\ntintIndex=0\n",
    )
    .unwrap();

    let config = MesherConfig {
        ctm_solver: Some(Arc::new(CtmSolver::new(vec![rule]))),
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    // Stone in desert gets CTM tile `minecraft:optifine/ctm/0`; stone in plains keeps vanilla `stone`.
    let keys = common::face_texture_keys(&mesh);
    let has_ctm_mat = keys.iter().any(|m| m.contains("optifine/ctm/0"));
    let has_base_mat = keys.iter().any(|m| !m.contains("optifine/ctm/0"));
    assert!(
        has_ctm_mat && has_base_mat,
        "expected biome-filtered CTM to apply only in desert; keys={:?}",
        keys
    );
    // CTM rule set `tintBlock=minecraft:grass_block` + `tintIndex=0`, so desert stone faces get
    // tinted vertex colors (non-grayscale grass color) while plains stone stays untinted.
    let has_tinted_color = mesh.colors.as_ref().is_some_and(|cols| {
        cols.iter()
            .any(|c| (c[0] - c[1]).abs() > 0.01 || (c[1] - c[2]).abs() > 0.01)
    });
    assert!(
        has_tinted_color,
        "expected tintBlock/tintIndex override to apply biome tint color on CTM faces; colors={:?}",
        mesh.colors.as_ref().map(|c| &c[..c.len().min(8)])
    );
}

#[test]
fn test_ctm_overlay_emits_extra_offset_quads_on_top_of_base_face() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(2, 2, 2, "minecraft:dirt", Some("minecraft:plains"));
    world.set_block(3, 2, 2, "minecraft:grass_block", Some("minecraft:plains"));

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let rule = CtmRule::parse_properties(
        "optifine/ctm/overlay/grass.properties",
        "minecraft",
        "matchBlocks=minecraft:dirt\nfaces=top\nmethod=overlay\ntiles=0-16\nconnectBlocks=minecraft:grass_block\ntintBlock=minecraft:grass_block\ntintIndex=0\n",
    )
    .unwrap();

    let base_cfg = MesherConfig {
        enable_greedy_meshing: false,
        ..Default::default()
    };
    let ov_cfg = MesherConfig {
        ctm_solver: Some(Arc::new(CtmSolver::new(vec![rule]))),
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh_without =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &base_cfg);
    let mesh_with = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &ov_cfg);

    // Dirt top face gets 1 extra overlay quad from the adjacent grass_block on East (+X).
    assert_eq!(
        mesh_with.face_count(),
        mesh_without.face_count() + 1,
        "expected exactly 1 extra overlay quad on top of dirt"
    );
    let keys = common::face_texture_keys(&mesh_with);
    assert!(
        keys.iter().any(|k| k.contains("optifine/ctm/overlay/7")),
        "expected right-edge overlay tile 7, got: {keys:?}"
    );
}

#[test]
fn test_ctm_compact_partial_slab_emits_two_halves_not_four_quadrants() {
    use mtk_core::Direction;
    use mtk_model::{BakedFace, BakedModel};

    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(2, 2, 2, "minecraft:oak_slab", None);
    world.set_block(3, 2, 2, "minecraft:oak_slab", None);

    // Bottom slab North face: covers u in [0, 1], v in [0.5, 1.0] (only crosses u=0.5, NOT v=0.5).
    let slab_face = BakedFace {
        vertices: [
            glam::Vec3::new(1.0, 0.5, 0.0),
            glam::Vec3::new(1.0, 0.0, 0.0),
            glam::Vec3::new(0.0, 0.0, 0.0),
            glam::Vec3::new(0.0, 0.5, 0.0),
        ],
        normal: Direction::North.normal(),
        uvs: [
            glam::Vec2::new(0.0, 0.5),
            glam::Vec2::new(0.0, 1.0),
            glam::Vec2::new(1.0, 1.0),
            glam::Vec2::new(1.0, 0.5),
        ],
        uv_rot: 0.0,
        uv_bounds: [0.0, 0.5, 1.0, 1.0],
        texture: "minecraft:block/oak_planks".to_string(),
        cullface: None,
        direction: Direction::North,
        tint_index: -1,
        atlas_uvs: None,
        atlas_chunk_id: None,
        atlas_texture_id: None,
    };
    let mut model = BakedModel {
        block_state: "minecraft:oak_slab".to_string(),
        ..Default::default()
    };
    model.unculled_faces.push(slab_face);

    let rule = CtmRule::parse_properties(
        "optifine/ctm/compact/oakplank/l.properties",
        "minecraft",
        "matchTiles=oak_planks\nconnect=block\nmethod=ctm_compact\ntiles=0-4\n",
    )
    .unwrap();
    let config = MesherConfig {
        ctm_solver: Some(Arc::new(CtmSolver::new(vec![rule]))),
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |st| {
            if st == "minecraft:oak_slab" {
                ModelSource::Single(&model)
            } else {
                ModelSource::None
            }
        },
        &config,
    );
    // Each of the 2 slabs has 1 North face crossing ONLY u=0.5 -> 2 halves per slab = 4 quads total.
    assert_eq!(
        mesh.face_count(),
        4,
        "partial slab face crossing only u=0.5 must split into 2 halves per slab, not 4 quadrants"
    );
}

#[test]
fn test_multipass_overlay_matches_post_ctm_repeat_sprite() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(2, 2, 2, "minecraft:cobblestone", Some("minecraft:plains"));
    world.set_block(3, 2, 2, "minecraft:grass_block", Some("minecraft:plains"));

    // Mirrors Yuushya `repeat/cobblestone/repeat.properties` + `0_overlay/grass/overlay__.properties`
    let repeat_rule = CtmRule::parse_properties(
        "optifine/ctm/repeat/cobblestone/repeat.properties",
        "minecraft",
        "method=repeat\nmatchTiles=cobblestone\ntiles=0-5\nwidth=3\nheight=2\n",
    )
    .unwrap();
    let overlay_rule = CtmRule::parse_properties(
        "optifine/ctm/0_overlay/grass/overlay__.properties",
        "minecraft",
        "matchTiles=minecraft:optifine/ctm/repeat/cobblestone/0 minecraft:optifine/ctm/repeat/cobblestone/1 minecraft:optifine/ctm/repeat/cobblestone/2 minecraft:optifine/ctm/repeat/cobblestone/3 minecraft:optifine/ctm/repeat/cobblestone/4 minecraft:optifine/ctm/repeat/cobblestone/5\nconnectBlocks=minecraft:grass_block\nmethod=overlay\ntiles=0-16\nfaces=top\n",
    )
    .unwrap();

    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let culler = FaceCuller::default();
    let config = MesherConfig {
        ctm_solver: Some(Arc::new(CtmSolver::new(vec![repeat_rule, overlay_rule]))),
        enable_greedy_meshing: false,
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    let keys = common::face_texture_keys(&mesh);
    assert!(
        keys.iter().any(|k| k.contains("0_overlay/grass/")),
        "multipass overlay targeting post-CTM repeat/cobblestone tile must emit overlay quad; keys={keys:?}"
    );
}
