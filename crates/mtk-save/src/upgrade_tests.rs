use super::*;

#[test]
fn test_legacy_biome_ids_map_to_modern_names() {
    assert_eq!(biome_name_from_legacy_id(0), "minecraft:ocean");
    assert_eq!(biome_name_from_legacy_id(1), "minecraft:plains");
    assert_eq!(biome_name_from_legacy_id(3), "minecraft:windswept_hills");
    assert_eq!(biome_name_from_legacy_id(8), "minecraft:nether_wastes");
    assert_eq!(biome_name_from_legacy_id(9), "minecraft:the_end");
    assert_eq!(biome_name_from_legacy_id(12), "minecraft:snowy_plains");
    assert_eq!(biome_name_from_legacy_id(47), "minecraft:warm_ocean");
    assert_eq!(biome_name_from_legacy_id(170), "minecraft:soul_sand_valley");
    assert_eq!(biome_name_from_legacy_id(171), "minecraft:crimson_forest");
    assert_eq!(biome_name_from_legacy_id(172), "minecraft:warped_forest");
    assert_eq!(biome_name_from_legacy_id(173), "minecraft:basalt_deltas");
    assert_eq!(biome_name_from_legacy_id(175), "minecraft:lush_caves");
    assert_eq!(biome_name_from_legacy_id(180), "minecraft:frozen_peaks");
    assert_eq!(biome_name_from_legacy_id(181), "minecraft:jagged_peaks");
    assert_eq!(biome_name_from_legacy_id(250), "minecraft:plains");
}

#[test]
fn test_upgrade_biome_names_by_data_version() {
    assert_eq!(
        upgrade_biome_name("nether", UpgradeContext::latest(2528)),
        "minecraft:nether_wastes"
    );
    assert_eq!(
        upgrade_biome_name("minecraft:snowy_tundra", UpgradeContext::latest(2724)),
        "minecraft:snowy_plains"
    );
    assert_eq!(
        upgrade_biome_name("minecraft:deep_warm_ocean", UpgradeContext::latest(2724)),
        "minecraft:warm_ocean"
    );
    assert_eq!(
        upgrade_biome_name("minecraft:deep_warm_ocean", UpgradeContext::latest(2843)),
        "minecraft:deep_warm_ocean"
    );
}

#[test]
fn test_upgrade_block_states_and_chained_renames() {
    let mut props = Vec::new();
    assert_eq!(
        upgrade_block_state("minecraft:grass", &mut props, UpgradeContext::latest(2724)),
        "minecraft:short_grass"
    );
    assert_eq!(
        upgrade_block_state("minecraft:chain", &mut props, UpgradeContext::latest(2724)),
        "minecraft:iron_chain"
    );
    // Target-version-bounded upgrade: a 1.21.1 base pack (`world_version = 3955`) keeps
    // `minecraft:chain` instead of upgrading to 1.21.9+ `minecraft:iron_chain` (4541),
    // while still upgrading pre-1.20.3 `minecraft:grass` -> `minecraft:short_grass` (3692).
    assert_eq!(
        upgrade_block_state(
            "minecraft:chain",
            &mut props,
            UpgradeContext::new(3955, 3955)
        ),
        "minecraft:chain"
    );
    assert_eq!(
        upgrade_block_state(
            "minecraft:chain",
            &mut props,
            UpgradeContext::new(2724, 3955)
        ),
        "minecraft:chain"
    );
    assert_eq!(
        upgrade_block_state(
            "minecraft:grass",
            &mut props,
            UpgradeContext::new(2724, 3955)
        ),
        "minecraft:short_grass"
    );
    assert_eq!(
        upgrade_block_state(
            "minecraft:chain",
            &mut props,
            UpgradeContext::new(3955, 4903)
        ),
        "minecraft:iron_chain"
    );
    assert_eq!(
        upgrade_block_state("minecraft:sign", &mut props, UpgradeContext::latest(1631)),
        "minecraft:oak_sign"
    );
    // Chained coral fix: <1480 blue_coral_fan -> tube_coral_fan -> <1515 tube_coral_wall_fan
    assert_eq!(
        upgrade_block_state(
            "minecraft:blue_coral_fan",
            &mut props,
            UpgradeContext::latest(1479)
        ),
        "minecraft:tube_coral_wall_fan"
    );
    // Chained copper fix: <2690 weathered_copper_block -> oxidized_copper_block -> <2691 oxidized_copper
    assert_eq!(
        upgrade_block_state(
            "minecraft:weathered_copper_block",
            &mut props,
            UpgradeContext::latest(2685)
        ),
        "minecraft:oxidized_copper"
    );
}

#[test]
fn test_wall_and_cauldron_upgrades() {
    let mut wall_props = vec![
        ("north".to_string(), "true".to_string()),
        ("south".to_string(), "false".to_string()),
        ("up".to_string(), "true".to_string()),
    ];
    assert_eq!(
        upgrade_block_state(
            "minecraft:cobblestone_wall",
            &mut wall_props,
            UpgradeContext::latest(2230)
        ),
        "minecraft:cobblestone_wall"
    );
    assert_eq!(
        wall_props,
        vec![
            ("north".to_string(), "low".to_string()),
            ("south".to_string(), "none".to_string()),
            ("up".to_string(), "true".to_string()),
        ]
    );

    let mut empty_cauldron = vec![("level".to_string(), "0".to_string())];
    assert_eq!(
        upgrade_block_state(
            "minecraft:cauldron",
            &mut empty_cauldron,
            UpgradeContext::latest(2586)
        ),
        "minecraft:cauldron"
    );
    assert!(empty_cauldron.is_empty());

    let mut full_cauldron = vec![("level".to_string(), "3".to_string())];
    assert_eq!(
        upgrade_block_state(
            "minecraft:cauldron",
            &mut full_cauldron,
            UpgradeContext::latest(2586)
        ),
        "minecraft:water_cauldron"
    );
    assert_eq!(full_cauldron, vec![("level".to_string(), "3".to_string())]);
}

#[test]
fn test_leaves_fix_upgrade() {
    let mut props = vec![
        ("check_decay".to_string(), "false".to_string()),
        ("decayable".to_string(), "true".to_string()),
    ];
    assert_eq!(
        upgrade_block_state(
            "minecraft:oak_leaves",
            &mut props,
            UpgradeContext::latest(1451)
        ),
        "minecraft:oak_leaves"
    );
    props.sort();
    assert_eq!(
        props,
        vec![
            ("distance".to_string(), "7".to_string()),
            ("persistent".to_string(), "false".to_string()),
        ]
    );

    let mut persistent_props = vec![
        ("check_decay".to_string(), "true".to_string()),
        ("decayable".to_string(), "false".to_string()),
    ];
    upgrade_block_state(
        "minecraft:spruce_leaves",
        &mut persistent_props,
        UpgradeContext::latest(1451),
    );
    persistent_props.sort();
    assert_eq!(
        persistent_props,
        vec![
            ("distance".to_string(), "7".to_string()),
            ("persistent".to_string(), "true".to_string()),
        ]
    );
}
