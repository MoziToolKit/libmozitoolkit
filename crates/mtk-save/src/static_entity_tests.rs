use super::*;
use crate::nbt::{NbtList, NbtStr, NbtTag};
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

    let ent = decode_static_entity(&comp).expect("must decode painting");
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

    let ent = decode_static_entity(&frame).expect("must decode glow_item_frame");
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

    let decoded = decode_framed_item(&statue_item).expect("must decode copper golem statue");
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

    let decoded_hive = decode_framed_item(&hive_item).expect("must decode legacy bee_nest");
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

    let decoded = decode_framed_item(&item).expect("must decode custom item");
    assert_eq!(decoded.item_model.as_deref(), Some("mymod:wand"));
    assert_eq!(decoded.item_model_key(), "mymod:item/wand");
    assert_eq!(decoded.trim_material.as_deref(), Some("minecraft:quartz"));
    let c = decoded.custom_model_data.expect("must have cmd");
    assert_eq!(c.floats, vec![OrderedF32::new(150.0)]);
    assert_eq!(c.flags, vec![true]);
    assert_eq!(c.strings, vec!["tier2".to_string()]);
    assert!(decoded.present_components.contains("minecraft:item_model"));
}
