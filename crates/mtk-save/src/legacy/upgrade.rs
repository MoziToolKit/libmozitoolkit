//! DataVersion-driven upgrade rules for legacy Minecraft block states and biomes (1.13+).
//!
//! Translates historical block names, block properties, numeric biome IDs, and biome names
//! to modern canonical identifiers so modern resource packs and `mtk-material` palettes resolve
//! them uniformly without exposing version differences above `mtk-save`.

pub(crate) use super::block_renames::upgrade_block_state;

/// Bounded Minecraft DataVersion upgrade context (`data_version -> target_data_version`).
///
/// Every block, block-entity, item, and biome migration in `mtk-save` goes through
/// [`Self::should_apply`], guaranteeing no decoder ever overshoots the active base pack's
/// `world_version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UpgradeContext {
    pub data_version: i32,
    pub target_data_version: i32,
}

impl UpgradeContext {
    #[inline]
    pub(crate) const fn new(data_version: i32, target_data_version: i32) -> Self {
        Self {
            data_version,
            target_data_version,
        }
    }

    #[inline]
    pub(crate) const fn latest(data_version: i32) -> Self {
        Self {
            data_version,
            target_data_version: i32::MAX,
        }
    }

    /// Returns `true` iff a migration introduced at `threshold` applies:
    /// the source chunk is older than `threshold` AND the target base pack is at least `threshold`.
    #[inline]
    pub(crate) const fn should_apply(self, threshold: i32) -> bool {
        self.data_version > 0
            && self.data_version < threshold
            && threshold <= self.target_data_version
    }
}

/// Maps a pre-1.18 numeric biome ID (`0..=255`) to its modern canonical biome identifier.
pub(crate) fn biome_name_from_legacy_id(id: i32) -> &'static str {
    match id & 0xFF {
        0 => "minecraft:ocean",
        1 => "minecraft:plains",
        2 | 17 | 130 => "minecraft:desert",
        3 | 20 => "minecraft:windswept_hills",
        4 | 18 => "minecraft:forest",
        5 | 19 | 133 => "minecraft:taiga",
        6 | 134 => "minecraft:swamp",
        7 => "minecraft:river",
        8 => "minecraft:nether_wastes",
        9 => "minecraft:the_end",
        10 => "minecraft:frozen_ocean",
        11 => "minecraft:frozen_river",
        12 | 13 | 129 => {
            if (id & 0xFF) == 129 {
                "minecraft:sunflower_plains"
            } else {
                "minecraft:snowy_plains"
            }
        }
        14 | 15 => "minecraft:mushroom_fields",
        16 => "minecraft:beach",
        21 | 22 | 149 => "minecraft:jungle",
        23 | 151 => "minecraft:sparse_jungle",
        24 => "minecraft:deep_ocean",
        25 => "minecraft:stony_shore",
        26 => "minecraft:snowy_beach",
        27 | 28 => "minecraft:birch_forest",
        29 | 157 => "minecraft:dark_forest",
        30 | 31 | 158 => "minecraft:snowy_taiga",
        32 | 33 => "minecraft:old_growth_pine_taiga",
        34 => "minecraft:windswept_forest",
        35 => "minecraft:savanna",
        36 => "minecraft:savanna_plateau",
        37 | 39 | 167 => "minecraft:badlands",
        38 | 166 => "minecraft:wooded_badlands",
        40 => "minecraft:small_end_islands",
        41 => "minecraft:end_midlands",
        42 => "minecraft:end_highlands",
        43 => "minecraft:end_barrens",
        44 | 47 => "minecraft:warm_ocean",
        45 => "minecraft:lukewarm_ocean",
        46 => "minecraft:cold_ocean",
        48 => "minecraft:deep_lukewarm_ocean",
        49 => "minecraft:deep_cold_ocean",
        50 => "minecraft:deep_frozen_ocean",
        127 => "minecraft:the_void",
        131 | 162 => "minecraft:windswept_gravelly_hills",
        132 => "minecraft:flower_forest",
        140 => "minecraft:ice_spikes",
        155 | 156 => "minecraft:old_growth_birch_forest",
        160 | 161 => "minecraft:old_growth_spruce_taiga",
        163 | 164 => "minecraft:windswept_savanna",
        165 => "minecraft:eroded_badlands",
        168 | 169 => "minecraft:bamboo_jungle",
        170 => "minecraft:soul_sand_valley",
        171 => "minecraft:crimson_forest",
        172 => "minecraft:warped_forest",
        173 => "minecraft:basalt_deltas",
        174 => "minecraft:dripstone_caves",
        175 => "minecraft:lush_caves",
        177 => "minecraft:meadow",
        178 => "minecraft:grove",
        179 => "minecraft:snowy_slopes",
        180 => "minecraft:frozen_peaks",
        181 => "minecraft:jagged_peaks",
        182 => "minecraft:stony_peaks",
        _ => "minecraft:plains",
    }
}

/// Ensures `id` has an explicit namespace (`minecraft:` if none is present).
pub(super) fn ensure_namespaced(id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Upgrades a biome identifier bounded by `ctx`.
pub(crate) fn upgrade_biome_name(name: &str, ctx: UpgradeContext) -> String {
    let mut current = ensure_namespaced(name);
    if ctx.data_version <= 0 || ctx.data_version >= ctx.target_data_version {
        return current;
    }

    if ctx.should_apply(2552) && current == "minecraft:nether" {
        current = "minecraft:nether_wastes".to_string();
    }

    if ctx.should_apply(2838) {
        let renamed = match current.as_str() {
            "minecraft:badlands_plateau" => Some("minecraft:badlands"),
            "minecraft:bamboo_jungle_hills" => Some("minecraft:bamboo_jungle"),
            "minecraft:birch_forest_hills" => Some("minecraft:birch_forest"),
            "minecraft:dark_forest_hills" => Some("minecraft:dark_forest"),
            "minecraft:desert_hills" | "minecraft:desert_lakes" => Some("minecraft:desert"),
            "minecraft:giant_spruce_taiga_hills" | "minecraft:giant_spruce_taiga" => {
                Some("minecraft:old_growth_spruce_taiga")
            }
            "minecraft:giant_tree_taiga_hills" | "minecraft:giant_tree_taiga" => {
                Some("minecraft:old_growth_pine_taiga")
            }
            "minecraft:gravelly_mountains" | "minecraft:modified_gravelly_mountains" => {
                Some("minecraft:windswept_gravelly_hills")
            }
            "minecraft:jungle_edge" | "minecraft:modified_jungle_edge" => {
                Some("minecraft:sparse_jungle")
            }
            "minecraft:jungle_hills" | "minecraft:modified_jungle" => Some("minecraft:jungle"),
            "minecraft:modified_badlands_plateau" => Some("minecraft:badlands"),
            "minecraft:modified_wooded_badlands_plateau" => Some("minecraft:wooded_badlands"),
            "minecraft:mountain_edge" | "minecraft:mountains" => Some("minecraft:windswept_hills"),
            "minecraft:mushroom_field_shore" => Some("minecraft:mushroom_fields"),
            "minecraft:shattered_savanna" | "minecraft:shattered_savanna_plateau" => {
                Some("minecraft:windswept_savanna")
            }
            "minecraft:snowy_mountains" | "minecraft:snowy_tundra" => {
                Some("minecraft:snowy_plains")
            }
            "minecraft:snowy_taiga_hills" | "minecraft:snowy_taiga_mountains" => {
                Some("minecraft:snowy_taiga")
            }
            "minecraft:stone_shore" => Some("minecraft:stony_shore"),
            "minecraft:swamp_hills" => Some("minecraft:swamp"),
            "minecraft:taiga_hills" | "minecraft:taiga_mountains" => Some("minecraft:taiga"),
            "minecraft:tall_birch_forest" | "minecraft:tall_birch_hills" => {
                Some("minecraft:old_growth_birch_forest")
            }
            "minecraft:wooded_badlands_plateau" => Some("minecraft:wooded_badlands"),
            "minecraft:wooded_hills" => Some("minecraft:forest"),
            "minecraft:wooded_mountains" => Some("minecraft:windswept_forest"),
            "minecraft:lofty_peaks" => Some("minecraft:jagged_peaks"),
            "minecraft:snowcapped_peaks" => Some("minecraft:frozen_peaks"),
            _ => None,
        };
        if let Some(target) = renamed {
            current = target.to_string();
        }
    }

    if ctx.should_apply(2843) && current == "minecraft:deep_warm_ocean" {
        current = "minecraft:warm_ocean".to_string();
    }

    current
}

#[cfg(test)]
#[path = "upgrade_tests.rs"]
mod tests;
