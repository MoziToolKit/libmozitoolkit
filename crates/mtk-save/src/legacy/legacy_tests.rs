use super::*;
use crate::nbt::*;

fn set_nibble(buf: &mut [u8], idx: usize, val: u8) {
    let byte_idx = idx >> 1;
    if (idx & 1) == 0 {
        buf[byte_idx] = (buf[byte_idx] & 0xF0) | (val & 0x0F);
    } else {
        buf[byte_idx] = (buf[byte_idx] & 0x0F) | ((val & 0x0F) << 4);
    }
}

#[test]
fn test_parse_1_12_2_chunk_with_blocks_data_biomes_and_tile_entities() {
    let mut blocks = vec![0u8; SECTION_VOLUME];
    let mut data = vec![0u8; 2048];
    let mut set_blk = |x: usize, y: usize, z: usize, id: u8, meta: u8| {
        let idx = (y << 8) | (z << 4) | x;
        blocks[idx] = id;
        set_nibble(&mut data, idx, meta);
    };

    // (0,0,0): stone (id=1, meta=0)
    set_blk(0, 0, 0, 1, 0);
    // (1,0,0): colored bed foot (id=26, meta=0 south) -> TileEntity color=11 (blue)
    set_blk(1, 0, 0, 26, 0);
    // (2,0,0): standing banner (id=176, meta=10) -> TileEntity Base=1 (15-1=14 red)
    set_blk(2, 0, 0, 176, 10);
    // (3,0,0): player skull (id=144, meta=1 up) -> TileEntity SkullType=3, Rot=8
    set_blk(3, 0, 0, 144, 1);
    // (4,0,0): dragon wall skull (id=144, meta=2 north) -> TileEntity SkullType=5
    set_blk(4, 0, 0, 144, 2);
    // (5,0,0): flower pot (id=140, meta=0) -> TileEntity red_flower/0 -> potted_poppy
    set_blk(5, 0, 0, 140, 0);
    // (6,0,0) & (6,1,0): oak door lower (meta=0 east,open=false) + upper (meta=9 hinge=right,powered=false)
    set_blk(6, 0, 0, 64, 0);
    set_blk(6, 1, 0, 64, 9);
    // (7,0,0) & (7,1,0): double plant tall_grass (meta=2) + upper (meta=8)
    set_blk(7, 0, 0, 175, 2);
    set_blk(7, 1, 0, 175, 8);
    // (8,0,0): powered repeater (id=94, meta=0 south delay=1)
    set_blk(8, 0, 0, 94, 0);
    // (9,0,0): standing sign (id=63, meta=4) -> upgraded to oak_sign
    set_blk(9, 0, 0, 63, 4);

    let mut sec_comp = NbtCompound::new();
    sec_comp
        .entries
        .push((NbtStr::from_borrowed("Y"), NbtTag::Byte(0)));
    sec_comp
        .entries
        .push((NbtStr::from_borrowed("Blocks"), NbtTag::ByteArray(&blocks)));
    sec_comp
        .entries
        .push((NbtStr::from_borrowed("Data"), NbtTag::ByteArray(&data)));

    let mut te_list = Vec::new();
    let make_pos_te = |id: &str, x: i32, y: i32, z: i32| {
        let mut c = NbtCompound::new();
        c.entries.push((
            NbtStr::from_borrowed("id"),
            NbtTag::String(NbtStr::from_owned(id.to_string())),
        ));
        c.entries.push((NbtStr::from_borrowed("x"), NbtTag::Int(x)));
        c.entries.push((NbtStr::from_borrowed("y"), NbtTag::Int(y)));
        c.entries.push((NbtStr::from_borrowed("z"), NbtTag::Int(z)));
        c
    };

    let mut bed_te = make_pos_te("minecraft:bed", 1, 0, 0);
    bed_te
        .entries
        .push((NbtStr::from_borrowed("color"), NbtTag::Int(11)));
    te_list.push(bed_te);

    let mut banner_te = make_pos_te("Banner", 2, 0, 0);
    banner_te
        .entries
        .push((NbtStr::from_borrowed("Base"), NbtTag::Int(1))); // 15-1 = 14 (red)
    let mut pat = NbtCompound::new();
    pat.entries.push((
        NbtStr::from_borrowed("Pattern"),
        NbtTag::String(NbtStr::from_borrowed("cre")),
    ));
    pat.entries
        .push((NbtStr::from_borrowed("Color"), NbtTag::Int(15))); // 15-15 = 0 (white)
    banner_te.entries.push((
        NbtStr::from_borrowed("Patterns"),
        NbtTag::List(NbtList::Compound(vec![pat])),
    ));
    te_list.push(banner_te);

    let mut p_skull = make_pos_te("minecraft:skull", 3, 0, 0);
    p_skull
        .entries
        .push((NbtStr::from_borrowed("SkullType"), NbtTag::Byte(3)));
    p_skull
        .entries
        .push((NbtStr::from_borrowed("Rot"), NbtTag::Byte(8)));
    p_skull.entries.push((
        NbtStr::from_borrowed("ExtraType"),
        NbtTag::String(NbtStr::from_borrowed("Notch")),
    ));
    te_list.push(p_skull);

    let mut d_skull = make_pos_te("minecraft:skull", 4, 0, 0);
    d_skull
        .entries
        .push((NbtStr::from_borrowed("SkullType"), NbtTag::Byte(5)));
    te_list.push(d_skull);

    let mut pot_te = make_pos_te("minecraft:flower_pot", 5, 0, 0);
    pot_te.entries.push((
        NbtStr::from_borrowed("Item"),
        NbtTag::String(NbtStr::from_borrowed("minecraft:red_flower")),
    ));
    pot_te
        .entries
        .push((NbtStr::from_borrowed("Data"), NbtTag::Int(0)));
    te_list.push(pot_te);

    let mut biomes = vec![1u8; 256];
    biomes[(2 << 4) | 2] = 3; // quart (0, *, 0) samples (x=2, z=2): mountains -> windswept_hills

    let mut level = NbtCompound::new();
    level
        .entries
        .push((NbtStr::from_borrowed("xPos"), NbtTag::Int(0)));
    level
        .entries
        .push((NbtStr::from_borrowed("zPos"), NbtTag::Int(0)));
    level
        .entries
        .push((NbtStr::from_borrowed("Biomes"), NbtTag::ByteArray(&biomes)));
    level.entries.push((
        NbtStr::from_borrowed("Sections"),
        NbtTag::List(NbtList::Compound(vec![sec_comp])),
    ));
    level.entries.push((
        NbtStr::from_borrowed("TileEntities"),
        NbtTag::List(NbtList::Compound(te_list)),
    ));

    let sections =
        parse_pre_flattening_chunk(&level, IVec3::ZERO, 0, 15, i32::MAX).expect("parse 1.12 chunk");
    assert_eq!(sections.len(), 1);
    let sec = &sections[0];
    assert!(
        !sec.palette.iter().any(|s| s.contains("FILTER_ME")),
        "palette must not retain %%FILTER_ME%% sentinel entries"
    );
    assert!(
        !sec.palette.iter().any(|s| s == "minecraft:potted_cactus"),
        "palette must compact away overwritten pre-fixup entries"
    );

    assert_eq!(sec.get_local_state(0, 0, 0), "minecraft:stone");
    assert_eq!(
        sec.get_local_state(1, 0, 0),
        "minecraft:blue_bed[facing=south,occupied=false,part=foot]"
    );
    assert_eq!(
        sec.get_local_state(2, 0, 0),
        "minecraft:red_banner[rotation=10]"
    );
    assert_eq!(
        sec.get_local_state(3, 0, 0),
        "minecraft:player_head[rotation=8]"
    );
    assert_eq!(
        sec.get_local_state(4, 0, 0),
        "minecraft:dragon_wall_head[facing=north]"
    );
    assert_eq!(sec.get_local_state(5, 0, 0), "minecraft:potted_poppy");
    assert_eq!(
        sec.get_local_state(6, 0, 0),
        "minecraft:oak_door[facing=east,half=lower,hinge=right,open=false,powered=false]"
    );
    assert_eq!(
        sec.get_local_state(6, 1, 0),
        "minecraft:oak_door[facing=east,half=upper,hinge=right,open=false,powered=false]"
    );
    assert_eq!(
        sec.get_local_state(7, 0, 0),
        "minecraft:tall_grass[half=lower]"
    );
    assert_eq!(
        sec.get_local_state(7, 1, 0),
        "minecraft:tall_grass[half=upper]"
    );
    assert_eq!(
        sec.get_local_state(8, 0, 0),
        "minecraft:repeater[delay=1,facing=south,locked=false,powered=true]"
    );
    assert_eq!(
        sec.get_local_state(9, 0, 0),
        "minecraft:oak_sign[rotation=4]"
    );

    let sec_biomes = sec.biomes.as_ref().expect("1.12 biomes must exist");
    assert_eq!(
        sec_biomes.get_quart_biome(0, 0, 0),
        Some("minecraft:windswept_hills")
    );

    match sec
        .get_block_entity(block_index(2, 0, 0) as u16)
        .expect("banner BE")
    {
        mtk_voxel_storage::BlockEntityData::Banner {
            base_color,
            patterns,
        } => {
            assert_eq!(base_color, "red");
            assert_eq!(patterns[0].pattern, "cre");
            assert_eq!(patterns[0].color, "white");
        }
        _ => panic!("Expected Banner"),
    }
    match sec
        .get_block_entity(block_index(4, 0, 0) as u16)
        .expect("dragon skull BE")
    {
        mtk_voxel_storage::BlockEntityData::Skull { kind, .. } => {
            assert_eq!(*kind, mtk_model::skull::SkullKind::Dragon);
        }
        _ => panic!("Expected Dragon Skull"),
    }
}
