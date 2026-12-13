//! DataVersion-aware Minecraft item ID flattening and historical rename table.
//!
//! Mirrors Mojang's `ItemStackTheFlatteningFix` (`DataVersion < 1451`, pre-1.13) plus
//! post-1.13 canonical item renames (`rose_red -> red_dye`, `sign -> oak_sign`,
//! `grass -> short_grass`, `scute -> turtle_scute`, `chain -> iron_chain`, etc.) so items
//! displayed inside historical `ItemFrame` entities resolve cleanly against modern models.

use crate::entities::block_entity::dye_color_id_to_name;

/// Canonical `DataVersion` threshold for 1.13 item flattening (`ItemStackTheFlatteningFix`).
pub(crate) const DV_ITEM_FLATTENING: i32 = 1451;

const DYE_COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

#[inline]
fn color_by_meta(damage: i32) -> &'static str {
    DYE_COLORS[(damage.clamp(0, 15)) as usize]
}

use crate::legacy::upgrade::UpgradeContext;

/// Upgrades a raw item identifier (and pre-1.13 `Damage` metadata) bounded by `ctx`.
pub(crate) fn upgrade_legacy_item_id(raw_id: &str, damage: i32, ctx: UpgradeContext) -> String {
    let namespaced = if raw_id.contains(':') {
        raw_id.to_string()
    } else {
        format!("minecraft:{raw_id}")
    };

    let Some(clean) = namespaced.strip_prefix("minecraft:") else {
        return namespaced;
    };

    let flattened: String = if ctx.data_version < DV_ITEM_FLATTENING {
        flatten_pre_1_13_item(clean, damage).unwrap_or_else(|| namespaced.clone())
    } else {
        namespaced
    };

    upgrade_post_1_13_item_renames(flattened, ctx)
}

/// Pre-1.13 (`DataVersion < 1451`) `ItemStackTheFlatteningFix` mapping.
fn flatten_pre_1_13_item(clean: &str, damage: i32) -> Option<String> {
    let mapped_static: Option<&'static str> = match (clean, damage) {
        ("stone", 0) => Some("minecraft:stone"),
        ("stone", 1) => Some("minecraft:granite"),
        ("stone", 2) => Some("minecraft:polished_granite"),
        ("stone", 3) => Some("minecraft:diorite"),
        ("stone", 4) => Some("minecraft:polished_diorite"),
        ("stone", 5) => Some("minecraft:andesite"),
        ("stone", 6) => Some("minecraft:polished_andesite"),
        ("dirt", 0) => Some("minecraft:dirt"),
        ("dirt", 1) => Some("minecraft:coarse_dirt"),
        ("dirt", 2) => Some("minecraft:podzol"),
        ("leaves", 0) => Some("minecraft:oak_leaves"),
        ("leaves", 1) => Some("minecraft:spruce_leaves"),
        ("leaves", 2) => Some("minecraft:birch_leaves"),
        ("leaves", 3) => Some("minecraft:jungle_leaves"),
        ("leaves2", 0) => Some("minecraft:acacia_leaves"),
        ("leaves2", 1) => Some("minecraft:dark_oak_leaves"),
        ("log", 0) => Some("minecraft:oak_log"),
        ("log", 1) => Some("minecraft:spruce_log"),
        ("log", 2) => Some("minecraft:birch_log"),
        ("log", 3) => Some("minecraft:jungle_log"),
        ("log2", 0) => Some("minecraft:acacia_log"),
        ("log2", 1) => Some("minecraft:dark_oak_log"),
        ("sapling", 0) => Some("minecraft:oak_sapling"),
        ("sapling", 1) => Some("minecraft:spruce_sapling"),
        ("sapling", 2) => Some("minecraft:birch_sapling"),
        ("sapling", 3) => Some("minecraft:jungle_sapling"),
        ("sapling", 4) => Some("minecraft:acacia_sapling"),
        ("sapling", 5) => Some("minecraft:dark_oak_sapling"),
        ("planks", 0) => Some("minecraft:oak_planks"),
        ("planks", 1) => Some("minecraft:spruce_planks"),
        ("planks", 2) => Some("minecraft:birch_planks"),
        ("planks", 3) => Some("minecraft:jungle_planks"),
        ("planks", 4) => Some("minecraft:acacia_planks"),
        ("planks", 5) => Some("minecraft:dark_oak_planks"),
        ("sand", 0) => Some("minecraft:sand"),
        ("sand", 1) => Some("minecraft:red_sand"),
        ("quartz_block", 0) => Some("minecraft:quartz_block"),
        ("quartz_block", 1) => Some("minecraft:chiseled_quartz_block"),
        ("quartz_block", 2) => Some("minecraft:quartz_pillar"),
        ("anvil", 0) => Some("minecraft:anvil"),
        ("anvil", 1) => Some("minecraft:chipped_anvil"),
        ("anvil", 2) => Some("minecraft:damaged_anvil"),
        ("hardened_clay", _) => Some("minecraft:terracotta"),
        ("silver_glazed_terracotta", _) => Some("minecraft:light_gray_glazed_terracotta"),
        ("silver_shulker_box", _) => Some("minecraft:light_gray_shulker_box"),
        ("prismarine", 0) => Some("minecraft:prismarine"),
        ("prismarine", 1) => Some("minecraft:prismarine_bricks"),
        ("prismarine", 2) => Some("minecraft:dark_prismarine"),
        ("cobblestone_wall", 0) => Some("minecraft:cobblestone_wall"),
        ("cobblestone_wall", 1) => Some("minecraft:mossy_cobblestone_wall"),
        ("sandstone", 0) => Some("minecraft:sandstone"),
        ("sandstone", 1) => Some("minecraft:chiseled_sandstone"),
        ("sandstone", 2) => Some("minecraft:cut_sandstone"),
        ("red_sandstone", 0) => Some("minecraft:red_sandstone"),
        ("red_sandstone", 1) => Some("minecraft:chiseled_red_sandstone"),
        ("red_sandstone", 2) => Some("minecraft:cut_red_sandstone"),
        ("stonebrick", 0) => Some("minecraft:stone_bricks"),
        ("stonebrick", 1) => Some("minecraft:mossy_stone_bricks"),
        ("stonebrick", 2) => Some("minecraft:cracked_stone_bricks"),
        ("stonebrick", 3) => Some("minecraft:chiseled_stone_bricks"),
        ("monster_egg", 0) => Some("minecraft:infested_stone"),
        ("monster_egg", 1) => Some("minecraft:infested_cobblestone"),
        ("monster_egg", 2) => Some("minecraft:infested_stone_bricks"),
        ("monster_egg", 3) => Some("minecraft:infested_mossy_stone_bricks"),
        ("monster_egg", 4) => Some("minecraft:infested_cracked_stone_bricks"),
        ("monster_egg", 5) => Some("minecraft:infested_chiseled_stone_bricks"),
        ("yellow_flower", _) => Some("minecraft:dandelion"),
        ("red_flower", 0) => Some("minecraft:poppy"),
        ("red_flower", 1) => Some("minecraft:blue_orchid"),
        ("red_flower", 2) => Some("minecraft:allium"),
        ("red_flower", 3) => Some("minecraft:azure_bluet"),
        ("red_flower", 4) => Some("minecraft:red_tulip"),
        ("red_flower", 5) => Some("minecraft:orange_tulip"),
        ("red_flower", 6) => Some("minecraft:white_tulip"),
        ("red_flower", 7) => Some("minecraft:pink_tulip"),
        ("red_flower", 8) => Some("minecraft:oxeye_daisy"),
        ("double_plant", 0) => Some("minecraft:sunflower"),
        ("double_plant", 1) => Some("minecraft:lilac"),
        ("double_plant", 2) => Some("minecraft:tall_grass"),
        ("double_plant", 3) => Some("minecraft:large_fern"),
        ("double_plant", 4) => Some("minecraft:rose_bush"),
        ("double_plant", 5) => Some("minecraft:peony"),
        ("deadbush", _) => Some("minecraft:dead_bush"),
        ("tallgrass", 0) => Some("minecraft:dead_bush"),
        ("tallgrass", 1) => Some("minecraft:short_grass"),
        ("tallgrass", 2) => Some("minecraft:fern"),
        ("sponge", 0) => Some("minecraft:sponge"),
        ("sponge", 1) => Some("minecraft:wet_sponge"),
        ("stone_slab", 0) => Some("minecraft:smooth_stone_slab"),
        ("stone_slab", 1) => Some("minecraft:sandstone_slab"),
        ("stone_slab", 2) => Some("minecraft:petrified_oak_slab"),
        ("stone_slab", 3) => Some("minecraft:cobblestone_slab"),
        ("stone_slab", 4) => Some("minecraft:brick_slab"),
        ("stone_slab", 5) => Some("minecraft:stone_brick_slab"),
        ("stone_slab", 6) => Some("minecraft:nether_brick_slab"),
        ("stone_slab", 7) => Some("minecraft:quartz_slab"),
        ("stone_slab2", _) => Some("minecraft:red_sandstone_slab"),
        ("wooden_slab", 0) => Some("minecraft:oak_slab"),
        ("wooden_slab", 1) => Some("minecraft:spruce_slab"),
        ("wooden_slab", 2) => Some("minecraft:birch_slab"),
        ("wooden_slab", 3) => Some("minecraft:jungle_slab"),
        ("wooden_slab", 4) => Some("minecraft:acacia_slab"),
        ("wooden_slab", 5) => Some("minecraft:dark_oak_slab"),
        ("coal", 0) => Some("minecraft:coal"),
        ("coal", 1) => Some("minecraft:charcoal"),
        ("fish", 0) => Some("minecraft:cod"),
        ("fish", 1) => Some("minecraft:salmon"),
        ("fish", 2) => Some("minecraft:tropical_fish"),
        ("fish", 3) => Some("minecraft:pufferfish"),
        ("cooked_fish", 0) => Some("minecraft:cooked_cod"),
        ("cooked_fish", 1) => Some("minecraft:cooked_salmon"),
        ("skull", 0) => Some("minecraft:skeleton_skull"),
        ("skull", 1) => Some("minecraft:wither_skeleton_skull"),
        ("skull", 2) => Some("minecraft:zombie_head"),
        ("skull", 3) => Some("minecraft:player_head"),
        ("skull", 4) => Some("minecraft:creeper_head"),
        ("skull", 5) => Some("minecraft:dragon_head"),
        ("golden_apple", 0) => Some("minecraft:golden_apple"),
        ("golden_apple", 1) => Some("minecraft:enchanted_golden_apple"),
        ("fireworks", _) => Some("minecraft:firework_rocket"),
        ("firework_charge", _) => Some("minecraft:firework_star"),
        ("dye", 0) => Some("minecraft:ink_sac"),
        ("dye", 1) => Some("minecraft:red_dye"),
        ("dye", 2) => Some("minecraft:green_dye"),
        ("dye", 3) => Some("minecraft:cocoa_beans"),
        ("dye", 4) => Some("minecraft:lapis_lazuli"),
        ("dye", 5) => Some("minecraft:purple_dye"),
        ("dye", 6) => Some("minecraft:cyan_dye"),
        ("dye", 7) => Some("minecraft:light_gray_dye"),
        ("dye", 8) => Some("minecraft:gray_dye"),
        ("dye", 9) => Some("minecraft:pink_dye"),
        ("dye", 10) => Some("minecraft:lime_dye"),
        ("dye", 11) => Some("minecraft:yellow_dye"),
        ("dye", 12) => Some("minecraft:light_blue_dye"),
        ("dye", 13) => Some("minecraft:magenta_dye"),
        ("dye", 14) => Some("minecraft:orange_dye"),
        ("dye", 15) => Some("minecraft:bone_meal"),
        ("fence", _) => Some("minecraft:oak_fence"),
        ("fence_gate", _) => Some("minecraft:oak_fence_gate"),
        ("wooden_door", _) => Some("minecraft:oak_door"),
        ("boat", _) => Some("minecraft:oak_boat"),
        ("lit_pumpkin", _) => Some("minecraft:jack_o_lantern"),
        ("pumpkin", _) => Some("minecraft:carved_pumpkin"),
        ("trapdoor", _) => Some("minecraft:oak_trapdoor"),
        ("nether_brick", _) => Some("minecraft:nether_bricks"),
        ("red_nether_brick", _) => Some("minecraft:red_nether_bricks"),
        ("netherbrick", _) => Some("minecraft:nether_brick"),
        ("wooden_button", _) => Some("minecraft:oak_button"),
        ("wooden_pressure_plate", _) => Some("minecraft:oak_pressure_plate"),
        ("noteblock", _) => Some("minecraft:note_block"),
        ("grass", _) => Some("minecraft:grass_block"),
        ("brick_block", _) => Some("minecraft:bricks"),
        ("end_bricks", _) => Some("minecraft:end_stone_bricks"),
        ("golden_rail", _) => Some("minecraft:powered_rail"),
        ("magma", _) => Some("minecraft:magma_block"),
        ("quartz_ore", _) => Some("minecraft:nether_quartz_ore"),
        ("reeds", _) => Some("minecraft:sugar_cane"),
        ("slime", _) => Some("minecraft:slime_block"),
        ("stone_stairs", _) => Some("minecraft:cobblestone_stairs"),
        ("waterlily", _) => Some("minecraft:lily_pad"),
        ("web", _) => Some("minecraft:cobweb"),
        ("snow", _) => Some("minecraft:snow_block"),
        ("snow_layer", _) => Some("minecraft:snow"),
        ("record_11", _) => Some("minecraft:music_disc_11"),
        ("record_13", _) => Some("minecraft:music_disc_13"),
        ("record_blocks", _) => Some("minecraft:music_disc_blocks"),
        ("record_cat", _) => Some("minecraft:music_disc_cat"),
        ("record_chirp", _) => Some("minecraft:music_disc_chirp"),
        ("record_far", _) => Some("minecraft:music_disc_far"),
        ("record_mall", _) => Some("minecraft:music_disc_mall"),
        ("record_mellohi", _) => Some("minecraft:music_disc_mellohi"),
        ("record_stal", _) => Some("minecraft:music_disc_stal"),
        ("record_strad", _) => Some("minecraft:music_disc_strad"),
        ("record_wait", _) => Some("minecraft:music_disc_wait"),
        ("record_ward", _) => Some("minecraft:music_disc_ward"),
        _ => None,
    };
    if let Some(s) = mapped_static {
        return Some(s.to_string());
    }

    match clean {
        "wool" => Some(format!("minecraft:{}_wool", color_by_meta(damage))),
        "carpet" => Some(format!("minecraft:{}_carpet", color_by_meta(damage))),
        "stained_hardened_clay" => Some(format!("minecraft:{}_terracotta", color_by_meta(damage))),
        "stained_glass" => Some(format!("minecraft:{}_stained_glass", color_by_meta(damage))),
        "stained_glass_pane" => Some(format!(
            "minecraft:{}_stained_glass_pane",
            color_by_meta(damage)
        )),
        "concrete" => Some(format!("minecraft:{}_concrete", color_by_meta(damage))),
        "concrete_powder" => Some(format!(
            "minecraft:{}_concrete_powder",
            color_by_meta(damage)
        )),
        "bed" => Some(format!("minecraft:{}_bed", color_by_meta(damage))),
        // Pre-1.13 banner item Damage uses inverted dye color (`15 - damage`: 15=white .. 0=black).
        "banner" => Some(format!(
            "minecraft:{}_banner",
            dye_color_id_to_name(15 - damage.clamp(0, 15))
        )),
        _ => None,
    }
}

/// Post-1.13 vanilla item renames bounded by `ctx`.
fn upgrade_post_1_13_item_renames(item_id: String, ctx: UpgradeContext) -> String {
    let Some(clean) = item_id.strip_prefix("minecraft:") else {
        return item_id;
    };
    let renamed = match clean {
        "cactus_green" if ctx.should_apply(1929) => Some("minecraft:green_dye"),
        "rose_red" if ctx.should_apply(1929) => Some("minecraft:red_dye"),
        "dandelion_yellow" if ctx.should_apply(1929) => Some("minecraft:yellow_dye"),
        "sign" if ctx.should_apply(1931) => Some("minecraft:oak_sign"),
        "stone_slab" if ctx.should_apply(1920) => Some("minecraft:smooth_stone_slab"),
        "clownfish" if ctx.should_apply(1510) => Some("minecraft:tropical_fish"),
        "grass" if ctx.should_apply(3685) => Some("minecraft:short_grass"),
        "scute" if ctx.should_apply(3800) => Some("minecraft:turtle_scute"),
        "chain" if ctx.should_apply(4541) => Some("minecraft:iron_chain"),
        "ocean_explorer_map" if ctx.should_apply(5012) => Some("minecraft:ocean_monument_map"),
        "swamp_explorer_map" if ctx.should_apply(5012) => Some("minecraft:swamp_hut_map"),
        "trial_explorer_map" if ctx.should_apply(5012) => {
            Some("minecraft:buried_trial_chambers_map")
        }
        "woodland_explorer_map" if ctx.should_apply(5012) => Some("minecraft:woodland_mansion_map"),
        "jungle_explorer_map" if ctx.should_apply(5012) => Some("minecraft:jungle_pyramid_map"),
        _ => None,
    };
    renamed.map(str::to_string).unwrap_or(item_id)
}
