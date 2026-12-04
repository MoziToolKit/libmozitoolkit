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
