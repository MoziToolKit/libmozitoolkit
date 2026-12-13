use super::*;
use crate::nbt::{NbtList, NbtStr, NbtTag};

#[test]
fn test_decode_banner_legacy_and_components() {
    // 1. Legacy Patterns test
    let mut banner_comp = NbtCompound::new();
    banner_comp.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:banner")),
    ));
    banner_comp.entries.push((
        NbtStr::from_borrowed("BaseColor"),
        NbtTag::String(NbtStr::from_borrowed("blue")),
    ));

    let mut p1 = NbtCompound::new();
    p1.entries.push((
        NbtStr::from_borrowed("Pattern"),
        NbtTag::String(NbtStr::from_borrowed("ts")),
    ));
    p1.entries.push((
        NbtStr::from_borrowed("Color"),
        NbtTag::String(NbtStr::from_borrowed("orange")),
    ));

    banner_comp.entries.push((
        NbtStr::from_borrowed("Patterns"),
        NbtTag::List(NbtList::Compound(vec![p1])),
    ));

    let decoded = decode_block_entity(
        &banner_comp,
        false,
        crate::legacy::upgrade::UpgradeContext::latest(3953),
    )
    .expect("Must decode banner");
    if let BlockEntityData::Banner {
        base_color,
        patterns,
    } = decoded
    {
        assert_eq!(base_color, "blue");
        assert_eq!(patterns.len(), 1);
        assert_eq!(patterns[0].pattern, "ts");
        assert_eq!(patterns[0].color, "orange");
    } else {
        panic!("Expected Banner variant");
    }
}

#[test]
fn test_decode_banner_pre_1_20_5_integer_colors() {
    let mut banner_comp = NbtCompound::new();
    banner_comp.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:banner")),
    ));

    let mut p1 = NbtCompound::new();
    p1.entries.push((
        NbtStr::from_borrowed("Pattern"),
        NbtTag::String(NbtStr::from_borrowed("cre")),
    ));
    p1.entries
        .push((NbtStr::from_borrowed("Color"), NbtTag::Int(14)));

    let mut p2 = NbtCompound::new();
    p2.entries.push((
        NbtStr::from_borrowed("Pattern"),
        NbtTag::String(NbtStr::from_borrowed("bo")),
    ));
    p2.entries
        .push((NbtStr::from_borrowed("Color"), NbtTag::Byte(11)));

    banner_comp.entries.push((
        NbtStr::from_borrowed("Patterns"),
        NbtTag::List(NbtList::Compound(vec![p1, p2])),
    ));

    let decoded = decode_block_entity(
        &banner_comp,
        false,
        crate::legacy::upgrade::UpgradeContext::latest(3953),
    )
    .expect("Must decode integer-color banner");
    if let BlockEntityData::Banner { patterns, .. } = decoded {
        assert_eq!(patterns.len(), 2);
        assert_eq!(patterns[0].pattern, "cre");
        assert_eq!(patterns[0].color, "red");
        assert_eq!(patterns[1].pattern, "bo");
        assert_eq!(patterns[1].color, "blue");
    } else {
        panic!("Expected Banner variant");
    }
}

#[test]
fn test_decode_player_head_with_profile() {
    let mut skull_comp = NbtCompound::new();
    skull_comp.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:skull")),
    ));
    skull_comp
        .entries
        .push((NbtStr::from_borrowed("SkullType"), NbtTag::Byte(3)));
    skull_comp
        .entries
        .push((NbtStr::from_borrowed("Rot"), NbtTag::Byte(8)));

    let mut owner_comp = NbtCompound::new();
    owner_comp.entries.push((
        NbtStr::from_borrowed("Name"),
        NbtTag::String(NbtStr::from_borrowed("Alex")),
    ));

    let mut props_comp = NbtCompound::new();
    let mut tex_entry = NbtCompound::new();
    // Base64 encoding of {"textures":{"SKIN":{"url":"http://textures.minecraft.net/texture/12345"}}}
    let b64 = "eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvMTIzNDUifX19";
    tex_entry.entries.push((
        NbtStr::from_borrowed("Value"),
        NbtTag::String(NbtStr::from_borrowed(b64)),
    ));
    props_comp.entries.push((
        NbtStr::from_borrowed("textures"),
        NbtTag::List(NbtList::Compound(vec![tex_entry])),
    ));

    owner_comp.entries.push((
        NbtStr::from_borrowed("Properties"),
        NbtTag::Compound(props_comp),
    ));
    skull_comp.entries.push((
        NbtStr::from_borrowed("SkullOwner"),
        NbtTag::Compound(owner_comp),
    ));

    let decoded = decode_block_entity(
        &skull_comp,
        false,
        crate::legacy::upgrade::UpgradeContext::latest(3953),
    )
    .expect("Must decode skull");
    if let BlockEntityData::Skull {
        kind,
        rotation,
        profile,
    } = decoded
    {
        assert_eq!(kind, SkullKind::Player);
        assert_eq!(rotation, Some(8));
        let prof = profile.expect("Profile must be present");
        assert_eq!(prof.name.as_deref(), Some("Alex"));
        assert_eq!(
            prof.skin_url.as_deref(),
            Some("http://textures.minecraft.net/texture/12345")
        );
        assert_eq!(prof.skin_hash(), Some("12345"));
    } else {
        panic!("Expected Skull variant");
    }
}

#[test]
fn test_decode_player_head_with_modern_profile_component() {
    let mut skull_comp = NbtCompound::new();
    skull_comp.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:skull")),
    ));

    let mut prof_comp = NbtCompound::new();
    prof_comp.entries.push((
        NbtStr::from_borrowed("name"),
        NbtTag::String(NbtStr::from_borrowed("jaxlocke")),
    ));
    let mut id_bytes = Vec::new();
    for val in [1132644265i32, 301416900, -2114120302, -1759600980] {
        id_bytes.extend_from_slice(&val.to_be_bytes());
    }
    prof_comp
        .entries
        .push((NbtStr::from_borrowed("id"), NbtTag::IntArray(&id_bytes)));

    let mut tex_entry = NbtCompound::new();
    let b64 = "eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvYmFlNDY0YTBlZTMwNTRmMTI3Mzg0NWI0NDNlYTkyODdlOWExYjg2NWNlZTU1N2U3ZWMwYmJiMjhhY2U2ODZkIn19fQ==";
    tex_entry.entries.push((
        NbtStr::from_borrowed("name"),
        NbtTag::String(NbtStr::from_borrowed("textures")),
    ));
    tex_entry.entries.push((
        NbtStr::from_borrowed("value"),
        NbtTag::String(NbtStr::from_borrowed(b64)),
    ));

    prof_comp.entries.push((
        NbtStr::from_borrowed("properties"),
        NbtTag::List(NbtList::Compound(vec![tex_entry])),
    ));

    skull_comp.entries.push((
        NbtStr::from_borrowed("profile"),
        NbtTag::Compound(prof_comp),
    ));

    let decoded = decode_block_entity(
        &skull_comp,
        false,
        crate::legacy::upgrade::UpgradeContext::latest(3953),
    )
    .expect("Must decode modern 1.20.5+ skull");
    if let BlockEntityData::Skull { kind, profile, .. } = decoded {
        assert_eq!(kind, SkullKind::Player);
        let prof = profile.expect("Profile must be present");
        assert_eq!(prof.name.as_deref(), Some("jaxlocke"));
        assert_eq!(
            prof.skin_hash(),
            Some("bae464a0ee3054f1273845b443ea9287e9a1b865cee557e7ec0bbb28ace686d")
        );
    } else {
        panic!("Expected Skull variant");
    }
}

#[test]
fn test_decode_pre_1_13_banner_inverted_colors_and_legacy_id() {
    let mut banner_comp = NbtCompound::new();
    banner_comp.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("Banner")),
    ));
    // Pre-1.13: Base = 1 => 15 - 1 = 14 ("red")
    banner_comp
        .entries
        .push((NbtStr::from_borrowed("Base"), NbtTag::Int(1)));

    let mut p1 = NbtCompound::new();
    p1.entries.push((
        NbtStr::from_borrowed("Pattern"),
        NbtTag::String(NbtStr::from_borrowed("cre")),
    ));
    // Color = 15 => 15 - 15 = 0 ("white")
    p1.entries
        .push((NbtStr::from_borrowed("Color"), NbtTag::Int(15)));

    let mut p2 = NbtCompound::new();
    p2.entries.push((
        NbtStr::from_borrowed("Pattern"),
        NbtTag::String(NbtStr::from_borrowed("bo")),
    ));
    // Color = 0 => 15 - 0 = 15 ("black")
    p2.entries
        .push((NbtStr::from_borrowed("Color"), NbtTag::Int(0)));

    banner_comp.entries.push((
        NbtStr::from_borrowed("Patterns"),
        NbtTag::List(NbtList::Compound(vec![p1, p2])),
    ));

    let decoded = decode_block_entity(
        &banner_comp,
        true,
        crate::legacy::upgrade::UpgradeContext::latest(0),
    )
    .expect("Must decode pre-1.13 inverted-color banner");
    if let BlockEntityData::Banner {
        base_color,
        patterns,
    } = decoded
    {
        assert_eq!(base_color, "red");
        assert_eq!(patterns.len(), 2);
        assert_eq!(patterns[0].pattern, "cre");
        assert_eq!(patterns[0].color, "white");
        assert_eq!(patterns[1].pattern, "bo");
        assert_eq!(patterns[1].color, "black");
    } else {
        panic!("Expected Banner variant");
    }
}

#[test]
fn test_decode_yuushya_showblockentity() {
    let mut comp = NbtCompound::new();
    comp.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("yuushya:showblockentity")),
    ));

    // Visible slot 0 with properties, pos (in 1/16 px), rot, and scales
    let mut props = NbtCompound::new();
    props.entries.push((
        NbtStr::from_borrowed("facing"),
        NbtTag::String(NbtStr::from_borrowed("east")),
    ));
    let mut bs0 = NbtCompound::new();
    bs0.entries.push((
        NbtStr::from_borrowed("Name"),
        NbtTag::String(NbtStr::from_borrowed("yuushya:chair")),
    ));
    bs0.entries
        .push((NbtStr::from_borrowed("Properties"), NbtTag::Compound(props)));

    let mut slot0 = NbtCompound::new();
    slot0.entries.push((
        NbtStr::from_borrowed("ShowPos"),
        NbtTag::List(NbtList::Double(vec![8.0, -4.0, 2.0])),
    ));
    slot0.entries.push((
        NbtStr::from_borrowed("ShowRotation"),
        NbtTag::List(NbtList::Float(vec![15.0, 45.0, 90.0])),
    ));
    slot0.entries.push((
        NbtStr::from_borrowed("ShowScales"),
        NbtTag::List(NbtList::Float(vec![0.5, 1.25, 0.5])),
    ));
    slot0
        .entries
        .push((NbtStr::from_borrowed("isShown"), NbtTag::Byte(1)));
    slot0
        .entries
        .push((NbtStr::from_borrowed("BlockState"), NbtTag::Compound(bs0)));

    // Hidden slot 1 (isShown = 0) must be skipped
    let mut bs1 = NbtCompound::new();
    bs1.entries.push((
        NbtStr::from_borrowed("Name"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:stone")),
    ));
    let mut slot1 = NbtCompound::new();
    slot1
        .entries
        .push((NbtStr::from_borrowed("isShown"), NbtTag::Byte(0)));
    slot1
        .entries
        .push((NbtStr::from_borrowed("BlockState"), NbtTag::Compound(bs1)));

    comp.entries.push((
        NbtStr::from_borrowed("Blocks"),
        NbtTag::List(NbtList::Compound(vec![slot0, slot1])),
    ));

    let decoded = decode_block_entity(
        &comp,
        false,
        crate::legacy::upgrade::UpgradeContext::new(3953, 3953),
    )
    .expect("Must decode showblockentity");
    match decoded {
        BlockEntityData::TransformedBlocks { layers } => {
            assert_eq!(layers.len(), 1);
            assert_eq!(layers[0].block_state, "yuushya:chair[facing=east]");
            assert_eq!(layers[0].translation_f32(), [0.5, -0.25, 0.125]);
            assert_eq!(layers[0].rotation_zyx_deg_f32(), [15.0, 45.0, 90.0]);
            assert_eq!(layers[0].scale_f32(), [0.5, 1.25, 0.5]);
        }
        other => panic!("Expected TransformedBlocks, got {other:?}"),
    }
}

#[test]
fn test_decode_decorated_pot_mc_26_4_compound_sherds() {
    let mut comp = NbtCompound::new();
    comp.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:decorated_pot")),
    ));

    let mut back_item = NbtCompound::new();
    back_item.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:angler_pottery_sherd")),
    ));
    let mut left_brick = NbtCompound::new();
    left_brick.entries.push((
        NbtStr::from_borrowed("id"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:brick")),
    ));

    let mut sherds = NbtCompound::new();
    sherds
        .entries
        .push((NbtStr::from_borrowed("back"), NbtTag::Compound(back_item)));
    sherds
        .entries
        .push((NbtStr::from_borrowed("left"), NbtTag::Compound(left_brick)));
    sherds.entries.push((
        NbtStr::from_borrowed("front"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:heart_pottery_sherd")),
    ));
    comp.entries
        .push((NbtStr::from_borrowed("sherds"), NbtTag::Compound(sherds)));

    let decoded = decode_block_entity(
        &comp,
        false,
        crate::legacy::upgrade::UpgradeContext::latest(5136),
    )
    .expect("Must decode 26.4 decorated pot");
    assert_eq!(
        decoded,
        BlockEntityData::DecoratedPot {
            sherds: [
                Some("minecraft:angler_pottery_sherd".to_string()),
                None,
                None,
                Some("minecraft:heart_pottery_sherd".to_string()),
            ]
        }
    );
}
