use std::collections::HashMap;

use super::pre_flattening::{LegacySection, SECTION_LEN};
use crate::entities::block_entity::dye_color_id_to_name;
use crate::nbt::NbtCompound;

#[inline]
fn split_state(state: &str) -> (&str, Option<&str>) {
    match state.split_once('[') {
        Some((name, rest)) => (name, Some(rest.trim_end_matches(']'))),
        None => (state, None),
    }
}

#[inline]
fn get_prop<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    let (_, Some(props)) = split_state(state) else {
        return None;
    };
    props.split(',').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then_some(v)
    })
}

fn get_grid_state(grid: &[Option<LegacySection>; SECTION_LEN], pos: usize) -> &str {
    let sec_y = pos >> 12;
    if sec_y >= SECTION_LEN {
        return "minecraft:air";
    }
    match &grid[sec_y] {
        Some(sec) => sec.get_state(pos & 4095),
        None => "minecraft:air",
    }
}

fn set_grid_state(grid: &mut [Option<LegacySection>; SECTION_LEN], pos: usize, state: &str) {
    let sec_y = pos >> 12;
    if sec_y < SECTION_LEN {
        if let Some(ref mut sec) = grid[sec_y] {
            sec.set_state(pos & 4095, state);
        }
    }
}

pub(super) fn apply_post_pass_fixups(
    grid: &mut [Option<LegacySection>; SECTION_LEN],
    tile_entities: &HashMap<usize, NbtCompound>,
    converted_from_alpha: bool,
) {
    let work: Vec<(usize, u8)> = grid
        .iter()
        .enumerate()
        .filter_map(|(sy, maybe_sec)| {
            let sec = maybe_sec.as_ref()?;
            let dy = sy << 12;
            Some(
                sec.fix_positions
                    .iter()
                    .map(move |&(id, idx)| (dy | idx as usize, id)),
            )
        })
        .flatten()
        .collect();

    for (pos, raw_id) in work {
        match raw_id {
            2 | 3 | 110 => {
                let target_name = match raw_id {
                    2 => "minecraft:grass_block",
                    3 => "minecraft:podzol",
                    _ => "minecraft:mycelium",
                };
                if split_state(get_grid_state(grid, pos)).0 == target_name && (pos >> 8) < 255 {
                    let above_name = split_state(get_grid_state(grid, pos + 256)).0;
                    if matches!(above_name, "minecraft:snow" | "minecraft:snow_block") {
                        set_grid_state(grid, pos, &format!("{target_name}[snowy=true]"));
                    }
                }
            }
            25 => {
                if let Some(te) = tile_entities.get(&pos) {
                    let powered = te.byte("powered").unwrap_or(0) != 0;
                    let note = te
                        .byte("note")
                        .map(|b| b as i32)
                        .or_else(|| te.int("note"))
                        .unwrap_or(0)
                        .clamp(0, 24);
                    set_grid_state(
                        grid,
                        pos,
                        &format!("minecraft:note_block[note={note},powered={powered}]"),
                    );
                }
            }
            26 => {
                if let Some(te) = tile_entities.get(&pos) {
                    let color = te
                        .int("color")
                        .or_else(|| te.byte("color").map(|b| b as i32))
                        .unwrap_or(14);
                    if (0..16).contains(&color) && color != 14 {
                        let cur = get_grid_state(grid, pos);
                        if let Some(rest) = cur.strip_prefix("minecraft:red_bed") {
                            let cname = dye_color_id_to_name(color);
                            set_grid_state(grid, pos, &format!("minecraft:{cname}_bed{rest}"));
                        }
                    }
                }
            }
            64 | 71 | 193..=197 => {
                let lower = get_grid_state(grid, pos).to_string();
                if get_prop(&lower, "half") == Some("lower") && (pos >> 8) < 255 {
                    let above_pos = pos + 256;
                    let upper = get_grid_state(grid, above_pos).to_string();
                    let name = split_state(&lower).0;
                    if name.ends_with("_door") && name == split_state(&upper).0 {
                        let facing = get_prop(&lower, "facing").unwrap_or("north");
                        let open = get_prop(&lower, "open").unwrap_or("false");
                        let hinge = if converted_from_alpha {
                            "left"
                        } else {
                            get_prop(&upper, "hinge").unwrap_or("left")
                        };
                        let powered = if converted_from_alpha {
                            "false"
                        } else {
                            get_prop(&upper, "powered").unwrap_or("false")
                        };
                        set_grid_state(
                            grid,
                            pos,
                            &format!(
                                "{name}[facing={facing},half=lower,hinge={hinge},open={open},powered={powered}]"
                            ),
                        );
                        set_grid_state(
                            grid,
                            above_pos,
                            &format!(
                                "{name}[facing={facing},half=upper,hinge={hinge},open={open},powered={powered}]"
                            ),
                        );
                    }
                }
            }
            86 => {
                if split_state(get_grid_state(grid, pos)).0 == "minecraft:carved_pumpkin"
                    && (pos >> 8) > 0
                {
                    let below_name = split_state(get_grid_state(grid, pos - 256)).0;
                    if matches!(below_name, "minecraft:grass_block" | "minecraft:dirt") {
                        set_grid_state(grid, pos, "minecraft:pumpkin");
                    }
                }
            }
            140 => {
                if let Some(te) = tile_entities.get(&pos) {
                    let item = te
                        .string("Item")
                        .map(|s| s.as_str().to_string())
                        .unwrap_or_default();
                    let data = te
                        .int("Data")
                        .or_else(|| te.byte("Data").map(|b| b as i32))
                        .unwrap_or(0);
                    let mapped = map_flower_pot(&item, data);
                    set_grid_state(grid, pos, mapped);
                }
            }
            144 => {
                let cur = get_grid_state(grid, pos).to_string();
                let facing = get_prop(&cur, "facing").unwrap_or("up");
                let (skull_type, rot) = match tile_entities.get(&pos) {
                    Some(te) => (
                        te.byte("SkullType")
                            .map(|b| b as i32)
                            .or_else(|| te.int("SkullType"))
                            .unwrap_or(0),
                        te.byte("Rot")
                            .map(|b| b as i32)
                            .or_else(|| te.int("Rot"))
                            .unwrap_or(0)
                            & 15,
                    ),
                    None => (0, 0),
                };
                let (species, suffix) = match skull_type {
                    1 => ("wither_skeleton", "skull"),
                    2 => ("zombie", "head"),
                    3 => ("player", "head"),
                    4 => ("creeper", "head"),
                    5 => ("dragon", "head"),
                    _ => ("skeleton", "skull"),
                };
                let new_state = if matches!(facing, "north" | "south" | "east" | "west") {
                    format!("minecraft:{species}_wall_{suffix}[facing={facing}]")
                } else {
                    format!("minecraft:{species}_{suffix}[rotation={rot}]")
                };
                set_grid_state(grid, pos, &new_state);
            }
            175 => {
                let cur = get_grid_state(grid, pos);
                if get_prop(cur, "half") == Some("upper") && (pos >> 8) > 0 {
                    let below_name = split_state(get_grid_state(grid, pos - 256)).0;
                    if matches!(
                        below_name,
                        "minecraft:sunflower"
                            | "minecraft:lilac"
                            | "minecraft:tall_grass"
                            | "minecraft:large_fern"
                            | "minecraft:rose_bush"
                            | "minecraft:peony"
                    ) {
                        set_grid_state(grid, pos, &format!("{below_name}[half=upper]"));
                    }
                }
            }
            176 | 177 => {
                if let Some(te) = tile_entities.get(&pos) {
                    let raw_base = te
                        .int("Base")
                        .or_else(|| te.byte("Base").map(|b| b as i32))
                        .unwrap_or(15);
                    let color_idx = 15 - raw_base;
                    if (0..16).contains(&color_idx) && color_idx != 0 {
                        let cur = get_grid_state(grid, pos);
                        let cname = dye_color_id_to_name(color_idx);
                        if let Some(rest) = cur.strip_prefix("minecraft:white_") {
                            set_grid_state(grid, pos, &format!("minecraft:{cname}_{rest}"));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn map_flower_pot(item: &str, data: i32) -> &'static str {
    let namespaced = if item.is_empty() || item.contains(':') {
        item
    } else {
        // Handle bare unnamespaced item names if encountered in older saves.
        match item {
            "red_flower" => "minecraft:red_flower",
            "yellow_flower" => "minecraft:yellow_flower",
            "sapling" => "minecraft:sapling",
            "red_mushroom" => "minecraft:red_mushroom",
            "brown_mushroom" => "minecraft:brown_mushroom",
            "deadbush" => "minecraft:deadbush",
            "tallgrass" => "minecraft:tallgrass",
            "cactus" => "minecraft:cactus",
            _ => item,
        }
    };
    match (namespaced, data) {
        ("minecraft:red_flower", 0) => "minecraft:potted_poppy",
        ("minecraft:red_flower", 1) => "minecraft:potted_blue_orchid",
        ("minecraft:red_flower", 2) => "minecraft:potted_allium",
        ("minecraft:red_flower", 3) => "minecraft:potted_azure_bluet",
        ("minecraft:red_flower", 4) => "minecraft:potted_red_tulip",
        ("minecraft:red_flower", 5) => "minecraft:potted_orange_tulip",
        ("minecraft:red_flower", 6) => "minecraft:potted_white_tulip",
        ("minecraft:red_flower", 7) => "minecraft:potted_pink_tulip",
        ("minecraft:red_flower", 8) => "minecraft:potted_oxeye_daisy",
        ("minecraft:yellow_flower", 0) => "minecraft:potted_dandelion",
        ("minecraft:sapling", 0) => "minecraft:potted_oak_sapling",
        ("minecraft:sapling", 1) => "minecraft:potted_spruce_sapling",
        ("minecraft:sapling", 2) => "minecraft:potted_birch_sapling",
        ("minecraft:sapling", 3) => "minecraft:potted_jungle_sapling",
        ("minecraft:sapling", 4) => "minecraft:potted_acacia_sapling",
        ("minecraft:sapling", 5) => "minecraft:potted_dark_oak_sapling",
        ("minecraft:red_mushroom", 0) => "minecraft:potted_red_mushroom",
        ("minecraft:brown_mushroom", 0) => "minecraft:potted_brown_mushroom",
        ("minecraft:deadbush", 0) => "minecraft:potted_dead_bush",
        ("minecraft:tallgrass", 2) => "minecraft:potted_fern",
        ("minecraft:cactus", 0) => "minecraft:potted_cactus",
        _ => "minecraft:flower_pot",
    }
}
