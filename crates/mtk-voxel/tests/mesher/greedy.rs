use glam::{IVec3, Vec2, Vec3};
use mtk_core::attribute_constants::ATTR_UV_TRANSFORM;
use mtk_core::{AttributeData, Direction};
use mtk_cull::FaceCuller;
use mtk_material::BiomeResolver;
use mtk_model::{BakedElement, BakedFace, BakedModel};
use mtk_resource::ResourceLocation;
use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation};
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher, VoxelStorage};
use std::collections::HashMap;
use std::sync::Arc;

fn make_unit_baked_cube(
    block_state: &str,
    texture: &str,
    tint_index: i16,
    uv_rot_90: bool,
) -> BakedModel {
    let corners: [[Vec3; 4]; 6] = [
        [
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
        ],
        [
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 1.0),
        ],
        [
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 0.0),
        ],
        [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
        ],
        [
            Vec3::new(0.0, 1.0, 1.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
        ],
        [
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ],
    ];
    let raw_uvs = if uv_rot_90 {
        [
            Vec2::new(0.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(0.0, 0.0),
        ]
    } else {
        [
            Vec2::new(0.0, 0.0),
            Vec2::new(0.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 0.0),
        ]
    };

    let mut faces = HashMap::new();
    for dir in Direction::ALL {
        faces.insert(
            dir,
            BakedFace {
                direction: dir,
                normal: dir.normal(),
                texture: texture.to_string(),
                tint_index,
                cullface: Some(dir),
                vertices: corners[dir.to_index()],
                uvs: raw_uvs,
                uv_rot: if uv_rot_90 { 90.0 } else { 0.0 },
                ..Default::default()
            },
        );
    }

    BakedModel {
        block_state: block_state.to_string(),
        elements: vec![BakedElement {
            from_pos: [0.0, 0.0, 0.0],
            to_pos: [16.0, 16.0, 16.0],
            faces,
        }],
        is_cube: true,
        is_opaque: true,
        ..Default::default()
    }
}

fn make_single_sprite_atlas(texture: &str, bounds: [f32; 4]) -> Arc<AtlasAddressMap> {
    let mut atlas = AtlasAddressMap::new();
    let loc = ResourceLocation::parse(texture).unwrap();
    atlas.sprites.insert(
        loc,
        AtlasSpriteLocation {
            chunk_id: 0,
            category: "blocks".to_string(),
            texture_id: 1,
            uv_bounds: bounds,
            frame_0_uv_bounds: bounds,
            ..Default::default()
        },
    );
    Arc::new(atlas)
}

#[test]
fn test_greedy_disabled_by_default() {
    assert!(!MesherConfig::default().enable_greedy_meshing);
}

#[test]
fn test_greedy_merges_unit_cube_platform() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    for x in 0..4 {
        for z in 0..4 {
            world.set_block(x, 0, z, "minecraft:stone", None);
        }
    }

    let padded = world.get_section_padded_array(IVec3::ZERO);
    let culler = FaceCuller::default();

    let cfg_off = MesherConfig {
        enable_greedy_meshing: false,
        ..Default::default()
    };
    let mesh_off = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &cfg_off);
    assert_eq!(mesh_off.quad_count(), 48); // 16 top + 16 bottom + 4*4 sides

    let cfg_on = MesherConfig {
        enable_greedy_meshing: true,
        ..Default::default()
    };
    let mesh_on = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &cfg_on);
    assert_eq!(mesh_on.quad_count(), 6); // 1 top + 1 bottom + 4 sides
}

#[test]
fn test_greedy_merges_baked_model_and_preserves_atlas_uv_window() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    for x in 0..4 {
        for z in 0..4 {
            world.set_block(x, 0, z, "minecraft:stone", None);
        }
    }

    let stone_model = make_unit_baked_cube("minecraft:stone", "minecraft:block/stone", -1, false);
    let atlas = make_single_sprite_atlas("minecraft:block/stone", [0.25, 0.5, 0.5, 0.75]);

    let padded = world.get_section_padded_array(IVec3::ZERO);
    let culler = FaceCuller::default();
    let cfg = MesherConfig {
        enable_greedy_meshing: true,
        atlas_address_map: Some(atlas),
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |st| {
            if st.contains("stone") {
                ModelSource::Single(&stone_model)
            } else {
                ModelSource::None
            }
        },
        &cfg,
    );
    assert_eq!(mesh.quad_count(), 6);

    let uv_tf_attr = mesh
        .get_custom_attribute(ATTR_UV_TRANSFORM)
        .expect("mtk_uv_transform attribute present");
    let AttributeData::Float4(ref transforms) = uv_tf_attr.data else {
        panic!("expected Float4 for mtk_uv_transform");
    };
    assert_eq!(transforms.len(), 6);
    for tf in transforms {
        assert!((tf[0] - 0.25).abs() < 1e-5);
        assert!((tf[1] - 0.5).abs() < 1e-5);
        assert!((tf[2] - 0.25).abs() < 1e-5);
        assert!((tf[3] - 0.25).abs() < 1e-5);
    }

    // Verify top/bottom merged 4x4 quads have UVs spanning [0, 4] x [0, 4]
    let max_u = mesh.uvs.iter().map(|uv| uv[0]).fold(0.0f32, f32::max);
    let max_v = mesh.uvs.iter().map(|uv| uv[1]).fold(0.0f32, f32::max);
    assert!(
        (max_u - 4.0).abs() < 1e-5,
        "expected max_u=4.0, got {max_u}"
    );
    assert!(
        (max_v - 4.0).abs() < 1e-5,
        "expected max_v=4.0, got {max_v}"
    );
}

#[test]
fn test_greedy_preserves_biome_transition_smoothing() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    for x in 0..16 {
        let biome = if x < 8 {
            "minecraft:plains"
        } else {
            "minecraft:desert"
        };
        world.set_block(x, 0, 0, "minecraft:grass_block", Some(biome));
    }

    let grass_model = make_unit_baked_cube(
        "minecraft:grass_block",
        "minecraft:block/grass_block_top",
        0,
        false,
    );
    let atlas = make_single_sprite_atlas("minecraft:block/grass_block_top", [0.0, 0.0, 0.25, 0.25]);
    let biome_resolver = Arc::new(BiomeResolver::new());

    let padded = world.get_section_padded_array(IVec3::ZERO);
    let culler = FaceCuller::default();

    let cfg_off = MesherConfig {
        enable_greedy_meshing: false,
        smooth_biome_blend: true,
        enable_ao: false,
        atlas_address_map: Some(Arc::clone(&atlas)),
        biome_resolver: Some(Arc::clone(&biome_resolver)),
        ..Default::default()
    };
    let lookup = |st: &str| {
        if st.contains("grass_block") {
            ModelSource::Single(&grass_model)
        } else {
            ModelSource::None
        }
    };
    let mesh_off = SectionMesher::mesh_section(&padded, &culler, lookup, &cfg_off);

    let cfg_on = MesherConfig {
        enable_greedy_meshing: true,
        ..cfg_off
    };
    let mesh_on = SectionMesher::mesh_section(&padded, &culler, lookup, &cfg_on);

    // Must reduce face count vs unmerged (plains interior + desert interior merge),
    // while NOT collapsing the entire 16-block strip into 1 face because of the transition band.
    assert!(
        mesh_on.quad_count() < mesh_off.quad_count(),
        "greedy should merge uniform biome interiors ({} vs {})",
        mesh_on.quad_count(),
        mesh_off.quad_count()
    );
    assert!(
        mesh_on.quad_count() > 6,
        "transition band must remain unmerged at 1x1 (got {} quads)",
        mesh_on.quad_count()
    );
}

#[test]
fn test_greedy_preserves_concave_ao_corners() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    // 4x4 floor at y=0
    for x in 0..4 {
        for z in 0..4 {
            world.set_block(x, 0, z, "minecraft:stone", None);
        }
    }
    // 4x1 wall at y=1, z=0 -> casts AO onto floor row z=1
    for x in 0..4 {
        world.set_block(x, 1, 0, "minecraft:stone", None);
    }

    let padded = world.get_section_padded_array(IVec3::ZERO);
    let culler = FaceCuller::default();

    let cfg_ao_on = MesherConfig {
        enable_greedy_meshing: true,
        enable_ao: true,
        ..Default::default()
    };
    let mesh_ao_on =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &cfg_ao_on);

    let cfg_ao_off = MesherConfig {
        enable_greedy_meshing: true,
        enable_ao: false,
        ..Default::default()
    };
    let mesh_ao_off =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &cfg_ao_off);

    // With AO enabled, the darkened row z=1 stays 1x1 (4 quads) while z=2..4 merges (1 quad),
    // so AO-on produces strictly more quads than AO-off (where all of z=1..4 merges into 1 quad).
    assert!(
        mesh_ao_on.quad_count() > mesh_ao_off.quad_count(),
        "concave AO corners must stay 1x1 ({} vs {})",
        mesh_ao_on.quad_count(),
        mesh_ao_off.quad_count()
    );
    // Still merges substantially compared to unmerged
    let cfg_unmerged = MesherConfig {
        enable_greedy_meshing: false,
        enable_ao: true,
        ..Default::default()
    };
    let mesh_unmerged =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &cfg_unmerged);
    assert!(mesh_ao_on.quad_count() < mesh_unmerged.quad_count());
}

#[test]
fn test_greedy_separates_rotated_uvs_and_keeps_isolated_faces_direct() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(0, 0, 0, "minecraft:oak_log[axis=y]", None);
    world.set_block(1, 0, 0, "minecraft:oak_log[axis=x]", None);

    let model_0 = make_unit_baked_cube(
        "minecraft:oak_log[axis=y]",
        "minecraft:block/oak_log",
        -1,
        false,
    );
    let model_90 = make_unit_baked_cube(
        "minecraft:oak_log[axis=x]",
        "minecraft:block/oak_log",
        -1,
        true,
    );
    let atlas = make_single_sprite_atlas("minecraft:block/oak_log", [0.1, 0.2, 0.3, 0.4]);

    let padded = world.get_section_padded_array(IVec3::ZERO);
    let culler = FaceCuller::default();
    let cfg = MesherConfig {
        enable_greedy_meshing: true,
        atlas_address_map: Some(atlas),
        ..Default::default()
    };

    let mesh = SectionMesher::mesh_section(
        &padded,
        &culler,
        |st| {
            if st.contains("axis=x") {
                ModelSource::Single(&model_90)
            } else if st.contains("axis=y") {
                ModelSource::Single(&model_0)
            } else {
                ModelSource::None
            }
        },
        &cfg,
    );

    // Two adjacent blocks share 1 internal face (culled) -> 10 exposed faces.
    // Because their UV orientations differ, NONE of the 10 faces may merge.
    assert_eq!(mesh.quad_count(), 10);

    // Every unmerged 1x1 face should retain the direct bypass sentinel [1, 1, 0, 0].
    let uv_tf_attr = mesh
        .get_custom_attribute(ATTR_UV_TRANSFORM)
        .expect("mtk_uv_transform present");
    let AttributeData::Float4(ref transforms) = uv_tf_attr.data else {
        panic!("expected Float4");
    };
    for tf in transforms {
        assert_eq!(*tf, [1.0, 1.0, 0.0, 0.0]);
    }
}
