//! Snapshots the builtin block-model output.
//!
//! The generators were converted family by family from the definition interpreter that used to
//! serve them (see `docs/archive/review-2026-11/MIEX_REMOVAL_PLAN.md`), so this snapshot is the visual reference the
//! conversion was verified against.
//!
//! Chest, skull, shulker box, banner, bell, and conduit entries were corrected against vanilla
//! `ModelPart.Cube` + `BlockEntityRenderer` transforms (e.g., descending V on `down` faces for
//! Y-flipped renderers, non-Y-flipped UVs for bell and conduit, and mirrored/unswapped UVs for
//! dragon and piglin heads).

use mtk_core::Direction;
use mtk_model::{BlockModelJson, BlockState, BuiltinModelRegistry, ModelBaker};

#[test]
fn builtin_models_match_the_snapshot() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/builtin_models_golden.json"
    );
    let golden: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture).expect("golden fixture"))
            .expect("golden parses");

    let mut mismatches = Vec::new();
    for (state, expected) in golden.as_object().expect("object") {
        // Compare the model structs, not the JSON text: the fields are `f32`, so both sides agree
        // exactly, while a text round-trip can disagree in the last printed digit.
        let expected: Option<BlockModelJson> =
            (!expected.is_null()).then(|| serde_json::from_value(expected.clone()).expect("model"));
        let parsed = BlockState::parse(state).expect("state parses");
        let actual = BuiltinModelRegistry::get_block_entity_model_json(&parsed, None);
        if actual != expected {
            mismatches.push(state.clone());
        }
    }

    assert!(
        mismatches.is_empty(),
        "builtin model output drifted for {mismatches:?}; update the fixture only when the change \
         is intentional"
    );
}

#[test]
fn player_head_down_face_matches_vanilla_model_part_v_orientation() {
    let mut baker = ModelBaker::new();
    let baked = baker
        .bake_blockstate("minecraft:player_head[rotation=0]", None, |_| None)
        .expect("player_head must bake");
    assert_eq!(baked.elements.len(), 2, "inner head + hat overlay");

    // At rotation=0 the skull faces North (-Z). In ModelPart.Cube, the chin/neck polygon
    // (`Direction.UP` before the renderer's Y-flip) assigns v1 (0.125) to the North/front edge
    // and v0 (0.0) to the South/back edge on both inner head and outer hat.
    for (idx, elem) in baked.elements.iter().enumerate() {
        let down = elem.faces.get(&Direction::Down).expect("down face");
        let center_z: f32 = down.vertices.iter().map(|p| p.z).sum::<f32>() / 4.0;
        for (pt, uv) in down.vertices.iter().zip(down.uvs.iter()) {
            let expected_v = if pt.z < center_z { 0.125 } else { 0.0 };
            assert!(
                (uv.y - expected_v).abs() < 1e-4,
                "element {idx} down vertex {pt:?} has v={}, expected {expected_v}",
                uv.y
            );
        }
    }
}

#[test]
fn shulker_banner_bell_and_conduit_uvs_match_vanilla_model_part() {
    let mut baker = ModelBaker::new();

    // Shulker box (facing=up): down face on both base and lid has descending V (north/front edge
    // at min_v, south/back edge at max_v -> wait: ModelPart UP maps +Z south to v1, -Z north to v0).
    let shulker = baker
        .bake_blockstate("minecraft:shulker_box[facing=up]", None, |_| None)
        .expect("shulker must bake");
    let base_down = shulker.elements[0]
        .faces
        .get(&Direction::Down)
        .expect("base down");
    for (pt, uv) in base_down.vertices.iter().zip(base_down.uvs.iter()) {
        let expected_v = if pt.z > 0.5 { 11.0 / 16.0 } else { 7.0 / 16.0 };
        assert!((uv.y - expected_v).abs() < 1e-4);
    }

    // Banner: down face on crossbar, post, and cloth must have descending V.
    let banner = BuiltinModelRegistry::get_block_entity_model_json(
        &BlockState::parse("minecraft:white_banner[rotation=0]").unwrap(),
        None,
    )
    .expect("banner model");
    for elem in banner.elements.as_ref().expect("elements") {
        let down_uv = elem.faces["down"].uv.expect("down uv");
        assert!(
            down_uv[1] > down_uv[3],
            "banner down face must have descending V, got {down_uv:?}"
        );
    }

    // Bell: rendered without Y-flip, so body down is [3, 0, 6, 3] and up is [6, 3, 9, 0].
    let bell = BuiltinModelRegistry::get_block_entity_model_json(
        &BlockState::parse("minecraft:bell[attachment=floor,facing=north]").unwrap(),
        None,
    )
    .expect("bell model");
    let body = &bell.elements.as_ref().expect("elements")[3];
    assert_eq!(body.faces["down"].uv, Some([3.0, 0.0, 6.0, 3.0]));
    assert_eq!(body.faces["up"].uv, Some([6.0, 3.0, 9.0, 0.0]));

    // Conduit: rendered without Y-flip, so shell down is [3, 0, 6, 6] and up is [6, 6, 9, 0].
    let conduit = BuiltinModelRegistry::get_block_entity_model_json(
        &BlockState::parse("minecraft:conduit").unwrap(),
        None,
    )
    .expect("conduit model");
    let shell = &conduit.elements.as_ref().expect("elements")[0];
    assert_eq!(shell.faces["down"].uv, Some([3.0, 0.0, 6.0, 6.0]));
    assert_eq!(shell.faces["up"].uv, Some([6.0, 6.0, 9.0, 0.0]));
}
