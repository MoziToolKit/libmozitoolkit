use mtk_resource::{MemoryPack, PackCompatibility, PackFormat, ResourcePackStack};

#[test]
fn test_base_version_baseline_and_compatibility_report() {
    let mut base = MemoryPack::new("vanilla_26_2");
    base.insert(
        "version.json",
        br#"{"id":"26.2","name":"26.2","world_version":4903,"pack_version":{"resource_major":88,"resource_minor":0}}"#
            .to_vec(),
    );

    let mut compatible = MemoryPack::new("modern_pack");
    compatible.insert(
        "pack.mcmeta",
        br#"{"pack":{"min_format":65,"max_format":100}}"#.to_vec(),
    );

    let mut too_old = MemoryPack::new("mizuno_1_20_1");
    too_old.insert("pack.mcmeta", br#"{"pack":{"pack_format":15}}"#.to_vec());

    let mut too_new = MemoryPack::new("future_pack");
    too_new.insert(
        "pack.mcmeta",
        br#"{"pack":{"min_format":[90,0],"max_format":[99,0]}}"#.to_vec(),
    );

    let mut unknown = MemoryPack::new("no_meta_pack");
    unknown.insert("assets/minecraft/textures/block/stone.png", b"x".to_vec());

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(too_old));
    stack.append_pack(Box::new(too_new));
    stack.append_pack(Box::new(compatible));
    stack.append_pack(Box::new(unknown));
    stack.append_pack(Box::new(base));

    assert_eq!(stack.target_pack_format(), PackFormat::of(88));
    let ver = stack.base_vanilla_version().expect("base version");
    assert_eq!(ver.id, "26.2");
    assert_eq!(ver.world_version, Some(4903));

    let reports = stack.check_compatibility();
    assert_eq!(reports.len(), 5);
    assert_eq!(reports[0].compatibility, PackCompatibility::TooOld);
    assert_eq!(reports[1].compatibility, PackCompatibility::TooNew);
    assert_eq!(reports[2].compatibility, PackCompatibility::Compatible);
    assert_eq!(reports[3].compatibility, PackCompatibility::Unknown);
    assert!(reports[4].is_base_pack);
    assert_eq!(reports[4].compatibility, PackCompatibility::Compatible);
}

#[test]
fn test_exact_asset_lookup_without_cross_version_alias_and_lower_pack_fallback() {
    let mut old_pack = MemoryPack::new("legacy_1_20");
    old_pack.insert(
        "assets/minecraft/blockstates/grass.json",
        b"legacy_grass_bs".to_vec(),
    );
    old_pack.insert(
        "assets/minecraft/blockstates/stone.json",
        b"{ invalid json".to_vec(),
    );

    let mut modern_vanilla = MemoryPack::new("vanilla_26");
    modern_vanilla.insert(
        "assets/minecraft/blockstates/short_grass.json",
        b"vanilla_short_grass_bs".to_vec(),
    );
    modern_vanilla.insert(
        "assets/minecraft/blockstates/stone.json",
        b"vanilla_stone_bs".to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(old_pack));
    stack.append_pack(Box::new(modern_vanilla));

    // Legacy `grass.json` does NOT alias-override `short_grass.json`
    assert_eq!(
        stack
            .open_asset_raw("assets/minecraft/blockstates/short_grass.json")
            .unwrap()
            .as_deref(),
        Some(b"vanilla_short_grass_bs".as_slice())
    );
    assert_eq!(
        stack
            .find_asset_pack_name("assets/minecraft/blockstates/short_grass.json")
            .as_deref(),
        Some("vanilla_26")
    );

    // Per-pack fallback via `open_asset_from_index`
    let (top_idx, top_bytes) = stack
        .open_asset_with_pack_index("assets/minecraft/blockstates/stone.json")
        .unwrap()
        .unwrap();
    assert_eq!(top_idx, 0);
    assert_eq!(top_bytes, b"{ invalid json");

    let (fallback_idx, fallback_bytes) = stack
        .open_asset_from_index("assets/minecraft/blockstates/stone.json", top_idx + 1)
        .unwrap()
        .unwrap();
    assert_eq!(fallback_idx, 1);
    assert_eq!(fallback_bytes, b"vanilla_stone_bs");
}
