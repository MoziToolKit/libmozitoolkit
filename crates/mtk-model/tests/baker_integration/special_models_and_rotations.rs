use super::{read_vanilla_blockstate, vanilla_model_loader};
use mtk_model::{BlockModelJson, BlockStateDefinition, ModelBaker};
use mtk_testkit::{require_assets, require_real_assets};

#[test]
fn test_builtin_blockbench_json_models() {
    use mtk_model::BuiltinModelRegistry;

    let test_model_ids = [
        "minecraft:block/chest",
        "minecraft:block/chest_left",
        "minecraft:block/chest_right",
        "minecraft:block/trapped_chest",
        "minecraft:block/ender_chest",
        "minecraft:block/shulker_box",
        "minecraft:block/skull",
        "minecraft:block/skull_wall",
        "minecraft:block/dragon_head",
        "minecraft:block/piglin_head",
        "minecraft:block/end_portal",
        "minecraft:block/decorated_pot",
    ];

    for model_id in test_model_ids {
        let model = BuiltinModelRegistry::get_builtin_model_by_id(model_id)
            .unwrap_or_else(|| panic!("Builtin model {} must exist", model_id));
        assert!(
            model.elements.is_some() && !model.elements.as_ref().unwrap().is_empty(),
            "Model {} must have elements",
            model_id
        );
    }

    let mut baker = ModelBaker::new();
    let empty_loader = |_: &str| None;

    // Test baking double chests (left and right)
    let chest_left = baker
        .bake_blockstate(
            "minecraft:chest[facing=south,type=left]",
            None,
            empty_loader,
        )
        .expect("Left chest should bake");
    assert_eq!(chest_left.elements.len(), 3);

    let chest_right = baker
        .bake_blockstate(
            "minecraft:chest[facing=south,type=right]",
            None,
            empty_loader,
        )
        .expect("Right chest should bake");
    assert_eq!(chest_right.elements.len(), 3);

    // Bell geometry is not builtin: 26.2 ships `bell_floor`/`bell_ceiling`/`bell_wall`/
    // `bell_between_walls` with real elements, so the pack supplies it (covered by the
    // real-asset suite).
}
#[test]
fn test_vault_and_spawner_inverted_elements() {
    let root = require_assets!();
    let mut baker = ModelBaker::new();
    let loader = vanilla_model_loader(&root);

    // 1. Spawner: 2 elements (outer + inner cage), total 12 faces
    if let Some(bs_def) = read_vanilla_blockstate(&root, "minecraft:spawner") {
        let mut spawner = baker
            .bake_blockstate("minecraft:spawner", Some(&bs_def), &loader)
            .expect("Should bake spawner");

        assert_eq!(spawner.elements.len(), 2, "Spawner should have 2 elements");
        assert!(
            spawner.elements[1].is_inverted(),
            "Inner cage element must be detected as inverted"
        );

        let removed = spawner.deduplicate_faces();
        assert_eq!(
            removed, 0,
            "Deduplicate faces must not remove inverted cage faces"
        );

        let (mesh, textures) = spawner.to_mesh_with_textures(true);
        assert_eq!(
            mesh.face_count(),
            12,
            "Spawner mesh must have all 12 faces (6 outer + 6 inner)"
        );
        assert!(textures.iter().any(|t| t.contains("spawner")));

        // Cull metadata validation: spawner must never occlude adjacent blocks
        assert!(
            !spawner.is_opaque,
            "Spawner must not be marked as solid opaque"
        );
        let meta = spawner.get_or_compute_cull_meta();
        assert!(!meta.is_opaque, "Spawner cull meta must not be opaque");
        assert_eq!(
            meta.full_face_mask,
            mtk_core::DirMask::empty(),
            "Spawner must have empty full_face_mask so adjacent blocks do not cull their contacting faces"
        );
    }

    // 2. Vault: Element 0 (outer box) + Element 1 (inner cage), top face must be preserved
    if let Some(bs_def) = read_vanilla_blockstate(&root, "minecraft:vault") {
        let mut vault = baker
            .bake_blockstate(
                "minecraft:vault[facing=north,vault_state=inactive,ominous=false]",
                Some(&bs_def),
                &loader,
            )
            .expect("Should bake vault");

        assert_eq!(vault.elements.len(), 2, "Vault should have 2 elements");
        assert!(
            vault.elements[1].is_inverted(),
            "Cage inverted faces must be detected as inverted"
        );

        vault.deduplicate_faces();

        let (mesh, textures) = vault.to_mesh_with_textures(true);
        assert!(
            mesh.face_count() >= 7,
            "Vault mesh must retain both outer and inner faces (got {})",
            mesh.face_count()
        );

        // Check that at least one face has normal pointing UP (0, 1, 0)
        let has_up_normal = mesh.normals.iter().any(|n| n[1] > 0.99);
        assert!(
            has_up_normal,
            "Vault top face with normal (0, 1, 0) must be preserved!"
        );
        assert!(
            textures.iter().any(|t| t.contains("vault_top")),
            "vault_top texture must be present!"
        );
    }
}

#[test]
fn test_heavy_core_texture_resolution() {
    let root = require_assets!();
    let mut baker = ModelBaker::new();
    let loader = vanilla_model_loader(&root);

    if let Some(bs_def) = read_vanilla_blockstate(&root, "minecraft:heavy_core") {
        let hc = baker
            .bake_blockstate("minecraft:heavy_core", Some(&bs_def), &loader)
            .expect("Should bake heavy_core");

        let (mesh, textures) = hc.to_mesh_with_textures(true);
        assert_eq!(mesh.face_count(), 6, "Heavy core should have 6 faces");
        assert_eq!(
            textures,
            vec!["minecraft:block/heavy_core".to_string()],
            "Heavy core must resolve 'all' to 'minecraft:block/heavy_core'"
        );
    }
}

/// Vanilla element rotations come in two shapes; both must parse and bake.
///
/// `block/template_hanging_sign_rot_3.json` uses the three-axis Euler form
/// (`{"x": 180, "y": -67.5, "z": -180, "origin": [...]}`), which used to make the entire model
/// JSON fail to deserialize and silently drop every hanging-sign variant.
#[test]
fn element_rotation_accepts_single_axis_and_euler_forms() {
    use mtk_model::{RotationJson, RotationValue};

    let single: RotationJson =
        serde_json::from_str(r#"{"origin": [8, 8, 8], "axis": "y", "angle": -22.5}"#)
            .expect("single-axis rotation must parse");
    assert_eq!(single.single_axis(), Some(("y", -22.5)));
    assert!(single.euler().is_none());

    let euler: RotationJson =
        serde_json::from_str(r#"{"origin": [8, 0, 8], "x": 180, "y": -67.5, "z": -180}"#)
            .expect("euler rotation must parse");
    assert_eq!(euler.euler(), Some((180.0, -67.5, -180.0)));
    assert!(euler.single_axis().is_none());
    assert!(matches!(euler.value, RotationValue::Euler { .. }));
}

#[test]
fn vanilla_euler_rotation_model_parses_and_bakes() {
    let Some(root) = mtk_testkit::assets_root() else {
        eprintln!("[mtk] skipping: no vanilla assets");
        return;
    };
    let path = root.join("assets/minecraft/models/block/template_hanging_sign_rot_3.json");
    if !path.is_file() {
        eprintln!("[mtk] skipping: {} not present", path.display());
        return;
    }
    let bytes = std::fs::read(&path).expect("read model");
    let model: mtk_model::BlockModelJson =
        serde_json::from_slice(&bytes).expect("hanging sign template must parse");

    let elements = model.elements.as_ref().expect("elements");
    assert!(!elements.is_empty());
    let rotated = elements
        .iter()
        .filter_map(|element| element.rotation.as_ref())
        .filter(|rotation| rotation.euler().is_some())
        .count();
    assert!(
        rotated > 0,
        "template is expected to use Euler rotations, found none"
    );
}

/// Real-asset guard: hanging signs use the Euler element rotation form, so they only bake once
/// the parser understands it. Before that fix every `template_hanging_sign_rot_*` model failed
/// to parse and the block silently produced no geometry.
#[test]
fn vanilla_hanging_sign_bakes_with_euler_rotations() {
    let root = require_real_assets!();
    let blockstate = "minecraft:oak_hanging_sign[facing=north,rotation=0,waterlogged=false]";
    let def = read_vanilla_blockstate(&root, "oak_hanging_sign");
    let loader = vanilla_model_loader(&root);

    let mut baker = ModelBaker::new();
    let baked = baker
        .bake_blockstate(blockstate, def.as_ref(), loader)
        .expect("hanging sign must bake");

    assert!(
        !baked.elements.is_empty(),
        "hanging sign must produce elements, got none"
    );
    let mesh = baked.to_mesh(false);
    assert!(
        mesh.face_count() > 0,
        "hanging sign mesh must have faces, got {}",
        mesh.face_count()
    );
}

#[test]
fn empty_placeholder_entity_block_model_is_non_occluding() {
    use mtk_core::DirMask;
    use mtk_cull::CullCategory;

    // Mimics modded Java-rendered BlockEntity blocks such as `yuushya:showblock` -> `yuushya:block/blank`
    // whose JSON model only inherits `minecraft:block/block` and defines `textures.particle` with no `elements`.
    let bs_json = r#"{ "variants": { "": { "model": "yuushya:block/blank" } } }"#;
    let def: BlockStateDefinition = serde_json::from_str(bs_json).unwrap();
    let blank_json = r#"{
        "parent": "minecraft:block/block",
        "textures": { "particle": "yuushya:block/pt" },
        "ambientocclusion": false
    }"#;
    let blank_model: BlockModelJson = serde_json::from_str(blank_json).unwrap();
    let parent_block: BlockModelJson = serde_json::from_str(r#"{ "gui_light": "side" }"#).unwrap();

    let mut baker = ModelBaker::new();
    let baked = baker
        .bake_blockstate("yuushya:showblock", Some(&def), |id| match id {
            "yuushya:block/blank" => Some(blank_model.clone()),
            "minecraft:block/block" | "block/block" => Some(parent_block.clone()),
            _ => None,
        })
        .expect("empty placeholder model must bake cleanly");

    assert!(baked.elements.is_empty());
    assert!(!baked.is_cube);
    assert!(
        !baked.is_opaque,
        "empty placeholder model must not be opaque"
    );

    let meta = baked
        .cull_meta
        .as_ref()
        .expect("baked model must include cull_meta");
    assert!(!meta.is_full_cube);
    assert!(!meta.is_opaque);
    assert!(meta.has_baked_model);
    assert_eq!(meta.category, CullCategory::PartialShape);
    assert_eq!(meta.full_face_mask, DirMask::empty());
    assert_eq!(meta.empty_face_mask, DirMask::ALL);

    // Also verify recomputing cull_meta via get_or_compute_cull_meta() agrees.
    let mut no_meta_baked = baked.clone();
    no_meta_baked.cull_meta = None;
    let recomputed = no_meta_baked.get_or_compute_cull_meta();
    assert!(!recomputed.is_full_cube);
    assert!(!recomputed.is_opaque);
    assert_eq!(recomputed.full_face_mask, DirMask::empty());
    assert_eq!(recomputed.empty_face_mask, DirMask::ALL);
}
