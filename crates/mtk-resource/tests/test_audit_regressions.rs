use std::fs;
use std::io::Write;

use mtk_resource::skin::SkinResolver;
use mtk_resource::{
    AnimationFrame, AnimationMetadata, AtlasDefinition, AtlasSource, DirectoryPack, MemoryPack,
    PackFormat, ResourceLocation, ResourcePack, ResourcePackStack, VanillaVersionInfo, ZipPack,
};

#[test]
fn directory_pack_overlay_rejects_dot_and_parent_traversal() {
    let base = std::env::temp_dir().join(format!(
        "mtk_overlay_traversal_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let pack_root = base.join("pack");
    fs::create_dir_all(pack_root.join("valid_overlay/assets/minecraft/textures/block"))
        .expect("mkdir valid_overlay");
    fs::create_dir_all(base.join("assets/minecraft/textures/block")).expect("mkdir parent escape");
    fs::write(
        base.join("assets/minecraft/textures/block/secret.png"),
        b"escaped-secret",
    )
    .expect("write secret");
    fs::write(
        pack_root.join("valid_overlay/assets/minecraft/textures/block/ok.png"),
        b"overlay-ok",
    )
    .expect("write ok");
    fs::write(
        pack_root.join("pack.mcmeta"),
        br#"{
            "pack": { "pack_format": 34 },
            "overlays": {
                "entries": [
                    { "formats": [1, 100], "directory": "." },
                    { "formats": [1, 100], "directory": ".." },
                    { "formats": [1, 100], "directory": "valid_overlay" }
                ]
            },
            "fusion": { "overrides_folder": ".." }
        }"#,
    )
    .expect("write pack.mcmeta");

    let mut pack = DirectoryPack::new("dir", &pack_root);
    pack.set_target_format(PackFormat::of(34));

    // Must never escape pack_root to read parent directory's secret.png
    assert_eq!(
        pack.open("assets/minecraft/textures/block/secret.png")
            .expect("open secret"),
        None
    );
    // Valid overlay still works
    assert_eq!(
        pack.open("assets/minecraft/textures/block/ok.png")
            .expect("open ok")
            .as_deref(),
        Some(b"overlay-ok".as_slice())
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn json_parsers_accept_utf8_bom() {
    let mut pack = MemoryPack::new("bom_pack");
    pack.insert(
        "pack.mcmeta",
        b"\xEF\xBB\xBF{\"pack\":{\"pack_format\":34},\"filter\":{\"block\":[{\"namespace\":\"minecraft\",\"path\":\"block/dirt\"}]}}"
            .to_vec(),
    );
    assert!(pack.pack_meta().is_some());
    assert!(pack.filter().is_some());

    let bom_version =
        b"\xEF\xBB\xBF{\"id\":\"1.21\",\"name\":\"1.21\",\"pack_version\":{\"resource\":34}}";
    let version = VanillaVersionInfo::parse_json(bom_version).expect("BOM version.json");
    assert_eq!(version.resource_pack_format, PackFormat::of(34));

    let bom_anim = "\u{FEFF}{\"animation\":{\"frametime\":3}}";
    let anim = AnimationMetadata::parse_mcmeta_json(bom_anim).expect("BOM .png.mcmeta");
    assert_eq!(anim.frametime, 3);

    let bom_atlas =
        "\u{FEFF}{\"sources\":[{\"type\":\"directory\",\"source\":\"block\",\"prefix\":\"block/\"}]}";
    let def = AtlasDefinition::parse_json(bom_atlas).expect("BOM atlas JSON");
    assert_eq!(def.sources.len(), 1);
}

#[test]
fn model_candidate_asset_paths_strips_models_prefix_without_json_suffix() {
    let paths = ResourceLocation::model_candidate_asset_paths("models/block/stone");
    assert_eq!(
        paths,
        vec![
            "assets/minecraft/models/block/stone.json".to_string(),
            "assets/minecraft/models/stone.json".to_string(),
        ]
    );

    let mod_paths = ResourceLocation::model_candidate_asset_paths("mymod:models/item/wand");
    assert_eq!(
        mod_paths,
        vec![
            "assets/mymod/models/item/wand.json".to_string(),
            "assets/mymod/models/wand.json".to_string(),
        ]
    );
}

#[test]
fn from_asset_path_enforces_extension_and_non_empty_segments() {
    assert_eq!(
        ResourceLocation::from_asset_path(
            "assets/minecraft/textures/block/stone.png",
            "textures",
            "png"
        ),
        Some(ResourceLocation::new("minecraft", "block/stone"))
    );
    assert_eq!(
        ResourceLocation::from_asset_path(
            "assets/minecraft/textures/block/stone.png.mcmeta",
            "textures",
            "png"
        ),
        None
    );
    assert_eq!(
        ResourceLocation::from_asset_path("assets//textures/block/stone.png", "textures", "png"),
        None
    );
    assert_eq!(
        ResourceLocation::from_asset_path("assets/minecraft/textures/.png", "textures", "png"),
        None
    );

    assert!(ResourceLocation::parse_texture_path(":block/stone").is_err());
    assert!(ResourceLocation::parse_texture_path("minecraft:").is_err());
    assert!(ResourceLocation::parse_texture_path("minecraft:textures/.png").is_err());
}

#[test]
fn load_atlas_definition_respects_higher_pack_filter() {
    let mut base = MemoryPack::new("base");
    base.insert(
        "assets/minecraft/atlases/blocks.json",
        br#"{"sources":[{"type":"single","resource":"minecraft:block/stone"}]}"#,
    );

    let mut upper = MemoryPack::new("upper");
    upper.insert(
        "pack.mcmeta",
        br#"{"pack":{"pack_format":34},"filter":{"block":[{"namespace":"minecraft","path":"atlases/blocks\\.json"}]}}"#,
    );
    upper.insert(
        "assets/minecraft/atlases/blocks.json",
        br#"{"sources":[{"type":"single","resource":"minecraft:block/dirt"}]}"#,
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(upper));
    stack.append_pack(Box::new(base));

    let def = stack
        .load_atlas_definition(&ResourceLocation::vanilla("blocks"))
        .expect("filtered atlas definition");
    assert_eq!(
        def.sources,
        vec![AtlasSource::Single {
            resource: ResourceLocation::vanilla("block/dirt"),
            sprite: None,
        }]
    );
}

#[test]
fn atlas_directory_source_handles_trailing_slash() {
    let mut pack = MemoryPack::new("pack");
    pack.insert("assets/minecraft/textures/block/stone.png", b"fake-png");
    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(pack));

    let def = AtlasDefinition {
        sources: vec![AtlasSource::Directory {
            source: "/block/".to_string(),
            prefix: "block/".to_string(),
        }],
    };
    let sprites = stack
        .collect_sprites_for_atlas(&def)
        .expect("collect sprites");
    assert_eq!(sprites.len(), 1);
    assert_eq!(sprites[0].sprite_id, ResourceLocation::vanilla("block/stone"));
}

#[test]
fn zip_pack_open_normalizes_lookup_path() {
    let mut raw = Vec::new();
    {
        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut raw));
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("assets/minecraft/textures/block/stone.png", opts)
            .expect("start_file");
        zw.write_all(b"stone-bytes").expect("write");
        zw.finish().expect("finish");
    }

    let pack = ZipPack::from_bytes("mem", &raw).expect("zip from bytes");
    assert_eq!(
        pack.open("./assets/minecraft/textures/block/stone.png")
            .expect("open ./")
            .as_deref(),
        Some(b"stone-bytes".as_slice())
    );
    assert_eq!(
        pack.open("assets//minecraft/textures/block/stone.png")
            .expect("open //")
            .as_deref(),
        Some(b"stone-bytes".as_slice())
    );
}

#[test]
fn directory_pack_list_files_rejects_traversal_and_missing_dir_prefix() {
    let root = std::env::temp_dir().join(format!(
        "mtk_resource_dir_list_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("assets/minecraft/textures/block")).expect("mkdir");
    fs::write(
        root.join("assets/minecraft/textures/block/stone.png"),
        b"png",
    )
    .expect("write");

    let pack = DirectoryPack::new("dir", &root);
    assert_eq!(
        pack.list_files("assets/minecraft/textures/block/"),
        vec!["assets/minecraft/textures/block/stone.png".to_string()]
    );
    assert_eq!(
        pack.list_files("assets/minecraft/textures/block/sto"),
        vec!["assets/minecraft/textures/block/stone.png".to_string()]
    );
    assert!(pack.list_files("assets/nonexistent/").is_empty());
    assert!(pack.list_files("../").is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn animation_first_frame_index_skips_invalid_and_zero_time_frames() {
    let anim = AnimationMetadata {
        frames: Some(vec![
            AnimationFrame::Index(99),
            AnimationFrame::Detailed { index: 1, time: 0 },
            AnimationFrame::Detailed { index: 3, time: 2 },
        ]),
        ..Default::default()
    };
    assert_eq!(anim.first_frame_index(4), 3);
}

#[test]
fn skin_resolver_blocks_legacy_path_traversal() {
    let base = std::env::temp_dir().join(format!(
        "mtk_skin_traversal_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let cache_dir = base.join("cache");
    fs::create_dir_all(&cache_dir).expect("mkdir");
    let secret_png = base.join("secret.png");
    fs::write(&secret_png, b"\x89PNG\r\n\x1a\nsecret").expect("write secret");

    let resolver = SkinResolver::new(Some(cache_dir)).with_allow_network(false);
    assert!(resolver
        .try_resolve_cached(None, None, Some("../secret"))
        .is_none());
    assert!(secret_png.is_file());

    let _ = fs::remove_dir_all(&base);
}
