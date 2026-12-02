use super::*;

#[test]
fn test_baked_model_database_get_item() {
    let mut db = BakedModelDatabase::new();
    let sword = BakedModel {
        block_state: "minecraft:item/diamond_sword".to_string(),
        ..Default::default()
    };
    db.insert("minecraft:item/diamond_sword".to_string(), sword);

    let mod_item = BakedModel {
        block_state: "techmod:item/wrench".to_string(),
        ..Default::default()
    };
    db.insert("techmod:item/wrench".to_string(), mod_item);

    let stone_block = BakedModel {
        block_state: "minecraft:stone".to_string(),
        ..Default::default()
    };
    db.insert("minecraft:stone".to_string(), stone_block);

    assert!(db.get_item("minecraft:item/diamond_sword").is_some());
    assert!(db.get_item("item/diamond_sword").is_some());
    assert!(db.get_item("minecraft:diamond_sword").is_some());
    assert!(db.get_item("diamond_sword").is_some());
    assert!(db.get_item("iron_sword").is_none());

    // Mod namespace item
    assert!(db.get_item("techmod:wrench").is_some());
    assert!(db.get_item("techmod:item/wrench").is_some());

    // Block item fallback
    assert!(db.get_item("minecraft:stone").is_some());
    assert!(db.get_item("stone").is_some());
}

#[test]
fn test_cross_version_vanilla_rename_fallback() {
    // 1.21 pack stores `minecraft:chain`; save loader upgrades `<4541` `chain` -> `iron_chain`.
    let mut db_121 = BakedModelDatabase::new();
    let chain_x = BakedModel {
        block_state: "minecraft:chain[axis=x]".to_string(),
        ..Default::default()
    };
    let chain_item = BakedModel {
        block_state: "minecraft:item/chain".to_string(),
        ..Default::default()
    };
    db_121.insert("minecraft:chain[axis=x]".to_string(), chain_x);
    db_121.insert("minecraft:item/chain".to_string(), chain_item);

    let resolved_block = db_121
        .get("minecraft:iron_chain[axis=x,waterlogged=false]")
        .expect("1.21 chain must satisfy upgraded iron_chain blockstate");
    assert_eq!(resolved_block.block_state, "minecraft:chain[axis=x]");

    let resolved_item = db_121
        .get_item("minecraft:item/iron_chain")
        .expect("1.21 item/chain must satisfy item/iron_chain lookup");
    assert_eq!(resolved_item.block_state, "minecraft:item/chain");

    // Primary ID always wins over alias when the newer pack ships `iron_chain`.
    let mut db_26 = BakedModelDatabase::new();
    db_26.insert(
        "minecraft:iron_chain[axis=x]".to_string(),
        BakedModel {
            block_state: "minecraft:iron_chain[axis=x]".to_string(),
            ..Default::default()
        },
    );
    db_26.insert(
        "minecraft:chain[axis=x]".to_string(),
        BakedModel {
            block_state: "minecraft:chain[axis=x]".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(
        db_26
            .get("minecraft:iron_chain[axis=x]")
            .expect("exact iron_chain must take priority")
            .block_state,
        "minecraft:iron_chain[axis=x]"
    );
    // Reverse direction (`chain` query against 26.2 pack having only `iron_chain`),
    // and cross-version miss when neither exists.
    assert!(db_121.get("minecraft:short_grass").is_none());
    let mut db_120 = BakedModelDatabase::new();
    db_120.insert(
        "minecraft:grass".to_string(),
        BakedModel {
            block_state: "minecraft:grass".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(
        db_120
            .get("minecraft:short_grass")
            .expect("1.20 grass must satisfy upgraded short_grass")
            .block_state,
        "minecraft:grass"
    );
}
