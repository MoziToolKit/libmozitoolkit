use mtk_core::Direction;
use mtk_model::ModelBaker;

#[test]
fn test_builtin_chest_fallback_and_uvs() {
    let mut baker = mtk_model::ModelBaker::new();

    // Chest with no model elements in loader -> should fallback to builtin chest model
    let empty_loader = |_: &str| None;
    let chest_model = baker
        .bake_blockstate(
            "minecraft:chest[facing=north,type=single]",
            None,
            empty_loader,
        )
        .expect("Should bake chest using builtin model");

    assert!(
        !chest_model.elements.is_empty(),
        "Chest should have builtin elements"
    );
    assert!(
        chest_model.elements.len() >= 3,
        "Single chest should have base, lid, and latch"
    );

    // Left double chest baked with same baker must resolve to normal_left, not cached single chest
    let chest_left = baker
        .bake_blockstate(
            "minecraft:chest[facing=north,type=left]",
            None,
            empty_loader,
        )
        .expect("Should bake left chest using builtin model");
    assert!(
        chest_left
            .elements
            .iter()
            .any(|e| { e.faces.values().any(|f| f.texture.contains("normal_left")) }),
        "Left chest must resolve to normal_left texture"
    );

    // Test Chest UV correctness (top of lid and base floor)
    let chest_lid = &chest_model.elements[1];
    let lid_up = chest_lid
        .faces
        .get(&Direction::Up)
        .expect("Lid should have Up face");
    // The lid-top panel sits at u 0.21875..0.4375 of the 64px sheet. (This is the y-up mapping:
    // the client's `ModelPart` space is y-down, so its up/down panels swap when a box is flipped
    // onto the block-model grid — verified visually against the client.)
    assert!(
        lid_up.uv_bounds[0] >= 0.2 && lid_up.uv_bounds[2] <= 0.5,
        "Lid up face should map to outside top, got {:?}",
        lid_up.uv_bounds
    );

    // Double chest left and right
    let left_chest = baker
        .bake_blockstate(
            "minecraft:chest[facing=north,type=left]",
            None,
            empty_loader,
        )
        .expect("Should bake left chest");
    let left_bottom = &left_chest.elements[0];
    let left_west = left_bottom
        .faces
        .get(&Direction::West)
        .expect("Left chest should have West face");
    assert!(
        left_west.uv_bounds[0] <= 0.05,
        "Left chest West face should be solid outer texture"
    );

    let right_chest = baker
        .bake_blockstate(
            "minecraft:chest[facing=north,type=right]",
            None,
            empty_loader,
        )
        .expect("Should bake right chest");
    let right_bottom = &right_chest.elements[0];
    let right_east = right_bottom
        .faces
        .get(&Direction::East)
        .expect("Right chest should have East face");
    assert!(
        right_east.uv_bounds[0] >= 0.4,
        "Right chest East face should be solid outer texture"
    );
}

#[test]
fn test_builtin_models_coverage() {
    let mut baker = mtk_model::ModelBaker::new();
    let empty_loader = |_: &str| None;

    // Chest
    let chest = baker
        .bake_blockstate(
            "minecraft:chest[facing=north,type=single]",
            None,
            empty_loader,
        )
        .expect("Should bake chest");
    assert!(!chest.elements.is_empty(), "Chest should have elements");

    // Shulker box
    let shulker = baker
        .bake_blockstate("minecraft:shulker_box[facing=up]", None, empty_loader)
        .expect("Should bake shulker box");
    assert!(
        !shulker.elements.is_empty(),
        "Shulker box should have elements"
    );

    // Decorated pot
    let pot = baker
        .bake_blockstate("minecraft:decorated_pot[facing=north]", None, empty_loader)
        .expect("Should bake decorated pot");
    assert!(
        !pot.elements.is_empty(),
        "Decorated pot should have elements"
    );

    // Dragon head
    let dragon_head = baker
        .bake_blockstate("minecraft:dragon_head[rotation=0]", None, empty_loader)
        .expect("Should bake dragon head");
    assert!(
        !dragon_head.elements.is_empty(),
        "Dragon head should have elements"
    );

    // Skull
    let skull = baker
        .bake_blockstate("minecraft:skeleton_skull[rotation=0]", None, empty_loader)
        .expect("Should bake skull");
    assert!(!skull.elements.is_empty(), "Skull should have elements");

    // End portal
    let end_portal = baker
        .bake_blockstate("minecraft:end_portal", None, empty_loader)
        .expect("Should bake end portal");
    assert!(
        !end_portal.elements.is_empty(),
        "End portal should have elements"
    );
}
#[test]
fn test_end_portal_gateway_conduit_and_banner_builtins() {
    let mut baker = ModelBaker::new();
    let empty_loader = |_: &str| -> Option<mtk_model::BlockModelJson> { None };

    // 1. End Portal
    let ep = baker
        .bake_blockstate("minecraft:end_portal", None, empty_loader)
        .expect("Should bake end_portal builtin");
    assert!(ep.is_emissive, "End portal must be emissive");
    let (ep_mesh, ep_tex) = ep.to_mesh_with_textures(false);
    assert_eq!(
        ep_mesh.face_count(),
        1,
        "End portal should have 1 upward face"
    );
    assert_eq!(
        ep_tex,
        vec!["minecraft:entity/end_portal/end_portal".to_string()]
    );
    assert!(
        ep_mesh.normals.iter().all(|n| n[1] > 0.99),
        "End portal normal must face Up (0, 1, 0)"
    );

    // 2. End Gateway
    let eg = baker
        .bake_blockstate("minecraft:end_gateway", None, empty_loader)
        .expect("Should bake end_gateway builtin");
    assert!(eg.is_emissive, "End gateway must be emissive");
    let (eg_mesh, eg_tex) = eg.to_mesh_with_textures(false);
    assert_eq!(
        eg_mesh.face_count(),
        6,
        "End gateway should have 6 cube faces"
    );
    assert_eq!(
        eg_tex,
        vec!["minecraft:entity/end_portal/end_portal".to_string()]
    );

    // 3. Conduit
    let conduit = baker
        .bake_blockstate("minecraft:conduit", None, empty_loader)
        .expect("Should bake conduit builtin");
    assert!(conduit.is_emissive, "Conduit must be emissive");
    let (cd_mesh, cd_tex) = conduit.to_mesh_with_textures(false);
    assert_eq!(cd_mesh.face_count(), 6, "Conduit should have 6 faces");
    assert_eq!(cd_tex, vec!["minecraft:entity/conduit/base".to_string()]);

    // 4. Banner (standing)
    let standing_banner = baker
        .bake_blockstate("minecraft:black_banner[rotation=4]", None, empty_loader)
        .expect("Should bake standing banner builtin");
    let (sb_mesh, sb_tex) = standing_banner.to_mesh_with_textures(false);
    assert!(
        sb_mesh.face_count() >= 12,
        "Standing banner must have pole, crossbar, and cloth faces (got {})",
        sb_mesh.face_count()
    );
    assert!(sb_tex.contains(&"minecraft:entity/banner/banner_base".to_string()));
    // Verify all banner UV coordinates are properly bounded in [0.0, 1.0]
    for uv in &sb_mesh.uvs {
        assert!(
            uv[0] >= -1e-4 && uv[0] <= 1.0 + 1e-4,
            "Standing banner U coordinate out of bounds: {}",
            uv[0]
        );
        assert!(
            uv[1] >= -1e-4 && uv[1] <= 1.0 + 1e-4,
            "Standing banner V coordinate out of bounds: {}",
            uv[1]
        );
    }

    // 5. Wall Banner
    let wall_banner = baker
        .bake_blockstate(
            "minecraft:red_wall_banner[facing=north]",
            None,
            empty_loader,
        )
        .expect("Should bake wall banner builtin");
    let (wb_mesh, wb_tex) = wall_banner.to_mesh_with_textures(false);
    assert!(
        wb_mesh.face_count() >= 10,
        "Wall banner must have crossbar and cloth faces (got {})",
        wb_mesh.face_count()
    );
    assert!(wb_tex.contains(&"minecraft:entity/banner/banner_base".to_string()));
    for uv in &wb_mesh.uvs {
        assert!(
            uv[0] >= -1e-4 && uv[0] <= 1.0 + 1e-4,
            "Wall banner U coordinate out of bounds: {}",
            uv[0]
        );
        assert!(
            uv[1] >= -1e-4 && uv[1] <= 1.0 + 1e-4,
            "Wall banner V coordinate out of bounds: {}",
            uv[1]
        );
    }
    assert!(wb_tex.contains(&"minecraft:banner/red".to_string()));

    // 5.1 Standing banner with BlockEntityData (patterned)
    let banner_entity = mtk_model::BlockEntityData::new_banner(
        "white",
        vec![("stripe_top", "blue"), ("flower", "red")],
    );
    let patterned_banner = baker
        .bake_blockstate_with_entity(
            "minecraft:white_banner[rotation=0]",
            Some(&banner_entity),
            None,
            empty_loader,
        )
        .expect("Should bake patterned banner");
    let (_, pat_tex) = patterned_banner.to_mesh_with_textures(false);
    assert!(pat_tex.contains(&"minecraft:banner/white+stripe_top#blue+flower#red".to_string()));

    // 6. Decorated Pot
    let pot_model = baker
        .bake_blockstate("minecraft:decorated_pot[facing=north]", None, empty_loader)
        .expect("Should bake decorated pot builtin");
    let (pot_mesh, pot_tex) = pot_model.to_mesh_with_textures(false);
    assert!(
        pot_mesh.face_count() >= 16,
        "Decorated pot must have body and neck faces (got {})",
        pot_mesh.face_count()
    );
    assert!(pot_tex.contains(&"minecraft:entity/decorated_pot/decorated_pot_side".to_string()));
    assert!(pot_tex.contains(&"minecraft:entity/decorated_pot/decorated_pot_base".to_string()));

    // 6.1 Decorated Pot with RFC v3.2 Sherds BlockEntityData
    let pot_entity = mtk_model::BlockEntityData::DecoratedPot {
        sherds: [
            Some("minecraft:angler_pottery_sherd".to_string()), // back
            None,                                               // left (blank brick)
            Some("miner".to_string()),                          // right
            Some("blade_pottery_sherd".to_string()),            // front
        ],
    };
    let decorated_model = baker
        .bake_blockstate_with_entity(
            "minecraft:decorated_pot[facing=north]",
            Some(&pot_entity),
            None,
            empty_loader,
        )
        .expect("Should bake decorated pot with BlockEntityData");
    let (dec_mesh, dec_tex) = decorated_model.to_mesh_with_textures(false);
    assert_eq!(dec_mesh.face_count(), pot_mesh.face_count());
    assert!(dec_tex.contains(&"minecraft:entity/decorated_pot/angler_pottery_pattern".to_string()));
    assert!(dec_tex.contains(&"minecraft:entity/decorated_pot/miner_pottery_pattern".to_string()));
    assert!(dec_tex.contains(&"minecraft:entity/decorated_pot/blade_pottery_pattern".to_string()));
    assert!(dec_tex.contains(&"minecraft:entity/decorated_pot/decorated_pot_side".to_string()));
    assert!(dec_tex.contains(&"minecraft:entity/decorated_pot/decorated_pot_base".to_string()));
    // 6.2 Verify directional textures on sides match vanilla DecoratedPotRenderer
    // facing=north: South (+Z) is front (blade), North (-Z) is back (angler),
    // West (-X) is left (side), East (+X) is right (miner).
    let pot_body = decorated_model
        .elements
        .iter()
        .find(|el| {
            (el.from_pos[0] - 1.0).abs() < 1e-3 || (el.from_pos[0] - 1.0 / 16.0).abs() < 1e-3
        })
        .expect("Pot body element must exist");

    let north_face = pot_body
        .faces
        .get(&mtk_core::Direction::North)
        .expect("North face exists");
    assert!(
        north_face.texture.contains("angler_pottery_pattern"),
        "North face must be back pattern (angler), got {}",
        north_face.texture
    );

    let south_face = pot_body
        .faces
        .get(&mtk_core::Direction::South)
        .expect("South face exists");
    assert!(
        south_face.texture.contains("blade_pottery_pattern"),
        "South face must be front pattern (blade), got {}",
        south_face.texture
    );

    let west_face = pot_body
        .faces
        .get(&mtk_core::Direction::West)
        .expect("West face exists");
    assert!(
        west_face.texture.contains("decorated_pot_side"),
        "West face must be left pattern (default side), got {}",
        west_face.texture
    );

    let east_face = pot_body
        .faces
        .get(&mtk_core::Direction::East)
        .expect("East face exists");
    assert!(
        east_face.texture.contains("miner_pottery_pattern"),
        "East face must be right pattern (miner), got {}",
        east_face.texture
    );

    // Verify top and bottom UV assignment
    let top_face = pot_body
        .faces
        .get(&mtk_core::Direction::Up)
        .expect("Up face exists");
    // uvs: [North-West, South-West, South-East, North-East]
    assert!((top_face.uvs[0].x - 7.0 / 16.0).abs() < 1e-4);
    assert!((top_face.uvs[0].y - 13.5 / 16.0).abs() < 1e-4);
    assert!((top_face.uvs[1].x - 7.0 / 16.0).abs() < 1e-4);
    assert!((top_face.uvs[1].y - 6.5 / 16.0).abs() < 1e-4);
    assert!((top_face.uvs[2].x - 14.0 / 16.0).abs() < 1e-4);
    assert!((top_face.uvs[2].y - 6.5 / 16.0).abs() < 1e-4);
    assert!((top_face.uvs[3].x - 14.0 / 16.0).abs() < 1e-4);
    assert!((top_face.uvs[3].y - 13.5 / 16.0).abs() < 1e-4);

    let down_face = pot_body
        .faces
        .get(&mtk_core::Direction::Down)
        .expect("Down face exists");
    assert!((down_face.uvs[0].x - 0.0 / 16.0).abs() < 1e-4);
    assert!((down_face.uvs[0].y - 6.5 / 16.0).abs() < 1e-4);
    assert!((down_face.uvs[1].x - 0.0 / 16.0).abs() < 1e-4);
    assert!((down_face.uvs[1].y - 13.5 / 16.0).abs() < 1e-4);
    assert!((down_face.uvs[2].x - 7.0 / 16.0).abs() < 1e-4);
    assert!((down_face.uvs[2].y - 13.5 / 16.0).abs() < 1e-4);
    assert!((down_face.uvs[3].x - 7.0 / 16.0).abs() < 1e-4);
    assert!((down_face.uvs[3].y - 6.5 / 16.0).abs() < 1e-4);

    // Verify decorated pot neck (Y in [16/16, 17/16]) and rim (Y in [17/16, 20/16])
    let max_y = pot_mesh
        .positions
        .iter()
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (max_y - 20.0 / 16.0).abs() < 1e-3,
        "Decorated pot rim top must be at Y=20/16 = 1.25 (got {})",
        max_y
    );
}

#[test]
fn test_dragon_and_piglin_head_geometry() {
    let mut baker = mtk_model::ModelBaker::new();
    let empty_loader = |_: &str| None;

    // 1. Dragon Head
    let dragon = baker
        .bake_blockstate("minecraft:dragon_head[rotation=0]", None, empty_loader)
        .expect("Should bake dragon head");
    let (dragon_mesh, dragon_tex) = dragon.to_mesh_with_textures(false);
    assert!(
        !dragon_mesh.positions.is_empty(),
        "Dragon mesh should have vertices"
    );
    assert!(dragon_tex.contains(&"minecraft:entity/enderdragon/dragon".to_string()));

    // 2. Piglin Head
    let piglin = baker
        .bake_blockstate("minecraft:piglin_head[rotation=0]", None, empty_loader)
        .expect("Should bake piglin head");
    let (piglin_mesh, piglin_tex) = piglin.to_mesh_with_textures(false);
    assert!(
        !piglin_mesh.positions.is_empty(),
        "Piglin mesh should have vertices"
    );
    assert!(piglin_tex.contains(&"minecraft:entity/piglin/piglin".to_string()));

    // Verify ears tilt outward beyond the head's lateral boundary:
    // Head width is [3..13] / 16 = [0.1875..0.8125].
    // Rotated ears tilt outward: max_x > 13.0/16 and min_x < 3.0/16.
    let min_x = piglin_mesh
        .positions
        .iter()
        .map(|p| p[0])
        .fold(f32::INFINITY, f32::min);
    let max_x = piglin_mesh
        .positions
        .iter()
        .map(|p| p[0])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        min_x < 3.0 / 16.0 - 0.05,
        "Piglin ear must tilt outward past West boundary (min_x = {})",
        min_x
    );
    assert!(
        max_x > 13.0 / 16.0 + 0.05,
        "Piglin ear must tilt outward past East boundary (max_x = {})",
        max_x
    );
}
