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

    let decoded = decode_block_entity(&banner_comp, false).expect("Must decode banner");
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

    let decoded =
        decode_block_entity(&banner_comp, false).expect("Must decode integer-color banner");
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

    let decoded = decode_block_entity(&skull_comp, false).expect("Must decode skull");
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

    let decoded =
        decode_block_entity(&skull_comp, false).expect("Must decode modern 1.20.5+ skull");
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

    let decoded = decode_block_entity(&banner_comp, true)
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
