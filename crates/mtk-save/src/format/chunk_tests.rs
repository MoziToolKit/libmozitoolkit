use super::*;
use crate::nbt::{NbtList, NbtStr, NbtTag};

#[test]
fn test_single_biome_section() {
    let biomes = SectionBiomes::new(vec!["minecraft:desert".to_string()], Vec::new());
    assert_eq!(biomes.get_biome(0, 0, 0), Some("minecraft:desert"));
    assert_eq!(biomes.get_biome(15, 15, 15), Some("minecraft:desert"));
    assert_eq!(biomes.get_quart_biome(2, 3, 1), Some("minecraft:desert"));
}

#[test]
fn test_multi_biome_section_unpacking() {
    let palette = vec![
        "minecraft:plains".to_string(),
        "minecraft:forest".to_string(),
    ];
    // 64 indices packed at 1 bit per index into 1 long (64 bits).
    // Let's set even quarts to 0 (plains), odd quarts to 1 (forest): 0b101010...
    let pattern = 0xAAAAAAAAAAAAAAAAu64 as i64;
    let mut comp = NbtCompound::new();
    let mut pal_list = Vec::new();
    for p in &palette {
        pal_list.push(NbtStr::from_owned(p.clone()));
    }
    comp.entries.push((
        NbtStr::from_borrowed("palette"),
        NbtTag::List(NbtList::String(pal_list)),
    ));

    let be_bytes = pattern.to_be_bytes();
    comp.entries
        .push((NbtStr::from_borrowed("data"), NbtTag::LongArray(&be_bytes)));

    let mut sec_comp = NbtCompound::new();
    sec_comp
        .entries
        .push((NbtStr::from_borrowed("biomes"), NbtTag::Compound(comp)));

    let parsed =
        ChunkParser::parse_biomes(&sec_comp, crate::legacy::upgrade::UpgradeContext::latest(0))
            .expect("Should parse biomes");
    assert_eq!(parsed.palette.len(), 2);
    assert_eq!(parsed.indices.len(), 64);

    for i in 0..64 {
        let expected = if i % 2 == 0 {
            "minecraft:plains"
        } else {
            "minecraft:forest"
        };
        let qx = i & 3;
        let qz = (i >> 2) & 3;
        let qy = (i >> 4) & 3;
        assert_eq!(parsed.get_quart_biome(qx, qy, qz), Some(expected));
    }
}

#[test]
fn test_parse_chunk_with_decorated_pot() {
    use crate::nbt::*;
    let mut buf = Vec::new();
    // Root compound
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&0u16.to_be_bytes()); // empty name

    // int xPos = 0
    buf.push(TAG_INT);
    buf.extend_from_slice(&(4u16).to_be_bytes());
    buf.extend_from_slice(b"xPos");
    buf.extend_from_slice(&0i32.to_be_bytes());

    // int zPos = 0
    buf.push(TAG_INT);
    buf.extend_from_slice(&(4u16).to_be_bytes());
    buf.extend_from_slice(b"zPos");
    buf.extend_from_slice(&0i32.to_be_bytes());

    // sections list: [ compound with Y=0, block_states with single-element palette "minecraft:decorated_pot" ]
    buf.push(TAG_LIST);
    buf.extend_from_slice(&(8u16).to_be_bytes());
    buf.extend_from_slice(b"sections");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes()); // 1 section

    // Section 0
    // byte Y = 0
    buf.push(TAG_BYTE);
    buf.extend_from_slice(&(1u16).to_be_bytes());
    buf.extend_from_slice(b"Y");
    buf.push(0);

    // compound block_states
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&(12u16).to_be_bytes());
    buf.extend_from_slice(b"block_states");

    // list palette of compounds
    buf.push(TAG_LIST);
    buf.extend_from_slice(&(7u16).to_be_bytes());
    buf.extend_from_slice(b"palette");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes()); // 1 palette entry

    // Palette entry 0: string Name = "minecraft:decorated_pot"
    buf.push(TAG_STRING);
    buf.extend_from_slice(&(4u16).to_be_bytes());
    buf.extend_from_slice(b"Name");
    let pot_name = b"minecraft:decorated_pot";
    buf.extend_from_slice(&(pot_name.len() as u16).to_be_bytes());
    buf.extend_from_slice(pot_name);
    buf.push(TAG_END); // end of palette entry 0

    buf.push(TAG_END); // end of block_states compound
    buf.push(TAG_END); // end of section 0 compound

    // block_entities list: 1 compound
    buf.push(TAG_LIST);
    buf.extend_from_slice(&(14u16).to_be_bytes());
    buf.extend_from_slice(b"block_entities");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes()); // 1 block entity

    // Block Entity 0
    // string id = "minecraft:decorated_pot"
    buf.push(TAG_STRING);
    buf.extend_from_slice(&(2u16).to_be_bytes());
    buf.extend_from_slice(b"id");
    buf.extend_from_slice(&(pot_name.len() as u16).to_be_bytes());
    buf.extend_from_slice(pot_name);

    // int x = 3
    buf.push(TAG_INT);
    buf.extend_from_slice(&(1u16).to_be_bytes());
    buf.extend_from_slice(b"x");
    buf.extend_from_slice(&3i32.to_be_bytes());

    // int y = 2
    buf.push(TAG_INT);
    buf.extend_from_slice(&(1u16).to_be_bytes());
    buf.extend_from_slice(b"y");
    buf.extend_from_slice(&2i32.to_be_bytes());

    // int z = 5
    buf.push(TAG_INT);
    buf.extend_from_slice(&(1u16).to_be_bytes());
    buf.extend_from_slice(b"z");
    buf.extend_from_slice(&5i32.to_be_bytes());

    // list sherds: [angler, brick, miner, blade]
    buf.push(TAG_LIST);
    buf.extend_from_slice(&(6u16).to_be_bytes());
    buf.extend_from_slice(b"sherds");
    buf.push(TAG_STRING);
    buf.extend_from_slice(&4i32.to_be_bytes());
    let sherds: [&[u8]; 4] = [
        b"minecraft:angler_pottery_sherd",
        b"minecraft:brick",
        b"miner_pottery_sherd",
        b"minecraft:blade_pottery_sherd",
    ];
    for s in sherds {
        buf.extend_from_slice(&(s.len() as u16).to_be_bytes());
        buf.extend_from_slice(s);
    }

    buf.push(TAG_END); // end of block entity 0
    buf.push(TAG_END); // end of root compound

    let sections = ChunkParser::parse_chunk(&buf, -4, 20).expect("Should parse chunk");
    assert_eq!(sections.len(), 1);
    let sec = &sections[0];
    assert_eq!(sec.coord.y, 0);

    let local_idx = block_index(3, 2, 5) as u16;
    let be = sec
        .get_block_entity(local_idx)
        .expect("Must contain block entity");
    match be {
        mtk_voxel_storage::BlockEntityData::DecoratedPot { sherds } => {
            assert_eq!(
                sherds[0],
                Some("minecraft:angler_pottery_sherd".to_string())
            );
            assert_eq!(sherds[1], None);
            assert_eq!(sherds[2], Some("miner_pottery_sherd".to_string()));
            assert_eq!(sherds[3], Some("minecraft:blade_pottery_sherd".to_string()));
        }
        _ => panic!("Expected DecoratedPot"),
    }
}

#[test]
fn test_parse_block_states_missing_data_longs_and_empty_palette() {
    let chunk_coord = glam::IVec3::new(0, 0, 0);

    // Case 1: Palette with 1 block, missing data_longs (fills entire section)
    let mut bs_compound = NbtCompound::new();
    let mut pal_list = Vec::new();
    let mut stone_comp = NbtCompound::new();
    stone_comp.entries.push((
        NbtStr::from_borrowed("Name"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:stone")),
    ));
    pal_list.push(stone_comp);
    bs_compound.entries.push((
        NbtStr::from_borrowed("palette"),
        NbtTag::List(NbtList::Compound(pal_list)),
    ));

    let mut sec_comp = NbtCompound::new();
    sec_comp
        .entries
        .push((NbtStr::from_borrowed("Y"), NbtTag::Byte(0)));
    sec_comp.entries.push((
        NbtStr::from_borrowed("block_states"),
        NbtTag::Compound(bs_compound),
    ));

    let parsed = ChunkParser::parse_section(
        chunk_coord,
        &sec_comp,
        crate::legacy::upgrade::UpgradeContext::latest(0),
    )
    .expect("parse section");
    assert!(parsed.is_some());
    let sec = parsed.unwrap();
    assert_eq!(sec.palette.len(), 2); // air + stone
    assert_eq!(sec.non_air_count, SECTION_VOLUME as u32);

    // Case 2: Empty palette compounds -> returns Ok(None) without panic
    let mut empty_bs = NbtCompound::new();
    empty_bs.entries.push((
        NbtStr::from_borrowed("palette"),
        NbtTag::List(NbtList::Compound(Vec::new())),
    ));
    let mut sec_comp_empty = NbtCompound::new();
    sec_comp_empty
        .entries
        .push((NbtStr::from_borrowed("Y"), NbtTag::Byte(0)));
    sec_comp_empty.entries.push((
        NbtStr::from_borrowed("block_states"),
        NbtTag::Compound(empty_bs),
    ));
    let parsed_empty = ChunkParser::parse_section(
        chunk_coord,
        &sec_comp_empty,
        crate::legacy::upgrade::UpgradeContext::latest(0),
    )
    .expect("parse empty");
    assert!(parsed_empty.is_none());

    // Case 3: Multi-state palette with MISSING data_longs -> returns Ok(Some(sec)) without panic
    let mut multi_bs = NbtCompound::new();
    let mut multi_pal = Vec::new();
    let mut dirt_comp = NbtCompound::new();
    dirt_comp.entries.push((
        NbtStr::from_borrowed("Name"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:dirt")),
    ));
    multi_pal.push(dirt_comp);
    let mut grass_comp = NbtCompound::new();
    grass_comp.entries.push((
        NbtStr::from_borrowed("Name"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:grass_block")),
    ));
    multi_pal.push(grass_comp);
    multi_bs.entries.push((
        NbtStr::from_borrowed("palette"),
        NbtTag::List(NbtList::Compound(multi_pal)),
    ));
    let mut sec_comp_multi = NbtCompound::new();
    sec_comp_multi
        .entries
        .push((NbtStr::from_borrowed("Y"), NbtTag::Byte(0)));
    sec_comp_multi.entries.push((
        NbtStr::from_borrowed("block_states"),
        NbtTag::Compound(multi_bs),
    ));
    let parsed_multi = ChunkParser::parse_section(
        chunk_coord,
        &sec_comp_multi,
        crate::legacy::upgrade::UpgradeContext::latest(0),
    )
    .expect("parse multi");
    assert!(parsed_multi.is_some());
}

fn push_nbt_header(buf: &mut Vec<u8>, tag_type: u8, name: &str) {
    buf.push(tag_type);
    buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
    buf.extend_from_slice(name.as_bytes());
}

fn push_nbt_int(buf: &mut Vec<u8>, name: &str, value: i32) {
    push_nbt_header(buf, crate::nbt::TAG_INT, name);
    buf.extend_from_slice(&value.to_be_bytes());
}

fn push_nbt_string(buf: &mut Vec<u8>, name: &str, value: &str) {
    push_nbt_header(buf, crate::nbt::TAG_STRING, name);
    buf.extend_from_slice(&(value.len() as u16).to_be_bytes());
    buf.extend_from_slice(value.as_bytes());
}

fn push_nbt_int_array(buf: &mut Vec<u8>, name: &str, values: &[i32]) {
    push_nbt_header(buf, crate::nbt::TAG_INT_ARRAY, name);
    buf.extend_from_slice(&(values.len() as i32).to_be_bytes());
    for &v in values {
        buf.extend_from_slice(&v.to_be_bytes());
    }
}

fn push_nbt_long_array(buf: &mut Vec<u8>, name: &str, values: &[u64]) {
    push_nbt_header(buf, crate::nbt::TAG_LONG_ARRAY, name);
    buf.extend_from_slice(&(values.len() as i32).to_be_bytes());
    for &v in values {
        buf.extend_from_slice(&(v as i64).to_be_bytes());
    }
}

#[test]
fn test_parse_1_17_level_chunk_with_banner_and_upgrade() {
    use crate::nbt::*;
    let mut buf = Vec::new();
    push_nbt_header(&mut buf, TAG_COMPOUND, "");
    push_nbt_int(&mut buf, "DataVersion", 2724);

    push_nbt_header(&mut buf, TAG_COMPOUND, "Level");
    push_nbt_int(&mut buf, "xPos", 0);
    push_nbt_int(&mut buf, "zPos", 0);

    let mut biomes = vec![1i32; 1024];
    biomes[0..64].fill(12); // snowy_tundra -> snowy_plains
    push_nbt_int_array(&mut buf, "Biomes", &biomes);

    push_nbt_header(&mut buf, TAG_LIST, "Sections");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes());
    push_nbt_header(&mut buf, TAG_BYTE, "Y");
    buf.push(0);

    push_nbt_header(&mut buf, TAG_LIST, "Palette");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&3i32.to_be_bytes());
    for name in ["minecraft:air", "minecraft:grass", "minecraft:red_banner"] {
        push_nbt_string(&mut buf, "Name", name);
        buf.push(TAG_END);
    }

    // Aligned 4-bit array (256 longs): index 0 = 1 (grass->short_grass), index 1 = 2 (red_banner)
    let mut longs = vec![0u64; 256];
    longs[0] = 1u64 | (2u64 << 4);
    push_nbt_long_array(&mut buf, "BlockStates", &longs);
    buf.push(TAG_END); // end Section 0

    // TileEntities: 1 banner with pre-1.20.5 integer Color
    push_nbt_header(&mut buf, TAG_LIST, "TileEntities");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes());
    push_nbt_string(&mut buf, "id", "minecraft:banner");
    push_nbt_int(&mut buf, "x", 1);
    push_nbt_int(&mut buf, "y", 0);
    push_nbt_int(&mut buf, "z", 0);
    push_nbt_header(&mut buf, TAG_LIST, "Patterns");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes());
    push_nbt_string(&mut buf, "Pattern", "cre");
    push_nbt_int(&mut buf, "Color", 14);
    buf.push(TAG_END); // pattern 0
    buf.push(TAG_END); // tile entity 0

    buf.push(TAG_END); // Level
    buf.push(TAG_END); // root

    let sections = ChunkParser::parse_chunk(&buf, 0, 15).expect("parse 1.17 chunk");
    assert_eq!(sections.len(), 1);
    let sec = &sections[0];
    assert_eq!(sec.get_local_state(0, 0, 0), "minecraft:short_grass");
    assert_eq!(sec.get_local_state(1, 0, 0), "minecraft:red_banner");

    let biomes = sec.biomes.as_ref().expect("1.17 biomes must exist");
    assert_eq!(biomes.get_biome(0, 0, 0), Some("minecraft:snowy_plains"));

    let be = sec
        .get_block_entity(block_index(1, 0, 0) as u16)
        .expect("banner must attach");
    match be {
        mtk_voxel_storage::BlockEntityData::Banner {
            base_color,
            patterns,
        } => {
            assert_eq!(base_color, "red");
            assert_eq!(patterns.len(), 1);
            assert_eq!(patterns[0].pattern, "cre");
            assert_eq!(patterns[0].color, "red");
        }
        _ => panic!("Expected Banner"),
    }
}

#[test]
fn test_parse_1_14_unaligned_level_chunk() {
    use crate::nbt::*;
    let mut buf = Vec::new();
    push_nbt_header(&mut buf, TAG_COMPOUND, "");
    push_nbt_int(&mut buf, "DataVersion", 1976); // 1.14.4 (< 2527)

    push_nbt_header(&mut buf, TAG_COMPOUND, "Level");
    push_nbt_int(&mut buf, "xPos", 0);
    push_nbt_int(&mut buf, "zPos", 0);

    let mut biomes = vec![3i32; 256]; // mountains -> windswept_hills
    biomes[(14 << 4) | 14] = 12; // snowy_tundra -> snowy_plains
    push_nbt_int_array(&mut buf, "Biomes", &biomes);

    push_nbt_header(&mut buf, TAG_LIST, "Sections");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes());
    push_nbt_header(&mut buf, TAG_BYTE, "Y");
    buf.push(0);

    // 18 palette entries -> 5 bits per block (unaligned across 64-bit boundaries)
    push_nbt_header(&mut buf, TAG_LIST, "Palette");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&18i32.to_be_bytes());
    push_nbt_string(&mut buf, "Name", "minecraft:air");
    buf.push(TAG_END);
    for _ in 1..17 {
        push_nbt_string(&mut buf, "Name", "minecraft:stone");
        buf.push(TAG_END);
    }
    push_nbt_string(&mut buf, "Name", "minecraft:grass_path");
    buf.push(TAG_END);

    // Tightly packed 5-bit array (4096 * 5 / 64 = 320 longs).
    // Index 12 spans long[0] bits 60..64 and long[1] bit 0: store 17 (0b10001).
    // Index 13 is in long[1] bits 1..6: store 1.
    let mut longs = vec![0u64; 320];
    let set_unaligned = |arr: &mut [u64], idx: usize, val: u64| {
        let bit_pos = idx * 5;
        let start_long = bit_pos >> 6;
        let start_bit = bit_pos & 63;
        arr[start_long] |= val << start_bit;
        if start_bit + 5 > 64 {
            arr[start_long + 1] |= val >> (64 - start_bit);
        }
    };
    set_unaligned(&mut longs, 12, 17);
    set_unaligned(&mut longs, 13, 1);
    push_nbt_long_array(&mut buf, "BlockStates", &longs);
    buf.push(TAG_END); // Section 0

    buf.push(TAG_END); // Level
    buf.push(TAG_END); // root

    let sections = ChunkParser::parse_chunk(&buf, 0, 15).expect("parse 1.14 chunk");
    assert_eq!(sections.len(), 1);
    let sec = &sections[0];
    // i=12 -> lx=12, ly=0, lz=0; grass_path (<2680) -> dirt_path
    assert_eq!(sec.get_local_state(12, 0, 0), "minecraft:dirt_path");
    assert_eq!(sec.get_local_state(13, 0, 0), "minecraft:stone");
    assert_eq!(sec.get_local_state(0, 0, 0), "minecraft:air");

    let biomes = sec.biomes.as_ref().expect("1.14 biomes must exist");
    assert_eq!(
        biomes.get_quart_biome(0, 0, 0),
        Some("minecraft:windswept_hills")
    );
    assert_eq!(
        biomes.get_quart_biome(3, 3, 3),
        Some("minecraft:snowy_plains")
    );
}

#[test]
fn test_parse_mc_26_4_compact_string_and_heterogeneous_palettes() {
    use crate::nbt::*;

    let mut buf = Vec::new();
    push_nbt_header(&mut buf, TAG_COMPOUND, "");
    push_nbt_int(&mut buf, "DataVersion", 5136);
    push_nbt_int(&mut buf, "xPos", 1);
    push_nbt_int(&mut buf, "zPos", -3);

    push_nbt_header(&mut buf, TAG_LIST, "sections");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&2i32.to_be_bytes());

    // Section Y=0: homogeneous default-state TAG_LIST<TAG_STRING> palette
    push_nbt_header(&mut buf, TAG_BYTE, "Y");
    buf.push(0);
    push_nbt_header(&mut buf, TAG_COMPOUND, "block_states");
    push_nbt_header(&mut buf, TAG_LIST, "palette");
    buf.push(TAG_STRING);
    buf.extend_from_slice(&3i32.to_be_bytes());
    for s in ["minecraft:air", "minecraft:stone", "minecraft:deepslate"] {
        buf.extend_from_slice(&(s.len() as u16).to_be_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    let mut longs0 = vec![0u64; 256];
    // i=0 -> pal 1 (stone), i=1 -> pal 2 (deepslate)
    longs0[0] = 1 | (2 << 4);
    push_nbt_long_array(&mut buf, "data", &longs0);
    buf.push(TAG_END); // block_states
    buf.push(TAG_END); // Section 0

    // Section Y=1: heterogeneous TAG_LIST<TAG_COMPOUND> ({ "": id } + { id, properties })
    push_nbt_header(&mut buf, TAG_BYTE, "Y");
    buf.push(1);
    push_nbt_header(&mut buf, TAG_COMPOUND, "block_states");
    push_nbt_header(&mut buf, TAG_LIST, "palette");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&3i32.to_be_bytes());
    // Entry 0: { "": "minecraft:air" }
    push_nbt_string(&mut buf, "", "minecraft:air");
    buf.push(TAG_END);
    // Entry 1: { "": "minecraft:grass_block" }
    push_nbt_string(&mut buf, "", "minecraft:grass_block");
    buf.push(TAG_END);
    // Entry 2: { "id": "minecraft:grass_block", "properties": { "snowy": "true" } }
    push_nbt_string(&mut buf, "id", "minecraft:grass_block");
    push_nbt_header(&mut buf, TAG_COMPOUND, "properties");
    push_nbt_string(&mut buf, "snowy", "true");
    buf.push(TAG_END); // properties
    buf.push(TAG_END); // Entry 2

    let mut longs1 = vec![0u64; 256];
    // i=0 -> pal 1 (grass_block), i=1 -> pal 2 (grass_block[snowy=true])
    longs1[0] = 1 | (2 << 4);
    push_nbt_long_array(&mut buf, "data", &longs1);
    buf.push(TAG_END); // block_states
    buf.push(TAG_END); // Section 1

    buf.push(TAG_END); // root

    let sections = ChunkParser::parse_chunk(&buf, -4, 19).expect("parse 26.4 chunk");
    assert_eq!(sections.len(), 2);

    assert_eq!(sections[0].coord, IVec3::new(1, 0, -3));
    assert_eq!(sections[0].get_local_state(0, 0, 0), "minecraft:stone");
    assert_eq!(sections[0].get_local_state(1, 0, 0), "minecraft:deepslate");
    assert_eq!(sections[0].get_local_state(2, 0, 0), "minecraft:air");

    assert_eq!(sections[1].coord, IVec3::new(1, 1, -3));
    assert_eq!(
        sections[1].get_local_state(0, 0, 0),
        "minecraft:grass_block"
    );
    assert_eq!(
        sections[1].get_local_state(1, 0, 0),
        "minecraft:grass_block[snowy=true]"
    );
    assert_eq!(sections[1].get_local_state(2, 0, 0), "minecraft:air");
}

#[test]
fn test_missing_data_with_air_first_palette_returns_empty() {
    use crate::nbt::{TAG_BYTE, TAG_COMPOUND, TAG_END, TAG_LIST};

    let mut buf = Vec::new();
    push_nbt_header(&mut buf, TAG_COMPOUND, "");
    push_nbt_int(&mut buf, "DataVersion", 3953);
    push_nbt_int(&mut buf, "xPos", 0);
    push_nbt_int(&mut buf, "zPos", 0);

    push_nbt_header(&mut buf, TAG_LIST, "sections");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&1i32.to_be_bytes());

    push_nbt_header(&mut buf, TAG_BYTE, "Y");
    buf.push(0);
    push_nbt_header(&mut buf, TAG_COMPOUND, "block_states");
    push_nbt_header(&mut buf, TAG_LIST, "palette");
    buf.push(TAG_COMPOUND);
    buf.extend_from_slice(&2i32.to_be_bytes());
    push_nbt_string(&mut buf, "Name", "minecraft:air");
    buf.push(TAG_END);
    push_nbt_string(&mut buf, "Name", "minecraft:stone");
    buf.push(TAG_END);
    // Intentionally omit `data` array: all 4096 voxels default to palette[0] = minecraft:air
    buf.push(TAG_END); // block_states
    buf.push(TAG_END); // section 0
    buf.push(TAG_END); // root

    let sections = ChunkParser::parse_chunk(&buf, -4, 19).expect("parse section without data");
    assert!(
        sections.is_empty(),
        "Section with palette[0]=air and no data must be skipped as empty"
    );
}

#[test]
fn test_resolve_bits_per_block_handles_uncompacted_palette_over_12_bits() {
    assert_eq!(ChunkParser::resolve_bits_per_block(13, 0, false), 13);
    assert_eq!(ChunkParser::resolve_bits_per_block(13, 0, true), 13);
    assert_eq!(ChunkParser::resolve_bits_per_block(16, 1024, false), 16);
}
