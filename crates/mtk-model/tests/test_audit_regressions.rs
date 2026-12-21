use mtk_model::{
    BakedModel, BakedModelDatabase, BakedVariantGroup, BlockModelJson, BlockState,
    BlockStateDefinition, BlockStateResolver, ModelBaker,
};

#[test]
fn empty_variant_lists_do_not_panic() {
    let variants_json = r#"{"variants": {"": [], "facing=north": []}}"#;
    let def: BlockStateDefinition = serde_json::from_str(variants_json).expect("parse variants");
    let bs = BlockState::parse("mymod:broken_block").expect("parse state");
    let resolved = BlockStateResolver::resolve(&def, &bs);
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].model_id, "mymod:block/broken_block");

    let multipart_json = r#"{"multipart": [{"apply": []}]}"#;
    let mp_def: BlockStateDefinition =
        serde_json::from_str(multipart_json).expect("parse multipart");
    let mp_resolved = BlockStateResolver::resolve(&mp_def, &bs);
    assert_eq!(mp_resolved.len(), 1);
}

#[test]
fn blockstate_parse_rejects_empty_segments_and_keys() {
    assert!(BlockState::parse(":stone").is_err());
    assert!(BlockState::parse("minecraft:").is_err());
    assert!(BlockState::parse("[facing=north]").is_err());
    assert!(BlockState::parse("stone[=north]").is_err());
    assert!(BlockState::parse("minecraft:stone[facing=north]").is_ok());
}

#[test]
fn database_json_roundtrip_preserves_multi_variant_groups() {
    let mut db = BakedModelDatabase::new();
    let v0 = BakedModel {
        block_state: "minecraft:stone#v0".to_string(),
        ..Default::default()
    };
    let v1 = BakedModel {
        block_state: "minecraft:stone#v1".to_string(),
        ..Default::default()
    };
    db.insert_variant_group(
        "minecraft:stone".to_string(),
        BakedVariantGroup::new("minecraft:stone".to_string(), vec![v0, v1], vec![3, 1]),
    );

    let json = serde_json::to_string(&db).expect("serialize database JSON");
    let restored: BakedModelDatabase =
        serde_json::from_str(&json).expect("deserialize database JSON");
    let group = restored
        .get_variant_group("minecraft:stone")
        .expect("multi-variant group must survive JSON roundtrip");
    assert_eq!(group.len(), 2);
    assert_eq!(group.weights, vec![3, 1]);
}

#[test]
fn variant_group_weight_sum_saturates_without_overflow() {
    let m0 = BakedModel {
        block_state: "minecraft:dirt#0".to_string(),
        ..Default::default()
    };
    let m1 = BakedModel {
        block_state: "minecraft:dirt#1".to_string(),
        ..Default::default()
    };
    let group = BakedVariantGroup::new(
        "minecraft:dirt".to_string(),
        vec![m0, m1],
        vec![u32::MAX, 10],
    );
    assert_eq!(group.total_weight, u32::MAX);
}

#[test]
fn resolver_and_database_tie_breaking_are_deterministic() {
    let json = r#"{
        "variants": {
            "kind=b": { "model": "mymod:block/b" },
            "kind=a": { "model": "mymod:block/a" },
            "kind=c": { "model": "mymod:block/c" }
        }
    }"#;
    let def: BlockStateDefinition = serde_json::from_str(json).expect("parse variants");
    let bs = BlockState::parse("mymod:widget").expect("parse state");
    let first = BlockStateResolver::resolve(&def, &bs);
    assert_eq!(first[0].model_id, "mymod:block/a");

    let mut db = BakedModelDatabase::new();
    for suffix in ["c", "a", "b"] {
        let state = format!("mymod:widget[kind={suffix}]");
        db.insert(
            state.clone(),
            BakedModel {
                block_state: state,
                ..Default::default()
            },
        );
    }
    let resolved = db.get("mymod:widget").expect("fallback resolve");
    assert_eq!(resolved.block_state, "mymod:widget[kind=a]");
}

#[test]
fn baker_handles_euler_multi_axis_rotation() {
    let json = r##"{
        "textures": { "all": "minecraft:block/stone" },
        "elements": [{
            "from": [0, 0, 0],
            "to": [16, 16, 16],
            "rotation": { "origin": [8, 8, 8], "x": 0, "y": 90, "z": 90 },
            "faces": {
                "east": { "texture": "#all" }
            }
        }]
    }"##;
    let parsed: BlockModelJson = serde_json::from_str(json).expect("parse model");
    let resolved = parsed
        .resolve_hierarchy("test:euler", |_| None)
        .expect("resolve");
    let baker = ModelBaker::new();
    let baked = baker.bake_resolved_model("test:euler", &resolved);
    let east = baked.elements[0]
        .faces
        .get(&mtk_core::Direction::East)
        .expect("east face");
    // Original east normal (+1, 0, 0) under Rz(90)*Ry(90)*Rx(0) rotates to (0, 0, -1) = North.
    assert_eq!(east.direction, mtk_core::Direction::North);
}
