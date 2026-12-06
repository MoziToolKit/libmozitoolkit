use libmtk::{precompile_all_assets, PrecompileConfig};
use mtk_package::AssetCacheReader;
use mtk_resource::{MemoryPack, ResourcePackStack};

fn tiny_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([128, 128, 128, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn minimal_vanilla_base() -> MemoryPack {
    let mut base = MemoryPack::new("vanilla_26_2");
    base.insert(
        "version.json",
        br#"{"id":"26.2","name":"26.2","world_version":4903,"pack_version":{"resource_major":88,"resource_minor":0}}"#
            .to_vec(),
    );
    base.insert("assets/minecraft/textures/block/stone.png", tiny_png());
    base.insert("assets/minecraft/textures/block/dirt.png", tiny_png());
    base.insert("assets/minecraft/textures/block/sand.png", tiny_png());
    base.insert(
        "assets/minecraft/models/block/cube_all.json",
        br##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"north":{"texture":"#all"},"south":{"texture":"#all"},"east":{"texture":"#all"},"west":{"texture":"#all"},"up":{"texture":"#all"},"down":{"texture":"#all"}}}]}"##
            .to_vec(),
    );
    base.insert(
        "assets/minecraft/models/block/stone.json",
        br#"{"parent":"minecraft:block/cube_all","textures":{"all":"minecraft:block/stone"}}"#
            .to_vec(),
    );
    base.insert(
        "assets/minecraft/models/block/dirt.json",
        br#"{"parent":"minecraft:block/cube_all","textures":{"all":"minecraft:block/dirt"}}"#
            .to_vec(),
    );
    base.insert(
        "assets/minecraft/models/block/sand.json",
        br#"{"parent":"minecraft:block/cube_all","textures":{"all":"minecraft:block/sand"}}"#
            .to_vec(),
    );
    base.insert(
        "assets/minecraft/blockstates/stone.json",
        br#"{"variants":{"":{"model":"minecraft:block/stone"}}}"#.to_vec(),
    );
    base.insert(
        "assets/minecraft/blockstates/dirt.json",
        br#"{"variants":{"":{"model":"minecraft:block/dirt"}}}"#.to_vec(),
    );
    base.insert(
        "assets/minecraft/blockstates/sand.json",
        br#"{"variants":{"":{"model":"minecraft:block/sand"}}}"#.to_vec(),
    );
    base
}

#[test]
fn incompatible_upper_pack_warns_and_broken_blocks_fall_back_to_base() {
    let mut upper = MemoryPack::new("legacy_1_20_1_pack");
    upper.insert("pack.mcmeta", br#"{"pack":{"pack_format":15}}"#.to_vec());
    // 1. Malformed blockstate JSON -> must fall back to base `stone`
    upper.insert(
        "assets/minecraft/blockstates/stone.json",
        b"{ broken json".to_vec(),
    );
    // 2. Blockstate referencing a missing model -> must fall back to base `dirt`
    upper.insert(
        "assets/minecraft/blockstates/dirt.json",
        br#"{"variants":{"":{"model":"minecraft:block/nonexistent_legacy_model"}}}"#.to_vec(),
    );
    // 3. Malformed model JSON -> must fall back to base `sand` model
    upper.insert(
        "assets/minecraft/models/block/sand.json",
        b"{ invalid model".to_vec(),
    );
    // 4. Legacy-only blockstate referencing missing model -> cleanly skipped without failing bake
    upper.insert(
        "assets/minecraft/blockstates/removed_legacy_block.json",
        br#"{"variants":{"":{"model":"minecraft:block/removed_legacy_block"}}}"#.to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(upper));
    stack.append_pack(Box::new(minimal_vanilla_base()));

    let out_dir = std::env::temp_dir().join(format!("mtk_compat_fallback_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);

    let res = precompile_all_assets(&stack, &out_dir, &PrecompileConfig::default())
        .expect("precompile must succeed despite incompatible upper pack");

    assert!(
        res.warnings
            .iter()
            .any(|w| w.contains("legacy_1_20_1_pack") && w.contains("older format")),
        "expected compatibility warning, got: {:?}",
        res.warnings
    );

    let reader = AssetCacheReader::open(&res.package_path).expect("open cache");
    let db = reader.load_models().expect("load models");

    assert_eq!(
        db.get("minecraft:stone")
            .expect("stone must fall back to base blockstate")
            .faces
            .len(),
        6
    );
    assert_eq!(
        db.get("minecraft:dirt")
            .expect("dirt must fall back to base blockstate")
            .faces
            .len(),
        6
    );
    assert_eq!(
        db.get("minecraft:sand")
            .expect("sand must fall back to base model")
            .faces
            .len(),
        6
    );
    assert!(
        db.get("minecraft:removed_legacy_block").is_none(),
        "unbakeable legacy-only block must be skipped cleanly"
    );

    let _ = std::fs::remove_dir_all(&out_dir);
}
