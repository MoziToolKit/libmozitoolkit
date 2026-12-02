use super::{read_vanilla_blockstate, vanilla_model_loader};
use mtk_model::{BakedModel, BlockModelJson, BlockStateDefinition, ModelBaker};
use mtk_testkit::require_assets;

#[test]
fn test_stairs_blockstate_baking_and_culling() {
    let mut baker = ModelBaker::new();

    let bs_json = r##"{
        "variants": {
            "facing=east,half=bottom,shape=straight": {
                "model": "minecraft:block/oak_stairs",
                "y": 90,
                "uvlock": true
            }
        }
    }"##;

    let model_json = r##"{
        "textures": {
            "bottom": "minecraft:block/oak_planks",
            "top": "minecraft:block/oak_planks",
            "side": "minecraft:block/oak_planks"
        },
        "elements": [
            {
                "from": [0, 0, 0],
                "to": [16, 8, 16],
                "faces": {
                    "down":  { "texture": "#bottom", "cullface": "down" },
                    "up":    { "texture": "#top" },
                    "north": { "texture": "#side", "cullface": "north" },
                    "south": { "texture": "#side", "cullface": "south" },
                    "west":  { "texture": "#side", "cullface": "west" },
                    "east":  { "texture": "#side", "cullface": "east" }
                }
            },
            {
                "from": [8, 8, 0],
                "to": [16, 16, 16],
                "faces": {
                    "down":  { "texture": "#bottom" },
                    "up":    { "texture": "#top", "cullface": "up" },
                    "north": { "texture": "#side", "cullface": "north" },
                    "south": { "texture": "#side", "cullface": "south" },
                    "west":  { "texture": "#side" },
                    "east":  { "texture": "#side", "cullface": "east" }
                }
            }
        ]
    }"##;

    let def: BlockStateDefinition = serde_json::from_str(bs_json).unwrap();
    let model: BlockModelJson = serde_json::from_str(model_json).unwrap();

    let baked = baker
        .bake_blockstate(
            "minecraft:oak_stairs[facing=east,half=bottom,shape=straight]",
            Some(&def),
            |_id| Some(model.clone()),
        )
        .unwrap();

    assert!(!baked.is_cube);
    assert_eq!(baked.elements.len(), 2);

    // Unclipped mesh includes internal contact faces
    let unclipped_mesh = baked.to_mesh(false);
    assert_eq!(unclipped_mesh.face_count(), 12);

    // Clipped mesh: the contact faces (upper bottom and lower top overlap) are eliminated
    let clipped_mesh = baked.to_mesh(true);
    // Lower element top face [8..16, 8, 0..16] is fully covered by upper element,
    // and upper element bottom face [8..16, 8, 0..16] is fully covered by lower element.
    // Both contact regions should be clipped away!
    assert!(
        clipped_mesh.face_count() < unclipped_mesh.face_count(),
        "Clipped mesh faces ({}) should be fewer than unclipped ({})",
        clipped_mesh.face_count(),
        unclipped_mesh.face_count()
    );
}
#[test]
fn test_baked_model_cull_meta_serialization() {
    let mut baker = ModelBaker::new();
    let cube_json = r##"{
        "textures": { "all": "minecraft:block/stone" },
        "elements": [{
            "from": [0, 0, 0],
            "to": [16, 16, 16],
            "faces": {
                "down":  { "texture": "#all", "cullface": "down" },
                "up":    { "texture": "#all", "cullface": "up" },
                "north": { "texture": "#all", "cullface": "north" },
                "south": { "texture": "#all", "cullface": "south" },
                "west":  { "texture": "#all", "cullface": "west" },
                "east":  { "texture": "#all", "cullface": "east" }
            }
        }]
    }"##;
    let model: BlockModelJson = serde_json::from_str(cube_json).unwrap();
    let baked = baker
        .bake_blockstate("minecraft:stone", None, |_| Some(model.clone()))
        .unwrap();
    assert!(baked.cull_meta.is_some());
    let meta = baked.cull_meta.as_ref().unwrap();
    assert_eq!(meta.category, mtk_cull::CullCategory::SolidOpaque);
    assert_eq!(meta.full_face_mask, mtk_core::DirMask::ALL);

    // Test postcard roundtrip
    let mut baked = baked;
    baked.gui_light = Some(mtk_model::GuiLight::Front);
    baked.transforms.fixed = Some(mtk_model::ModelTransform {
        rotation: [0.0, 180.0, 0.0],
        translation: [0.0, 0.0, 0.0],
        scale: [0.5, 0.5, 0.5],
    });

    let bin = postcard::to_allocvec(&baked).unwrap();
    let deserialized: BakedModel = postcard::from_bytes(&bin).unwrap();
    assert!(deserialized.cull_meta.is_some());
    let des_meta = deserialized.cull_meta.unwrap();
    assert_eq!(des_meta.category, mtk_cull::CullCategory::SolidOpaque);
    assert_eq!(des_meta.full_face_mask, mtk_core::DirMask::ALL);
    assert_eq!(deserialized.gui_light, Some(mtk_model::GuiLight::Front));
    assert_eq!(
        deserialized.transforms.fixed,
        Some(mtk_model::ModelTransform {
            rotation: [0.0, 180.0, 0.0],
            translation: [0.0, 0.0, 0.0],
            scale: [0.5, 0.5, 0.5],
        })
    );
}

#[test]
fn test_baked_model_atlas_uv_remapping() {
    let mut baker = ModelBaker::new();
    let cube_json = r##"{
        "textures": { "all": "minecraft:block/stone" },
        "elements": [{
            "from": [0, 0, 0],
            "to": [16, 16, 16],
            "faces": {
                "up": { "texture": "#all", "cullface": "up" }
            }
        }]
    }"##;
    let model: BlockModelJson = serde_json::from_str(cube_json).unwrap();
    let mut baked = baker
        .bake_blockstate("minecraft:stone", None, |_| Some(model.clone()))
        .unwrap();

    // Before remapping: atlas_uvs is None
    let up_face = baked.elements[0]
        .faces
        .get(&mtk_core::Direction::Up)
        .unwrap();
    assert!(up_face.atlas_uvs.is_none());

    // Remap to atlas: bounds [0.25, 0.5, 0.5, 0.75], chunk_id 1, texture_id 42
    baked.remap_to_atlas_with(|tex| {
        if tex == "minecraft:block/stone" {
            Some(([0.25, 0.5, 0.5, 0.75], 1, 42))
        } else {
            None
        }
    });

    let remapped_face = baked.elements[0]
        .faces
        .get(&mtk_core::Direction::Up)
        .unwrap();
    assert!(remapped_face.atlas_uvs.is_some());
    assert_eq!(remapped_face.atlas_chunk_id, Some(1));
    assert_eq!(remapped_face.atlas_texture_id, Some(42));

    let uvs = remapped_face.atlas_uvs.unwrap();
    // Verify UV values are strictly in [0.25..0.5] and [0.5..0.75]
    for uv in &uvs {
        assert!(uv.x >= 0.25 && uv.x <= 0.5);
        assert!(uv.y >= 0.5 && uv.y <= 0.75);
    }

    // Test postcard roundtrip serialization
    let bin = postcard::to_allocvec(&baked).unwrap();
    let deserialized: BakedModel = postcard::from_bytes(&bin).unwrap();
    let des_face = deserialized.elements[0]
        .faces
        .get(&mtk_core::Direction::Up)
        .unwrap();
    assert_eq!(des_face.atlas_uvs, Some(uvs));
    assert_eq!(des_face.atlas_chunk_id, Some(1));
    assert_eq!(des_face.atlas_texture_id, Some(42));
}

#[test]
fn test_baked_model_six_direction_bucketing() {
    use mtk_core::Direction;

    let mut baker = ModelBaker::new();

    let complex_json = r##"{
        "textures": {
            "top": "minecraft:block/stone",
            "bottom": "minecraft:block/dirt",
            "rod": "minecraft:block/iron_block"
        },
        "elements": [
            {
                "from": [0, 0, 0],
                "to": [16, 8, 16],
                "faces": {
                    "down": { "texture": "#bottom", "cullface": "down" },
                    "up": { "texture": "#top", "cullface": "up" },
                    "north": { "texture": "#rod" }
                }
            },
            {
                "from": [0, 8, 0],
                "to": [8, 16, 16],
                "faces": {
                    "up": { "texture": "#top", "cullface": "up" }
                }
            }
        ]
    }"##;
    let model: BlockModelJson = serde_json::from_str(complex_json).unwrap();
    let baked = baker
        .bake_blockstate("minecraft:custom_stairs", None, |_| Some(model.clone()))
        .unwrap();

    // Verify bucketing
    // Up has 2 faces (one from elem 0, one from elem 1)
    let up_bucket = &baked.culled_faces[Direction::Up.to_index()];
    assert_eq!(up_bucket.len(), 2, "Up bucket must contain 2 culled faces");

    // Down has 1 face
    let down_bucket = &baked.culled_faces[Direction::Down.to_index()];
    assert_eq!(
        down_bucket.len(),
        1,
        "Down bucket must contain 1 culled face"
    );

    // South, West, East have 0 faces
    assert_eq!(baked.culled_faces[Direction::South.to_index()].len(), 0);
    assert_eq!(baked.culled_faces[Direction::West.to_index()].len(), 0);
    assert_eq!(baked.culled_faces[Direction::East.to_index()].len(), 0);

    // North has cullface == None, so it must be in unculled_faces
    assert_eq!(
        baked.unculled_faces.len(),
        1,
        "North face without cullface must be in unculled_faces"
    );
    assert_eq!(baked.unculled_faces[0].direction, Direction::North);

    // Test postcard roundtrip serialization preserving face buckets
    let bin = postcard::to_allocvec(&baked).unwrap();
    let deserialized: BakedModel = postcard::from_bytes(&bin).unwrap();
    assert_eq!(deserialized.culled_faces[Direction::Up.to_index()].len(), 2);
    assert_eq!(
        deserialized.culled_faces[Direction::Down.to_index()].len(),
        1
    );
    assert_eq!(deserialized.unculled_faces.len(), 1);
}

#[test]
fn test_bedrock_culling_metadata_distinct_from_bed() {
    let mut baker = mtk_model::ModelBaker::new();

    // Bedrock should bake as a standard 16x16x16 cube
    let cube_loader = |_: &str| {
        let json = r##"{
            "textures": { "all": "minecraft:block/bedrock" },
            "elements": [
                {
                    "from": [0, 0, 0],
                    "to": [16, 16, 16],
                    "faces": {
                        "down":  { "texture": "#all", "cullface": "down" },
                        "up":    { "texture": "#all", "cullface": "up" },
                        "north": { "texture": "#all", "cullface": "north" },
                        "south": { "texture": "#all", "cullface": "south" },
                        "west":  { "texture": "#all", "cullface": "west" },
                        "east":  { "texture": "#all", "cullface": "east" }
                    }
                }
            ]
        }"##;
        serde_json::from_str::<BlockModelJson>(json).ok()
    };

    let bedrock = baker
        .bake_blockstate("minecraft:bedrock", None, cube_loader)
        .expect("Should bake bedrock");

    assert!(bedrock.is_cube, "Bedrock must be recognized as a cube");
    assert!(bedrock.is_opaque, "Bedrock must be recognized as opaque");

    let cull_meta = bedrock
        .cull_meta
        .as_ref()
        .expect("Bedrock must have cull_meta");
    assert_eq!(
        cull_meta.category,
        mtk_cull::CullCategory::SolidOpaque,
        "Bedrock category must be SolidOpaque, NOT GlassTranslucent or PartialShape"
    );
    assert!(
        cull_meta.is_full_cube,
        "Bedrock must be full cube in cull meta"
    );
    assert!(cull_meta.is_opaque, "Bedrock must be opaque in cull meta");
    assert_eq!(
        cull_meta.full_face_mask,
        mtk_core::DirMask::ALL,
        "Bedrock full_face_mask must cover all 6 faces"
    );

    // Conversely, verify red bed is NOT SolidOpaque
    let empty_loader = |_: &str| None;
    let bed = baker
        .bake_blockstate(
            "minecraft:red_bed[facing=north,part=foot]",
            None,
            empty_loader,
        )
        .expect("Should bake red bed");

    assert!(!bed.is_cube, "Bed must NOT be a full cube");
    assert!(!bed.is_opaque, "Bed must NOT be opaque");
    let bed_cull_meta = bed.cull_meta.as_ref().expect("Bed must have cull_meta");
    assert_ne!(
        bed_cull_meta.category,
        mtk_cull::CullCategory::SolidOpaque,
        "Bed category must NOT be SolidOpaque"
    );
}
#[test]
fn test_texture_alpha_dynamic_cull_meta_update() {
    let root = require_assets!();
    let mut baker = ModelBaker::new();
    let loader = vanilla_model_loader(&root);

    if let Some(bs_def) = read_vanilla_blockstate(&root, "minecraft:stone") {
        let mut stone = baker
            .bake_blockstate("minecraft:stone", Some(&bs_def), &loader)
            .expect("Should bake stone");

        // 1. Initial state without atlas: stone is fully opaque full cube
        assert!(stone.is_cube);
        assert!(stone.is_opaque);
        let meta_before = stone.get_or_compute_cull_meta();
        assert!(meta_before.is_opaque);
        assert_eq!(meta_before.full_face_mask, mtk_core::DirMask::ALL);

        // 2. Atlas reports texture has cutout/transparency (e.g. custom texture pack):
        stone.update_cull_meta_with_atlas(|_tex| {
            Some(false) // transparent / cutout
        });

        // 3. After atlas update: opacity and full_face_mask must be cleared!
        assert!(!stone.is_opaque, "Model must transition to non-opaque");
        let meta_after = stone.get_or_compute_cull_meta();
        assert!(!meta_after.is_opaque);
        assert_eq!(
            meta_after.full_face_mask,
            mtk_core::DirMask::empty(),
            "Full face mask must be empty to prevent culling adjacent faces"
        );
    }
}
