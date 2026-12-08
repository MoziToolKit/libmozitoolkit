use libmtk::{precompile_all_assets, PrecompileConfig};
use mtk_package::{
    fingerprint_str_to_bytes16, AssetCacheReader, PackageManifest, ASSET_CACHE_FORMAT_VERSION,
};
use mtk_resource::{MemoryPack, ResourcePackStack};
use std::fs;
use std::path::Path;

#[test]
fn test_precompile_all_assets_end_to_end() {
    let mut stack = ResourcePackStack::new();
    let mut pack = MemoryPack::new("TestVanilla");

    // 1. Add sample texture (16x16 red PNG)
    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255]));
    let mut png_bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut png_bytes);
    img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
    pack.insert("assets/minecraft/textures/block/stone.png", png_bytes);

    // 2. Add sample block model JSON
    let model_json = r##"{
        "textures": { "all": "minecraft:block/stone" },
        "elements": [
            {
                "from": [0, 0, 0],
                "to": [16, 16, 16],
                "faces": {
                    "up":    { "texture": "#all", "cullface": "up" },
                    "down":  { "texture": "#all", "cullface": "down" },
                    "north": { "texture": "#all", "cullface": "north" },
                    "south": { "texture": "#all", "cullface": "south" },
                    "west":  { "texture": "#all", "cullface": "west" },
                    "east":  { "texture": "#all", "cullface": "east" }
                }
            }
        ]
    }"##;
    pack.insert(
        "assets/minecraft/models/block/stone.json",
        model_json.as_bytes().to_vec(),
    );

    // 3. Add sample blockstate JSON
    let blockstate_json = r##"{
        "variants": {
            "": { "model": "minecraft:block/stone" }
        }
    }"##;
    pack.insert(
        "assets/minecraft/blockstates/stone.json",
        blockstate_json.as_bytes().to_vec(),
    );

    // 4. Add sample item texture and model
    let item_img = image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 255, 255, 255]));
    let mut item_png = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut item_png);
    item_img
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    pack.insert("assets/minecraft/textures/item/diamond_sword.png", item_png);

    let item_json = r##"{
        "parent": "minecraft:item/generated",
        "textures": { "layer0": "minecraft:item/diamond_sword" }
    }"##;
    pack.insert(
        "assets/minecraft/models/item/diamond_sword.json",
        item_json.as_bytes().to_vec(),
    );

    stack.push_pack(Box::new(pack));

    let temp_cache_dir =
        std::env::temp_dir().join(format!("mtk_test_cache_{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_cache_dir);

    let config = PrecompileConfig {
        max_atlas_width: 1024,
        max_atlas_height: 1024,
        atlas_category: "blocks".to_string(),
        compile_atlas: true,
        compile_models: true,
        num_threads: None,
        ..Default::default()
    };

    let result = precompile_all_assets(&stack, &temp_cache_dir, &config).unwrap();
    assert!(result.success);
    assert_eq!(result.pack_count, 1);
    assert!(result.atlas_chunks >= 1);
    assert!(result.baked_models >= 1);

    // Verify .mtkcache file existence
    let package_path = Path::new(&result.package_path);
    assert!(package_path.exists());
    assert_eq!(package_path.extension().unwrap(), "mtkcache");

    // Verify AssetCacheReader header check & full load
    assert!(AssetCacheReader::is_valid_cache_file(
        package_path,
        &stack.compute_stack_fingerprint()
    ));

    let reader = AssetCacheReader::open(package_path).unwrap();
    let manifest = reader.manifest().unwrap();
    assert_eq!(manifest.format_version, ASSET_CACHE_FORMAT_VERSION);
    assert_eq!(manifest.pack_count, 1);
    assert_eq!(manifest.fingerprint, stack.compute_stack_fingerprint());

    let models = reader.load_models().unwrap();
    assert!(!models.is_empty());
    assert!(models.get_item("minecraft:diamond_sword").is_some());
    assert!(models.get_item("diamond_sword").is_some());
    assert!(models.get_item("item/diamond_sword").is_some());

    let atlas_map = reader.load_atlas_mapping().unwrap();
    assert!(!atlas_map.chunks.is_empty());

    // Verify extracting atlas textures on-demand
    let extract_dir = temp_cache_dir.join("extracted");
    let extracted = reader.extract_all_atlas_textures(&extract_dir).unwrap();
    assert!(!extracted.is_empty());

    // Clean up
    let _ = fs::remove_dir_all(&temp_cache_dir);
}

/// A manifest from an older asset-cache format must be rejected even when the fingerprint matches,
/// otherwise a cache written before a baking change is served as if it were current.
#[test]
fn cache_manifest_validation_checks_the_format_version() {
    let fp = "mtk_fp_0123456789abcdef";
    let current = PackageManifest::new_cache(fp.to_string(), 1);
    assert!(current.is_valid_cache_for(fp));

    let stale = PackageManifest {
        format_version: ASSET_CACHE_FORMAT_VERSION - 1,
        ..current.clone()
    };
    assert!(!stale.is_valid_cache_for(fp));
}

#[test]
fn fingerprint_truncation_never_collides() {
    let shared_prefix = "mtk_fp_0123456789abcdef";
    let a = format!("{shared_prefix}_alpha");
    let b = format!("{shared_prefix}_beta");
    assert_ne!(
        fingerprint_str_to_bytes16(&a),
        fingerprint_str_to_bytes16(&b),
        "16-byte truncation makes two distinct fingerprints share one cache key"
    );
}

/// The resolver validates caches from the 64-byte header alone. A package written by an older
/// asset-cache build can carry the same header fingerprint, so the manifest format version has to
/// be consulted too; otherwise the stale cache is accepted and the host renders old geometry.
#[test]
fn cache_header_validation_rejects_a_stale_manifest_format_version() {
    use mtk_package::{ChunkWriteOptions, MtkPackageFileWriter, PackageProfile};

    let fingerprint = "mtk_fp_0011223344556677";
    let fp_bytes = fingerprint_str_to_bytes16(fingerprint);

    let dir = std::env::temp_dir().join(format!("mtk_cache_fmt_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let write_cache = |name: &str, format_version: u32| -> std::path::PathBuf {
        let path = dir.join(name);
        let mut writer = MtkPackageFileWriter::create(&path, PackageProfile::AssetCache, fp_bytes)
            .expect("create package");
        writer
            .add_json_chunk(
                *b"META",
                "manifest",
                &PackageManifest {
                    format_version,
                    fingerprint: fingerprint.to_string(),
                    pack_count: 1,
                    atlas_chunks: 1,
                    baked_models: 1,
                    created_at_epoch_secs: 0,
                    ..Default::default()
                },
                &ChunkWriteOptions::zstd_fast(),
            )
            .expect("write manifest");
        writer.finish().expect("finish package");
        path
    };

    let current = write_cache("current.mtkcache", ASSET_CACHE_FORMAT_VERSION);
    let stale = write_cache("stale.mtkcache", ASSET_CACHE_FORMAT_VERSION - 1);

    assert!(
        AssetCacheReader::is_valid_cache_file(&current, fingerprint),
        "a cache in the current format must be accepted"
    );
    assert!(
        !AssetCacheReader::is_valid_cache_file(&stale, fingerprint),
        "a cache from an older asset-cache format must be rejected, not silently served"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn precompile_oversized_animated_sprite_falls_back_to_static_with_warning() {
    let mut stack = ResourcePackStack::new();

    let mut vanilla = MemoryPack::new("TestVanilla");
    let stone_img = image::RgbaImage::from_pixel(16, 16, image::Rgba([128, 128, 128, 255]));
    let mut stone_png = Vec::new();
    stone_img
        .write_to(
            &mut std::io::Cursor::new(&mut stone_png),
            image::ImageFormat::Png,
        )
        .unwrap();
    vanilla.insert("assets/minecraft/textures/block/stone.png", stone_png);
    vanilla.insert(
        "assets/minecraft/models/block/stone.json",
        br##"{"textures":{"all":"minecraft:block/stone"},"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"#all"}}}]}"##.to_vec(),
    );
    vanilla.insert(
        "assets/minecraft/blockstates/stone.json",
        br#"{"variants":{"":{"model":"minecraft:block/stone"}}}"#.to_vec(),
    );
    stack.append_pack(Box::new(vanilla));

    let mut mod_pack = MemoryPack::new("OversizedAnimPack");
    let giant_img = image::RgbaImage::from_pixel(64, 256, image::Rgba([0, 200, 255, 255]));
    let mut giant_png = Vec::new();
    giant_img
        .write_to(
            &mut std::io::Cursor::new(&mut giant_png),
            image::ImageFormat::Png,
        )
        .unwrap();
    mod_pack.insert("assets/minecraft/textures/item/giant_anim.png", giant_png);
    mod_pack.insert(
        "assets/minecraft/textures/item/giant_anim.png.mcmeta",
        br#"{"animation":{"frametime":4,"frames":[0,1,2,3,2,1]}}"#.to_vec(),
    );
    stack.push_pack(Box::new(mod_pack));

    let temp_cache_dir =
        std::env::temp_dir().join(format!("mtk_test_oversized_anim_{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_cache_dir);

    let config = PrecompileConfig {
        max_atlas_width: 256,
        max_atlas_height: 256,
        atlas_category: "blocks".to_string(),
        compile_atlas: true,
        compile_models: true,
        num_threads: None,
        ..Default::default()
    };

    let result = precompile_all_assets(&stack, &temp_cache_dir, &config).expect(
        "oversized animated item sprite must fall back to static rather than failing precompile",
    );
    assert!(result.success);
    assert_eq!(result.warnings.len(), 1);
    assert!(result.warnings[0].contains("minecraft:item/giant_anim"));
    assert!(result.warnings[0].contains("OversizedAnimPack"));
    assert!(result.warnings[0].contains("static Frame 0"));

    let reader = AssetCacheReader::open(&result.package_path).unwrap();
    let atlas_map = reader.load_atlas_mapping().unwrap();
    let loc = mtk_resource::ResourceLocation::parse("minecraft:item/giant_anim").unwrap();
    assert!(atlas_map.lookup_static(&loc).is_some());
    assert!(atlas_map.lookup_animated(&loc).is_none());

    let _ = fs::remove_dir_all(&temp_cache_dir);
}

#[test]
fn precompile_filters_catchall_non_block_directories_from_blocks_json() {
    let mut stack = ResourcePackStack::new();
    let mut pack = MemoryPack::new("YuushyaStylePack");

    let mk_png = |rgba: [u8; 4], w: u32, h: u32| -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };

    pack.insert(
        "assets/minecraft/textures/block/stone.png",
        mk_png([120, 120, 120, 255], 16, 16),
    );
    pack.insert(
        "assets/minecraft/textures/entity/zombie/zombie.png",
        mk_png([0, 180, 0, 255], 64, 64),
    );
    pack.insert(
        "assets/minecraft/textures/misc/cpr.png",
        mk_png([255, 255, 255, 255], 64, 64),
    );
    pack.insert(
        "assets/minecraft/textures/misc/pt.png",
        mk_png([200, 100, 50, 255], 16, 16),
    );
    pack.insert(
        "assets/minecraft/textures/item/apple.png",
        mk_png([255, 0, 0, 255], 16, 16),
    );
    pack.insert(
        "assets/minecraft/models/block/monitor.json",
        br##"{"textures":{"screen":"minecraft:misc/pt"},"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"north":{"texture":"#screen"}}}]}"##.to_vec(),
    );
    pack.insert(
        "assets/minecraft/atlases/blocks.json",
        br#"{
            "sources": [
                {"type": "minecraft:directory", "source": "block", "prefix": "block/"},
                {"type": "minecraft:directory", "source": "entity", "prefix": "entity/"},
                {"type": "minecraft:directory", "source": "misc", "prefix": "misc/"},
                {"type": "minecraft:directory", "source": "item", "prefix": "item/"}
            ]
        }"#
        .to_vec(),
    );
    stack.push_pack(Box::new(pack));

    let temp_cache_dir =
        std::env::temp_dir().join(format!("mtk_test_blocks_hygiene_{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_cache_dir);

    let res = precompile_all_assets(&stack, &temp_cache_dir, &PrecompileConfig::default())
        .expect("precompile");
    let reader = AssetCacheReader::open(&res.package_path).unwrap();
    let mapping = reader.load_atlas_mapping().unwrap();

    // Unreferenced misc/cpr must NOT be swept into blocks; model-referenced misc/pt MUST be kept.
    assert!(mapping.lookup_str("minecraft:misc/cpr").is_none());
    assert_eq!(
        mapping.lookup_str("minecraft:misc/pt").unwrap().category,
        "blocks"
    );
    // Dedicated items and entities atlases must keep their own sprites.
    assert_eq!(
        mapping.lookup_str("minecraft:item/apple").unwrap().category,
        "items"
    );
    assert_eq!(
        mapping
            .lookup_str("minecraft:entity/zombie/zombie")
            .unwrap()
            .category,
        "entities"
    );

    let _ = fs::remove_dir_all(&temp_cache_dir);
}

#[test]
fn test_precompile_extensible_metadata_chunks_roundtrip() {
    let mut stack = ResourcePackStack::new();
    let mut pack = MemoryPack::new("TestExtensibleMeta");

    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([80, 180, 90, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )
    .unwrap();
    pack.insert("assets/minecraft/textures/block/stone.png", png_bytes);

    // Parent model declares two custom/mod fields; child overrides one and inherits the other.
    pack.insert(
        "assets/minecraft/models/block/custom_base.json",
        br##"{
            "render_type": "minecraft:cutout",
            "neoforge:custom_flag": true,
            "elements": [{
                "from": [0, 0, 0], "to": [16, 16, 16],
                "faces": { "up": { "texture": "#all" } }
            }]
        }"##
        .to_vec(),
    );
    pack.insert(
        "assets/minecraft/models/block/custom_child.json",
        br##"{
            "parent": "minecraft:block/custom_base",
            "render_type": "minecraft:translucent",
            "textures": { "all": "minecraft:block/stone" }
        }"##
        .to_vec(),
    );
    // Plain vanilla model without extra fields must NOT appear in `models/extra_meta`.
    pack.insert(
        "assets/minecraft/models/block/plain_stone.json",
        br##"{
            "textures": { "all": "minecraft:block/stone" },
            "elements": [{
                "from": [0, 0, 0], "to": [16, 16, 16],
                "faces": { "up": { "texture": "#all" } }
            }]
        }"##
        .to_vec(),
    );
    pack.insert(
        "assets/minecraft/blockstates/custom_child.json",
        br#"{"variants":{"":{"model":"minecraft:block/custom_child"}}}"#.to_vec(),
    );
    pack.insert(
        "assets/minecraft/blockstates/plain_stone.json",
        br#"{"variants":{"":{"model":"minecraft:block/plain_stone"}}}"#.to_vec(),
    );

    // 1.21.4+ item definition (verbatim JSON)
    pack.insert(
        "assets/minecraft/items/grass_block.json",
        br#"{
            "model": {
                "type": "minecraft:model",
                "model": "minecraft:block/grass_block",
                "tints": [{ "type": "minecraft:grass", "temperature": 0.5, "downfall": 1.0 }]
            }
        }"#
        .to_vec(),
    );

    // Painting variant definition (verbatim JSON)
    pack.insert(
        "data/minecraft/painting_variant/kebab.json",
        br#"{
            "asset_id": "minecraft:kebab",
            "width": 1,
            "height": 1
        }"#
        .to_vec(),
    );

    stack.push_pack(Box::new(pack));

    let temp_cache_dir =
        std::env::temp_dir().join(format!("mtk_test_extensible_meta_{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_cache_dir);

    let config = PrecompileConfig {
        max_atlas_width: 512,
        max_atlas_height: 512,
        atlas_category: "blocks".to_string(),
        compile_atlas: true,
        compile_models: true,
        num_threads: None,
        ..Default::default()
    };
    let result = precompile_all_assets(&stack, &temp_cache_dir, &config).expect("precompile");
    let reader = AssetCacheReader::open(&result.package_path).expect("open cache");
    let contents = reader.contents();

    let extra_meta = contents
        .model_extra_meta()
        .expect("read extra_meta")
        .expect("extra_meta chunk must exist");
    let child_meta = extra_meta
        .get("minecraft:block/custom_child")
        .expect("child extra meta");
    assert_eq!(
        child_meta.get("render_type").and_then(|v| v.as_str()),
        Some("minecraft:translucent")
    );
    assert_eq!(
        child_meta
            .get("neoforge:custom_flag")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    // Already-baked fields must NOT leak into extra_meta.
    assert!(!child_meta.contains_key("elements"));
    assert!(!child_meta.contains_key("textures"));
    assert!(!child_meta.contains_key("parent"));
    // Plain model with no extra fields must be omitted (sparse).
    assert!(!extra_meta.contains_key("minecraft:block/plain_stone"));

    let item_defs = contents
        .item_definitions()
        .expect("read item_definitions")
        .expect("items/definitions chunk must exist");
    let grass_def = item_defs
        .get("minecraft:grass_block")
        .expect("grass_block item definition");
    assert_eq!(
        grass_def["model"]["tints"][0]["type"].as_str(),
        Some("minecraft:grass")
    );

    let painting_variants = contents
        .painting_variants()
        .expect("read painting_variants")
        .expect("entities/painting_variants chunk must exist");
    let kebab = painting_variants
        .get("minecraft:kebab")
        .expect("kebab painting variant");
    assert_eq!(kebab["asset_id"].as_str(), Some("minecraft:kebab"));
    assert_eq!(kebab["width"].as_u64(), Some(1));
    assert_eq!(kebab["height"].as_u64(), Some(1));

    let parsed_variants = reader
        .load_painting_variants()
        .expect("load_painting_variants")
        .expect("parsed painting_variants must exist");
    assert_eq!(
        parsed_variants.get("minecraft:kebab"),
        Some(&(1u8, 1u8, "minecraft:kebab".to_string()))
    );

    let _ = fs::remove_dir_all(&temp_cache_dir);
}
