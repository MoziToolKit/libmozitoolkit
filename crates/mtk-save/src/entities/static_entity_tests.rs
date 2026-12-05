use super::*;
use crate::nbt::{NbtList, NbtStr, NbtTag};
use mtk_model::OrderedF32;
use mtk_model::SkullKind;

fn str_tag(s: &'static str) -> NbtTag<'static> {
    NbtTag::String(NbtStr::from_borrowed(s))
}

fn put(comp: &mut NbtCompound<'static>, key: &'static str, tag: NbtTag<'static>) {
    comp.entries.push((NbtStr::from_borrowed(key), tag));
}

#[test]
fn decodes_modern_painting_with_block_pos() {
    let mut comp = NbtCompound::new();
    put(&mut comp, "id", str_tag("minecraft:painting"));
    put(
        &mut comp,
        "Pos",
        NbtTag::List(NbtList::Double(vec![10.5, 65.0, 20.96875])),
    );
    // 1.21.5+ block_pos IntArray [10, 65, 20]
    let mut bp_bytes = Vec::new();
    for v in [10i32, 65, 20] {
        bp_bytes.extend_from_slice(&v.to_be_bytes());
    }
    put(
        &mut comp,
        "block_pos",
        NbtTag::IntArray(Box::leak(bp_bytes.into_boxed_slice())),
    );
    put(&mut comp, "facing", NbtTag::Byte(2)); // North
    put(&mut comp, "variant", str_tag("minecraft:alban"));

    let ent = decode_static_entity(
        &comp,
        crate::legacy::upgrade::UpgradeContext::latest(i32::MAX),
    )
    .expect("must decode painting");
    assert_eq!(ent.block_pos, [10, 65, 20]);
    assert_eq!(ent.facing, Direction::North);
    assert_eq!(
        ent.kind,
        StaticEntityKind::Painting {
            variant: "minecraft:alban".to_string()
        }
    );
}

#[test]
fn decodes_legacy_painting_motive_camelcase() {
    assert_eq!(
        normalize_painting_variant("DonkeyKong"),
        "minecraft:donkey_kong"
    );
    assert_eq!(
        normalize_painting_variant("minecraft:kebab"),
        "minecraft:kebab"
    );
}

#[test]
fn decodes_glow_item_frame_with_player_head_and_dyed_item() {
    let mut prof = NbtCompound::new();
    put(&mut prof, "name", str_tag("Notch"));
    let mut comps = NbtCompound::new();
    put(&mut comps, "minecraft:profile", NbtTag::Compound(prof));
    let mut item = NbtCompound::new();
    put(&mut item, "id", str_tag("minecraft:player_head"));
    put(&mut item, "components", NbtTag::Compound(comps));

    let mut frame = NbtCompound::new();
    put(&mut frame, "id", str_tag("minecraft:glow_item_frame"));
    put(&mut frame, "TileX", NbtTag::Int(4));
    put(&mut frame, "TileY", NbtTag::Int(70));
    put(&mut frame, "TileZ", NbtTag::Int(-3));
    put(&mut frame, "Facing", NbtTag::Byte(5)); // East
    put(&mut frame, "ItemRotation", NbtTag::Byte(3));
    put(&mut frame, "Invisible", NbtTag::Byte(1));
    put(&mut frame, "Item", NbtTag::Compound(item));

    let ent = decode_static_entity(
        &frame,
        crate::legacy::upgrade::UpgradeContext::latest(i32::MAX),
    )
    .expect("must decode glow_item_frame");
    assert_eq!(ent.block_pos, [4, 70, -3]);
    assert_eq!(ent.facing, Direction::East);
    match ent.kind {
        StaticEntityKind::ItemFrame {
            glowing,
            invisible,
            item_rotation,
            item: Some(framed),
            ..
        } => {
            assert!(glowing);
            assert!(invisible);
            assert_eq!(item_rotation, 3);
            assert_eq!(framed.item_id, "minecraft:player_head");
            assert!(framed.block_state_properties.is_empty());
            match framed.block_entity {
                Some(BlockEntityData::Skull {
                    kind: SkullKind::Player,
                    profile: Some(p),
                    ..
                }) => assert_eq!(p.name.as_deref(), Some("Notch")),
                other => panic!("expected Player skull, got {other:?}"),
            }
        }
        other => panic!("expected ItemFrame, got {other:?}"),
    }
}

#[test]
fn decodes_framed_item_block_state_component_and_legacy_tag() {
    let mut bs = NbtCompound::new();
    put(&mut bs, "copper_golem_pose", str_tag("star"));
    let mut comps = NbtCompound::new();
    put(&mut comps, "minecraft:block_state", NbtTag::Compound(bs));
    let mut statue_item = NbtCompound::new();
    put(
        &mut statue_item,
        "id",
        str_tag("minecraft:weathered_copper_golem_statue"),
    );
    put(&mut statue_item, "components", NbtTag::Compound(comps));

    let decoded = decode_framed_item(
        &statue_item,
        crate::legacy::upgrade::UpgradeContext::latest(i32::MAX),
    )
    .expect("must decode copper golem statue");
    assert_eq!(decoded.item_id, "minecraft:weathered_copper_golem_statue");
    assert_eq!(
        decoded
            .block_state_properties
            .get("copper_golem_pose")
            .map(String::as_str),
        Some("star")
    );
    assert_eq!(
        decoded.display_block_state(),
        "minecraft:weathered_copper_golem_statue[copper_golem_pose=star,facing=south]"
    );

    let mut legacy_bs = NbtCompound::new();
    put(&mut legacy_bs, "honey_level", NbtTag::Int(5));
    let mut legacy_tag = NbtCompound::new();
    put(
        &mut legacy_tag,
        "BlockStateTag",
        NbtTag::Compound(legacy_bs),
    );
    let mut hive_item = NbtCompound::new();
    put(&mut hive_item, "id", str_tag("minecraft:bee_nest"));
    put(&mut hive_item, "tag", NbtTag::Compound(legacy_tag));

    let decoded_hive = decode_framed_item(
        &hive_item,
        crate::legacy::upgrade::UpgradeContext::latest(i32::MAX),
    )
    .expect("must decode legacy bee_nest");
    assert_eq!(
        decoded_hive
            .block_state_properties
            .get("honey_level")
            .map(String::as_str),
        Some("5")
    );
    assert_eq!(
        decoded_hive.display_block_state(),
        "minecraft:bee_nest[honey_level=5]"
    );
}

#[test]
fn decodes_item_model_override_trim_and_custom_model_data() {
    let mut trim = NbtCompound::new();
    put(&mut trim, "material", str_tag("quartz"));
    let mut cmd = NbtCompound::new();
    put(
        &mut cmd,
        "floats",
        NbtTag::List(NbtList::Float(vec![150.0])),
    );
    put(&mut cmd, "flags", NbtTag::List(NbtList::Byte(vec![1])));
    put(
        &mut cmd,
        "strings",
        NbtTag::List(NbtList::String(vec![NbtStr::from_borrowed("tier2")])),
    );
    let mut comps = NbtCompound::new();
    put(&mut comps, "minecraft:item_model", str_tag("mymod:wand"));
    put(&mut comps, "minecraft:trim", NbtTag::Compound(trim));
    put(
        &mut comps,
        "minecraft:custom_model_data",
        NbtTag::Compound(cmd),
    );
    let mut item = NbtCompound::new();
    put(&mut item, "id", str_tag("minecraft:stick"));
    put(&mut item, "components", NbtTag::Compound(comps));

    let decoded = decode_framed_item(
        &item,
        crate::legacy::upgrade::UpgradeContext::latest(i32::MAX),
    )
    .expect("must decode custom item");
    assert_eq!(decoded.item_model.as_deref(), Some("mymod:wand"));
    assert_eq!(decoded.item_model_key(), "mymod:item/wand");
    assert_eq!(decoded.trim_material.as_deref(), Some("minecraft:quartz"));
    let c = decoded.custom_model_data.expect("must have cmd");
    assert_eq!(c.floats, vec![OrderedF32::new(150.0)]);
    assert_eq!(c.flags, vec![true]);
    assert_eq!(c.strings, vec!["tier2".to_string()]);
    assert!(decoded.present_components.contains("minecraft:item_model"));
}

#[test]
fn decodes_pre_1_13_item_frame_2d_facing_and_damage_map_id() {
    // 1.12.2 (DataVersion = 1343 < 1456): Facing uses 2D horizontal IDs (0=South, 1=West, 2=North, 3=East),
    // and filled_map stores its map ID in `Damage` short (ItemStackMapIdFix).
    let mut map_item = NbtCompound::new();
    put(&mut map_item, "id", str_tag("minecraft:filled_map"));
    put(&mut map_item, "Damage", NbtTag::Short(42));

    for (raw_facing, expected_dir) in [
        (0i8, Direction::South),
        (1, Direction::West),
        (2, Direction::North),
        (3, Direction::East),
    ] {
        let mut frame = NbtCompound::new();
        put(&mut frame, "id", str_tag("minecraft:item_frame"));
        put(&mut frame, "TileX", NbtTag::Int(10));
        put(&mut frame, "TileY", NbtTag::Int(64));
        put(&mut frame, "TileZ", NbtTag::Int(-5));
        put(&mut frame, "Facing", NbtTag::Byte(raw_facing));
        put(&mut frame, "Item", NbtTag::Compound(map_item.clone()));

        let ent =
            decode_static_entity(&frame, crate::legacy::upgrade::UpgradeContext::latest(1343))
                .expect("must decode 1.12.2 item_frame");
        assert_eq!(ent.facing, expected_dir);
        match ent.kind {
            StaticEntityKind::ItemFrame {
                item: Some(framed), ..
            } => {
                assert_eq!(framed.item_id, "minecraft:filled_map");
                assert_eq!(framed.map_id, Some(42));
            }
            other => panic!("expected ItemFrame with map, got {other:?}"),
        }
    }
}

#[test]
fn decodes_pre_1_8_direction_offset_and_item_rotation_doubling() {
    // Pre-1.8 (DataVersion = 0 < 111): `Direction` replaces `Facing`, TileX/Y/Z points to the
    // wall block (must shift +1 along facing), and ItemRotation is 90-degree steps (must * 2).
    let mut frame = NbtCompound::new();
    put(&mut frame, "id", str_tag("ItemFrame"));
    put(&mut frame, "TileX", NbtTag::Int(5));
    put(&mut frame, "TileY", NbtTag::Int(64));
    put(&mut frame, "TileZ", NbtTag::Int(10));
    put(&mut frame, "Direction", NbtTag::Byte(0)); // South -> +Z
    put(&mut frame, "ItemRotation", NbtTag::Byte(2)); // 2 * 2 = 4 (180 deg)

    let ent = decode_static_entity(&frame, crate::legacy::upgrade::UpgradeContext::latest(0))
        .expect("must decode 1.7.10 ItemFrame");
    assert_eq!(ent.facing, Direction::South);
    assert_eq!(ent.block_pos, [5, 64, 11]);
    match ent.kind {
        StaticEntityKind::ItemFrame { item_rotation, .. } => assert_eq!(item_rotation, 4),
        other => panic!("expected ItemFrame, got {other:?}"),
    }

    let mut painting = NbtCompound::new();
    put(&mut painting, "id", str_tag("Painting"));
    put(&mut painting, "TileX", NbtTag::Int(8));
    put(&mut painting, "TileY", NbtTag::Int(65));
    put(&mut painting, "TileZ", NbtTag::Int(3));
    put(&mut painting, "Direction", NbtTag::Byte(1)); // West -> -X
    put(&mut painting, "Motive", str_tag("donkeykong"));

    let p_ent = decode_static_entity(&painting, crate::legacy::upgrade::UpgradeContext::latest(0))
        .expect("must decode 1.7.10 Painting");
    assert_eq!(p_ent.facing, Direction::West);
    assert_eq!(p_ent.block_pos, [7, 65, 3]);
    assert_eq!(
        p_ent.kind,
        StaticEntityKind::Painting {
            variant: "minecraft:donkey_kong".to_string()
        }
    );
}

#[test]
fn decodes_pre_1_13_flattened_items_skull_banner_wool_and_dye() {
    // 1. Pre-1.13 skull (Damage: 3 = player_head) with tag.SkullOwner
    let mut owner = NbtCompound::new();
    put(&mut owner, "Name", str_tag("Steve"));
    let mut skull_tag = NbtCompound::new();
    put(&mut skull_tag, "SkullOwner", NbtTag::Compound(owner));
    let mut skull_item = NbtCompound::new();
    put(&mut skull_item, "id", str_tag("minecraft:skull"));
    put(&mut skull_item, "Damage", NbtTag::Short(3));
    put(&mut skull_item, "tag", NbtTag::Compound(skull_tag));

    let decoded_skull = decode_framed_item(
        &skull_item,
        crate::legacy::upgrade::UpgradeContext::latest(1343),
    )
    .expect("must decode 1.12 skull");
    assert_eq!(decoded_skull.item_id, "minecraft:player_head");
    match decoded_skull.block_entity {
        Some(BlockEntityData::Skull {
            kind: SkullKind::Player,
            profile: Some(p),
            ..
        }) => assert_eq!(p.name.as_deref(), Some("Steve")),
        other => panic!("expected Player skull with Steve profile, got {other:?}"),
    }

    // 2. Pre-1.13 banner (Damage: 1 = inverted red_banner; Patterns Color: 15 = inverted white)
    let mut pat = NbtCompound::new();
    put(&mut pat, "Pattern", str_tag("cs"));
    put(&mut pat, "Color", NbtTag::Int(15)); // 15 - 15 = 0 (white)
    let mut be_tag = NbtCompound::new();
    put(
        &mut be_tag,
        "Patterns",
        NbtTag::List(NbtList::Compound(vec![pat])),
    );
    let mut banner_tag = NbtCompound::new();
    put(&mut banner_tag, "BlockEntityTag", NbtTag::Compound(be_tag));
    let mut banner_item = NbtCompound::new();
    put(&mut banner_item, "id", str_tag("minecraft:banner"));
    put(&mut banner_item, "Damage", NbtTag::Short(1)); // 15 - 1 = 14 (red)
    put(&mut banner_item, "tag", NbtTag::Compound(banner_tag));

    let decoded_banner = decode_framed_item(
        &banner_item,
        crate::legacy::upgrade::UpgradeContext::latest(1343),
    )
    .expect("must decode 1.12 banner");
    assert_eq!(decoded_banner.item_id, "minecraft:red_banner");
    match decoded_banner.block_entity {
        Some(BlockEntityData::Banner {
            base_color,
            patterns,
        }) => {
            assert_eq!(base_color, "red");
            assert_eq!(patterns.len(), 1);
            assert_eq!(patterns[0].color, "white");
        }
        other => panic!("expected Banner, got {other:?}"),
    }

    // 3. Pre-1.13 wool (Damage: 14 -> red_wool) & dye (Damage: 1 -> red_dye)
    let mut wool = NbtCompound::new();
    put(&mut wool, "id", str_tag("minecraft:wool"));
    put(&mut wool, "Damage", NbtTag::Short(14));
    assert_eq!(
        decode_framed_item(&wool, crate::legacy::upgrade::UpgradeContext::latest(1343))
            .unwrap()
            .item_id,
        "minecraft:red_wool"
    );

    let mut dye = NbtCompound::new();
    put(&mut dye, "id", str_tag("minecraft:dye"));
    put(&mut dye, "Damage", NbtTag::Short(1));
    assert_eq!(
        decode_framed_item(&dye, crate::legacy::upgrade::UpgradeContext::latest(1343))
            .unwrap()
            .item_id,
        "minecraft:red_dye"
    );
}
