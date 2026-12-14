use super::{read_vanilla_blockstate, vanilla_model_loader};
use mtk_model::ModelBaker;
use mtk_testkit::require_assets;

#[test]
fn test_baker_deoverlapping_duplicate_faces() {
    let mut baker = mtk_model::ModelBaker::new();

    // Model with 2 identical overlapping north faces (causes Z-fighting in DCC if unhandled)
    let loader = |_: &str| {
        let json = r##"{
            "textures": { "tex": "minecraft:block/stone" },
            "elements": [
                {
                    "from": [0, 0, 0],
                    "to": [16, 16, 16],
                    "faces": {
                        "north": { "texture": "#tex", "cullface": "north" }
                    }
                },
                {
                    "from": [0, 0, 0],
                    "to": [16, 16, 16],
                    "faces": {
                        "north": { "texture": "#tex", "cullface": "north" }
                    }
                }
            ]
        }"##;
        serde_json::from_str::<mtk_model::BlockModelJson>(json).ok()
    };

    let mut baked = baker
        .bake_blockstate("minecraft:stone", None, loader)
        .expect("Should bake test model");

    // When exclude_hidden_volume (de-overlapping) is false, both identical faces exist
    let raw_mesh = baked.to_mesh(false);
    assert_eq!(
        raw_mesh.triangle_count(),
        4,
        "Raw unclipped mesh should have 2 quads (4 triangles)"
    );

    // When exclude_hidden_volume is true, duplicate face must be eliminated to prevent DCC Z-fighting
    let clean_mesh = baked.to_mesh(true);
    assert_eq!(
        clean_mesh.triangle_count(),
        2,
        "Clean mesh must have exactly 1 quad (2 triangles) with duplicate eliminated"
    );

    // Also verify deduplicate_faces on BakedModel structure directly
    let removed = baked.deduplicate_faces();
    assert_eq!(
        removed, 1,
        "deduplicate_faces must report 1 removed duplicate face"
    );
    let after_mesh = baked.to_mesh(false);
    assert_eq!(
        after_mesh.triangle_count(),
        2,
        "After deduplicate_faces, raw mesh must also have 1 quad"
    );
}

#[test]
fn test_baker_coplanar_opposite_contact_faces() {
    let mut baker = mtk_model::ModelBaker::new();

    // Two stacked elements touching at y=8
    let loader = |_: &str| {
        let json = r##"{
            "textures": { "tex": "minecraft:block/oak_planks" },
            "elements": [
                {
                    "from": [0, 0, 0],
                    "to": [16, 8, 16],
                    "faces": {
                        "down": { "texture": "#tex", "cullface": "down" },
                        "up":   { "texture": "#tex" }
                    }
                },
                {
                    "from": [0, 8, 0],
                    "to": [16, 16, 16],
                    "faces": {
                        "down": { "texture": "#tex" },
                        "up":   { "texture": "#tex", "cullface": "up" }
                    }
                }
            ]
        }"##;
        serde_json::from_str::<mtk_model::BlockModelJson>(json).ok()
    };

    let mut baked = baker
        .bake_blockstate("minecraft:oak_slab", None, loader)
        .expect("Should bake slab");

    // Raw mesh has 4 faces (8 triangles)
    let raw_mesh = baked.to_mesh(false);
    assert_eq!(raw_mesh.triangle_count(), 8);

    // Clean mesh should eliminate the interior touching faces at y=8, leaving only external down and up
    let clean_mesh = baked.to_mesh(true);
    assert_eq!(
        clean_mesh.triangle_count(),
        4,
        "Interior contacting faces at y=8 must be culled (leaving 2 outer quads)"
    );

    // Also verify BakedModel deduplicate_faces
    let removed = baked.deduplicate_faces();
    assert_eq!(removed, 2, "Both contacting interior faces must be removed");
    let after_mesh = baked.to_mesh(false);
    assert_eq!(after_mesh.triangle_count(), 4);
}
#[test]
fn test_cross_plant_dcc_single_sided_baking() {
    let mut baker = mtk_model::ModelBaker::new();
    let loader = |model_id: &str| {
        if model_id == "minecraft:block/dandelion" || model_id == "minecraft:block/cross" {
            let json = r##"{
                "ambientocclusion": false,
                "textures": {
                    "cross": "minecraft:block/dandelion"
                },
                "elements": [
                    {   "from": [ 0.8, 0, 8 ],
                        "to": [ 15.2, 16, 8 ],
                        "rotation": { "origin": [ 8, 8, 8 ], "axis": "y", "angle": 45, "rescale": true },
                        "shade": false,
                        "faces": {
                            "north": { "uv": [ 0, 0, 16, 16 ], "texture": "#cross" },
                            "south": { "uv": [ 0, 0, 16, 16 ], "texture": "#cross" }
                        }
                    },
                    {   "from": [ 8, 0, 0.8 ],
                        "to": [ 8, 16, 15.2 ],
                        "rotation": { "origin": [ 8, 8, 8 ], "axis": "y", "angle": 45, "rescale": true },
                        "shade": false,
                        "faces": {
                            "west": { "uv": [ 0, 0, 16, 16 ], "texture": "#cross" },
                            "east": { "uv": [ 0, 0, 16, 16 ], "texture": "#cross" }
                        }
                    }
                ]
            }"##;
            serde_json::from_str::<mtk_model::BlockModelJson>(json).ok()
        } else {
            None
        }
    };

    let mut baked = baker
        .bake_blockstate("minecraft:dandelion", None, loader)
        .expect("Should bake dandelion model");

    assert_eq!(baked.elements.len(), 2, "Cross model must have 2 elements");
    // Lossless baking preserves both opposing faces of each zero-thickness planar element
    // so hardware backface-culled renderers (Web/wgpu) render plants from both sides natively.
    assert_eq!(
        baked.elements[0].faces.len(),
        2,
        "Lossless baked element 0 must preserve both opposing faces"
    );
    assert_eq!(
        baked.elements[1].faces.len(),
        2,
        "Lossless baked element 1 must preserve both opposing faces"
    );
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::North));
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::South));
    assert!(baked.elements[1]
        .faces
        .contains_key(&mtk_core::Direction::West));
    assert!(baked.elements[1]
        .faces
        .contains_key(&mtk_core::Direction::East));

    // Raw mesh (exclude_hidden_volume = false) has all 4 quads = 8 triangles
    let raw_mesh = baked.to_mesh(false);
    assert_eq!(
        raw_mesh.triangle_count(),
        8,
        "Raw lossless mesh must have 4 quads (8 triangles)"
    );

    // DCC clean mesh (exclude_hidden_volume = true) collapses opposing faces to 2 quads (4 triangles)
    let clean_mesh = baked.to_mesh(true);
    assert_eq!(
        clean_mesh.triangle_count(),
        4,
        "DCC clean mesh must collapse opposing zero-thickness faces to 2 quads (4 triangles)"
    );

    // deduplicate_faces removes the 2 redundant back faces while preserving canonical North/West
    let removed = baked.deduplicate_faces();
    assert_eq!(
        removed, 2,
        "deduplicate_faces must remove 2 redundant back faces on cross plant"
    );
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::North));
    assert!(baked.elements[1]
        .faces
        .contains_key(&mtk_core::Direction::West));
    let after_mesh = baked.to_mesh(false);
    assert_eq!(after_mesh.triangle_count(), 4);
}

#[test]
fn test_sunflower_top_dual_texture_preserved() {
    let mut baker = mtk_model::ModelBaker::new();
    let loader = |model_id: &str| {
        if model_id == "minecraft:block/sunflower_top" {
            let json = r##"{
                "textures": {
                    "back": "minecraft:block/sunflower_back",
                    "front": "minecraft:block/sunflower_front"
                },
                "elements": [
                    {   "from": [ 9.6, -1, 1 ],
                        "to": [ 9.6, 15, 15 ],
                        "rotation": { "origin": [ 8, 8, 8 ], "axis": "z", "angle": 22.5, "rescale": true },
                        "faces": {
                            "west": { "uv": [ 0, 0, 16, 16 ], "texture": "#back" },
                            "east": { "uv": [ 0, 0, 16, 16 ], "texture": "#front" }
                        }
                    }
                ]
            }"##;
            serde_json::from_str::<mtk_model::BlockModelJson>(json).ok()
        } else {
            None
        }
    };

    let baked = baker
        .bake_blockstate("minecraft:sunflower_top", None, loader)
        .expect("Should bake sunflower_top model");

    // Since west (#back) and east (#front) have different textures, both faces are preserved!
    assert_eq!(
        baked.elements[0].faces.len(),
        2,
        "Sunflower top dual-textured face must preserve both sides"
    );
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::West));
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::East));
}

#[test]
fn test_scaffolding_baking_and_deduplicate() {
    let root = require_assets!();
    let mut baker = ModelBaker::new();
    let bs_def = read_vanilla_blockstate(&root, "minecraft:scaffolding")
        .expect("scaffolding blockstate fixture must be available via mtk-testkit");

    let mut baked = baker
        .bake_blockstate(
            "minecraft:scaffolding[bottom=false]",
            Some(&bs_def),
            vanilla_model_loader(&root),
        )
        .expect("Should bake scaffolding");

    assert_eq!(
        baked.elements.len(),
        9,
        "Scaffolding should have 9 elements"
    );
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::Up));
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::Down));

    let removed = baked.deduplicate_faces();
    assert_eq!(
        removed, 0,
        "No faces should be removed within isolated scaffolding model"
    );

    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::Up));
    assert!(baked.elements[0]
        .faces
        .contains_key(&mtk_core::Direction::Down));

    let (mesh, textures) = baked.to_mesh_with_textures(false);
    assert_eq!(mesh.face_count(), 34);
    assert!(
        textures.iter().any(|t| t.contains("scaffolding_top")),
        "Scaffolding top texture must be present!"
    );
}
#[test]
fn test_cross_emissive_coplanar_deduplication() {
    use glam::{Vec2, Vec3};
    use mtk_core::Direction;
    use mtk_model::{BakedElement, BakedFace, BakedModel};
    use std::collections::HashMap;

    // Simulate cross_emissive model with 2 elements on the exact same quad geometry:
    // Element 0: base bush, North face
    // Element 1: firefly_bush_emissive, North face
    let verts = [
        Vec3::new(0.05, 0.0, 0.5),
        Vec3::new(0.95, 0.0, 0.5),
        Vec3::new(0.95, 1.0, 0.5),
        Vec3::new(0.05, 1.0, 0.5),
    ];
    let norm = Vec3::new(0.0, 0.0, -1.0);
    let uvs = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];

    let mut el0_faces = HashMap::new();
    el0_faces.insert(
        Direction::North,
        BakedFace {
            direction: Direction::North,
            texture: "minecraft:block/firefly_bush".to_string(),
            vertices: verts,
            normal: norm,
            uvs,
            tint_index: -1,
            ..Default::default()
        },
    );

    let mut el1_faces = HashMap::new();
    el1_faces.insert(
        Direction::North,
        BakedFace {
            direction: Direction::North,
            texture: "minecraft:block/firefly_bush_emissive".to_string(),
            vertices: verts,
            normal: norm,
            uvs,
            tint_index: -1,
            ..Default::default()
        },
    );

    let mut model = BakedModel {
        block_state: "minecraft:firefly_bush".to_string(),
        elements: vec![
            BakedElement {
                from_pos: [0.8, 0.0, 8.0],
                to_pos: [15.2, 16.0, 8.0],
                faces: el0_faces,
            },
            BakedElement {
                from_pos: [0.8, 0.0, 8.0],
                to_pos: [15.2, 16.0, 8.0],
                faces: el1_faces,
            },
        ],
        obj_faces: Vec::new(),
        ..Default::default()
    };

    let removed = model.deduplicate_faces();
    assert_eq!(
        removed, 1,
        "Must deduplicate the redundant emissive companion face"
    );

    // Verify remaining face is the base texture
    let remaining_faces: Vec<_> = model
        .elements
        .iter()
        .flat_map(|e| e.faces.values())
        .collect();
    assert_eq!(remaining_faces.len(), 1);
    assert_eq!(remaining_faces[0].texture, "minecraft:block/firefly_bush");
}

#[test]
fn test_zero_thickness_plane_same_tex_culls_backface_and_diff_tex_nudges() {
    use mtk_core::Direction;

    // 1. Single zero-thickness plane with identical texture on front/back -> cull 1 back face
    let mut baker = mtk_model::ModelBaker::new();
    let same_tex_loader = |model_id: &str| {
        if model_id == "yuushya:block/poster_same" {
            let json = r##"{
                "textures": { "p": "yuushya:block/poster" },
                "elements": [{
                    "from": [0, 0, 8],
                    "to": [16, 16, 8],
                    "faces": {
                        "north": { "uv": [0, 0, 16, 16], "texture": "#p" },
                        "south": { "uv": [0, 0, 16, 16], "texture": "#p" }
                    }
                }]
            }"##;
            serde_json::from_str::<mtk_model::BlockModelJson>(json).ok()
        } else {
            None
        }
    };
    let mut same_model = baker
        .bake_blockstate("yuushya:poster_same", None, same_tex_loader)
        .unwrap();
    same_model.deduplicate_faces();
    let total_same: usize = same_model.elements.iter().map(|e| e.faces.len()).sum();
    assert_eq!(
        total_same, 1,
        "Same-texture zero-thickness opposing faces must be culled to 1 double-sided face"
    );

    // 2. Single zero-thickness plane with distinct front/back textures -> keep both, nudged apart
    let diff_tex_loader = |model_id: &str| {
        if model_id == "yuushya:block/painting_dual" {
            let json = r##"{
                "textures": { "front": "yuushya:block/art", "back": "yuushya:block/back" },
                "elements": [{
                    "from": [0, 0, 8],
                    "to": [16, 16, 8],
                    "faces": {
                        "north": { "uv": [0, 0, 16, 16], "texture": "#front" },
                        "south": { "uv": [0, 0, 16, 16], "texture": "#back" }
                    }
                }]
            }"##;
            serde_json::from_str::<mtk_model::BlockModelJson>(json).ok()
        } else {
            None
        }
    };
    let mut diff_model = baker
        .bake_blockstate("yuushya:painting_dual", None, diff_tex_loader)
        .unwrap();
    diff_model.deduplicate_faces();
    assert_eq!(diff_model.elements[0].faces.len(), 2);
    let north_z = diff_model.elements[0].faces[&Direction::North].vertices[0].z;
    let south_z = diff_model.elements[0].faces[&Direction::South].vertices[0].z;
    assert!(
        (south_z - north_z) >= 1.5e-4,
        "Distinct-texture opposing zero-thickness faces must be nudged apart (north_z={north_z}, south_z={south_z})"
    );
}

#[test]
fn test_solid_coplanar_contained_same_tex_face_removed() {
    let mut baker = mtk_model::ModelBaker::new();
    let loader = |model_id: &str| {
        if model_id == "yuushya:block/flush_boxes" {
            let json = r##"{
                "textures": { "wood": "minecraft:block/oak_planks" },
                "elements": [
                    {
                        "from": [0, 0, 0],
                        "to": [16, 16, 4],
                        "faces": {
                            "north": { "uv": [0, 0, 16, 16], "texture": "#wood" }
                        }
                    },
                    {
                        "from": [4, 4, 0],
                        "to": [12, 12, 2],
                        "faces": {
                            "north": { "uv": [4, 4, 12, 12], "texture": "#wood" }
                        }
                    }
                ]
            }"##;
            serde_json::from_str::<mtk_model::BlockModelJson>(json).ok()
        } else {
            None
        }
    };
    let mut baked = baker
        .bake_blockstate("yuushya:flush_boxes", None, loader)
        .unwrap();
    baked.deduplicate_faces();
    let remaining: usize = baked.elements.iter().map(|e| e.faces.len()).sum();
    assert_eq!(
        remaining, 1,
        "Smaller solid face completely covered by coplanar same-texture solid face must be removed"
    );
}
