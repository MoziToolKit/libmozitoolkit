//! Item-model baking contract: every item model must either produce geometry with its own
//! display transforms, or be reported as a bake failure. Silent substitution with a block
//! model is forbidden — that is how item frames ended up with guessed scale and orientation.

use mtk_model::ItemTransforms;
use mtk_resource::{DirectoryPack, MemoryPack, ResourcePackStack};

fn png(rgba: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba(rgba));
    let mut bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut bytes);
    img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
    bytes
}

fn build_stack() -> ResourcePackStack {
    let mut stack = ResourcePackStack::new();
    let mut pack = MemoryPack::new("ItemModelTest");

    pack.insert(
        "assets/minecraft/textures/item/sprite.png",
        png([255, 0, 0, 255]),
    );
    pack.insert(
        "assets/minecraft/textures/block/gadget.png",
        png([0, 255, 0, 255]),
    );

    // 2D sprite item: geometry from the layer texture, display inherited from `item/generated`.
    pack.insert(
        "assets/minecraft/models/item/generated.json",
        br#"{
            "display": {
                "fixed": { "rotation": [0, 180, 0], "translation": [0, 0, 0], "scale": [1, 1, 1] },
                "gui": { "rotation": [0, 0, 0], "translation": [0, 0, 0], "scale": [1, 1, 1] }
            }
        }"#
        .to_vec(),
    );
    pack.insert(
        "assets/minecraft/models/item/sprite.json",
        br#"{
            "parent": "minecraft:item/generated",
            "textures": { "layer0": "minecraft:item/sprite" }
        }"#
        .to_vec(),
    );

    // 3D block-entity item: display lives on the item template, geometry on the block model.
    pack.insert(
        "assets/minecraft/models/item/template_gadget.json",
        br#"{
            "display": {
                "gui": { "rotation": [30, 45, 0], "translation": [0, 0, 0], "scale": [0.625, 0.625, 0.625] },
                "fixed": { "rotation": [0, 180, 0], "translation": [0, 0, 0], "scale": [1, 1, 1] }
            }
        }"#
        .to_vec(),
    );
    pack.insert(
        "assets/minecraft/models/item/gadget.json",
        br#"{ "parent": "minecraft:item/template_gadget" }"#.to_vec(),
    );
    pack.insert(
        "assets/minecraft/models/block/gadget.json",
        br##"{
            "textures": { "all": "minecraft:block/gadget" },
            "elements": [
                {
                    "from": [1, 0, 1],
                    "to": [15, 14, 15],
                    "faces": {
                        "up":    { "texture": "#all" },
                        "down":  { "texture": "#all" },
                        "north": { "texture": "#all" },
                        "south": { "texture": "#all" },
                        "west":  { "texture": "#all" },
                        "east":  { "texture": "#all" }
                    }
                }
            ]
        }"##
        .to_vec(),
    );
    pack.insert(
        "assets/minecraft/blockstates/gadget.json",
        br#"{ "variants": { "": { "model": "minecraft:block/gadget" } } }"#.to_vec(),
    );

    // Nothing to bake: no elements, no layer textures, no block counterpart.
    pack.insert(
        "assets/minecraft/models/item/unsupported.json",
        br#"{
            "display": { "fixed": { "rotation": [0, 180, 0], "translation": [0, 0, 0], "scale": [1, 1, 1] } }
        }"#
        .to_vec(),
    );

    stack.push_pack(Box::new(pack));
    stack
}

#[test]
fn item_models_get_geometry_and_keep_their_own_display_transforms() {
    let db = libmtk::prebake_all_models(&build_stack(), None).expect("prebake");

    // 1. 2D sprite: extruded geometry + inherited display.
    let sprite = db
        .get_item("minecraft:item/sprite")
        .expect("sprite item must be baked");
    assert!(!sprite.elements.is_empty(), "sprite must have geometry");
    assert_eq!(
        sprite.transforms.fixed.map(|t| t.rotation),
        Some([0.0, 180.0, 0.0]),
        "sprite must keep its inherited display transforms"
    );
    assert_eq!(sprite.gui_light, Some(mtk_model::GuiLight::Front));

    // 2. builtin/entity item: geometry from the block model, display from the item template.
    let gadget = db
        .get_item("minecraft:item/gadget")
        .expect("block-entity item must be baked from block geometry");
    assert_eq!(gadget.elements.len(), 1, "block geometry must be used");
    let gui = gadget
        .transforms
        .gui
        .expect("item template gui transform must survive");
    assert_eq!(gui.rotation, [30.0, 45.0, 0.0]);
    assert_eq!(gui.scale, [0.625, 0.625, 0.625]);
    assert!(
        gadget.transforms != ItemTransforms::default(),
        "block-entity items must never fall back to identity transforms"
    );

    // 3. The bare block entry must stay the block model, not be overwritten by item data.
    let block = db
        .models
        .get("minecraft:gadget")
        .expect("blockstate entry must exist");
    assert_eq!(
        block.transforms,
        ItemTransforms::default(),
        "item insertion must not clobber the blockstate entry with item display data"
    );

    // 4. Explicit `item/...` requests never resolve to a fuzzy blockstate variant.
    assert!(
        db.get_item("minecraft:item/unsupported").is_none(),
        "an unbakeable item model must resolve to None, not to a guessed block model"
    );
    assert!(
        db.get_item("minecraft:gadget").is_some(),
        "bare block ids may still resolve a representative blockstate"
    );

    // 5. The failure is recorded instead of disappearing.
    let failures = db.bake_failures();
    let unsupported = failures
        .iter()
        .find(|failure| failure.key == "minecraft:item/unsupported")
        .expect("unbakeable item model must be reported");
    assert_eq!(unsupported.reason, "no_geometry");
    assert!(
        !failures
            .iter()
            .any(|failure| failure.key == "minecraft:item/gadget"),
        "resolved items must not be reported as failures"
    );
}

/// Real-asset guard: every vanilla item model the renderer can reach must either bake with
/// its own display transforms or be reported as a failure.
#[test]
fn real_vanilla_item_models_keep_display_transforms() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    // <repo>/crates/libmtk -> <repo> -> the sibling asset checkout directory
    let workspace_root = manifest_dir
        .ancestors()
        .nth(3)
        .expect("crate is nested under the repository root");
    let root = std::env::var("MTK_TEST_ASSETS").unwrap_or_else(|_| {
        workspace_root
            .join("Minecraft_Source")
            .to_string_lossy()
            .into_owned()
    });
    if !std::path::Path::new(&root)
        .join("assets/minecraft/models/item")
        .is_dir()
    {
        eprintln!("[mtk] skipping: no vanilla assets at {root}");
        return;
    }

    let mut stack = ResourcePackStack::new();
    stack.push_pack(Box::new(DirectoryPack::new("Vanilla", &root)));
    let db = libmtk::prebake_all_models(&stack, None).expect("prebake vanilla");

    for item in [
        "minecraft:item/chest",
        "minecraft:item/shulker_box",
        "minecraft:item/decorated_pot",
        "minecraft:item/conduit",
        "minecraft:item/bow",
        "minecraft:item/player_head",
        "minecraft:item/white_banner",
        "minecraft:item/copper_golem_statue",
        "minecraft:item/white_bed",
    ] {
        let model = db
            .get_item(item)
            .unwrap_or_else(|| panic!("{item} must be baked"));
        assert!(!model.elements.is_empty(), "{item} must carry geometry");
        assert!(
            model.transforms != ItemTransforms::default(),
            "{item} must keep item display transforms"
        );
    }

    // Verify exact `fixed` display transforms inherited from 1.21.4+ `items/*.json` base templates.
    let head_fixed = db
        .get_item("minecraft:item/player_head")
        .unwrap()
        .transforms
        .fixed
        .expect("player_head must have fixed display transform");
    assert_eq!(head_fixed.rotation, [0.0, 180.0, 0.0]);
    assert_eq!(head_fixed.translation, [0.0, 0.25, 0.0]);
    assert_eq!(head_fixed.scale, [1.0, 1.0, 1.0]);

    let banner_fixed = db
        .get_item("minecraft:item/white_banner")
        .unwrap()
        .transforms
        .fixed
        .expect("white_banner must have fixed display transform");
    assert_eq!(banner_fixed.rotation, [0.0, 180.0, 0.0]);
    assert_eq!(banner_fixed.scale, [0.5, 0.5, 0.5]);

    let statue_fixed = db
        .get_item("minecraft:item/copper_golem_statue")
        .unwrap()
        .transforms
        .fixed
        .expect("copper_golem_statue must have fixed display transform");
    assert_eq!(statue_fixed.rotation, [0.0, 180.0, 0.0]);
    assert_eq!(statue_fixed.scale, [0.5, 0.5, 0.5]);

    // Verify 1.21.4+ declarative ItemModelSelector trees are compiled and their leaf models baked.
    let bee_nest = db
        .get_item("minecraft:item/bee_nest")
        .expect("bee_nest must be baked");
    let bee_sel = bee_nest
        .item_selector
        .as_ref()
        .expect("bee_nest must carry a compiled block_state ItemModelSelector");
    let mut honey_props = std::collections::BTreeMap::new();
    honey_props.insert("honey_level".to_string(), "5".to_string());
    let honey_item = mtk_model::FramedItemData {
        item_id: "minecraft:bee_nest".to_string(),
        block_state_properties: honey_props,
        ..Default::default()
    };
    let honey_key = bee_sel
        .evaluate(&honey_item, mtk_model::ItemDisplayContext::Fixed)
        .expect("honey_level=5 must resolve");
    assert_eq!(honey_key, "minecraft:block/bee_nest_honey");
    assert!(
        db.get(honey_key).is_some(),
        "selector leaf model {honey_key} must be baked into BakedModelDatabase"
    );

    let chestplate = db
        .get_item("minecraft:item/diamond_chestplate")
        .expect("diamond_chestplate must be baked");
    let trim_sel = chestplate
        .item_selector
        .as_ref()
        .expect("diamond_chestplate must carry a compiled trim_material ItemModelSelector");
    let trimmed_armor = mtk_model::FramedItemData {
        item_id: "minecraft:diamond_chestplate".to_string(),
        trim_material: Some("minecraft:quartz".to_string()),
        ..Default::default()
    };
    let trim_key = trim_sel
        .evaluate(&trimmed_armor, mtk_model::ItemDisplayContext::Fixed)
        .expect("quartz trim must resolve");
    assert_eq!(trim_key, "minecraft:item/diamond_chestplate_quartz_trim");
    assert!(
        db.get(trim_key).is_some(),
        "selector leaf model {trim_key} must be baked into BakedModelDatabase"
    );

    // Composite bed item must span both head (z=0..1) and foot (z=1..2) with template_bed fixed transform.
    let bed = db
        .get_item("minecraft:item/white_bed")
        .expect("white_bed composite item must be baked");
    let mut bed_min_z = f32::INFINITY;
    let mut bed_max_z = f32::NEG_INFINITY;
    for el in &bed.elements {
        for face in el.faces.values() {
            for v in &face.vertices {
                bed_min_z = bed_min_z.min(v.z);
                bed_max_z = bed_max_z.max(v.z);
            }
        }
    }
    assert!(
        bed_min_z <= 0.01 && bed_max_z >= 1.99,
        "white_bed composite must span 2 blocks in Z (got {bed_min_z}..{bed_max_z})"
    );
    let bed_fixed = bed
        .transforms
        .fixed
        .expect("white_bed must inherit template_bed fixed display transform");
    assert_eq!(bed_fixed.rotation, [270.0, 180.0, 0.0]);
    assert_eq!(bed_fixed.scale, [0.5, 0.5, 0.5]);

    // 2D flat extruded items must live in canonical [0, 1] block space (centered at 0.5),
    // not [-0.5, 0.5], so ItemTransform.apply(-0.5) centers them accurately in item frames.
    let sword = db
        .get_item("minecraft:item/diamond_sword")
        .expect("diamond_sword must be baked");
    for el in &sword.elements {
        for face in el.faces.values() {
            for v in &face.vertices {
                assert!(
                    v.x >= -0.001 && v.x <= 1.001 && v.y >= -0.001 && v.y <= 1.001,
                    "diamond_sword vertex out of [0, 1] block space: {v:?}"
                );
                assert!(
                    v.z >= 0.45 && v.z <= 0.55,
                    "diamond_sword Z not centered around 0.5: {v:?}"
                );
            }
        }
    }

    // Block-context entries must not be overwritten by item models.
    let chest_block = db
        .models
        .get("minecraft:chest")
        .expect("blockstate entry must survive");
    assert_eq!(
        chest_block.transforms,
        ItemTransforms::default(),
        "blockstate entry must not inherit item display data"
    );

    // Known unbakeable builtin-entity items are reported, never guessed.
    let failures = db.bake_failures();
    assert!(
        failures.iter().any(|f| f.key == "minecraft:item/shield"),
        "shield has no bakeable geometry and must be reported"
    );
    assert!(
        !failures.iter().any(|f| f.key == "minecraft:item/chest"),
        "resolved items must not be reported as failures"
    );
    assert!(db.get_item("minecraft:item/shield").is_none());

    // Full audit of every vanilla 26.2 `assets/minecraft/items/*.json` entry.
    let items_dir = std::path::Path::new(&root).join("assets/minecraft/items");
    if items_dir.is_dir() {
        let mut total_items = 0usize;
        let mut missing_items = Vec::new();
        let mut empty_geom_items = Vec::new();
        let mut abnormal_bounds_items = Vec::new();

        let mut entries: Vec<_> = std::fs::read_dir(&items_dir)
            .expect("read items dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
            .collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let stem = entry
                .path()
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .to_string();
            total_items += 1;
            let key = format!("minecraft:item/{stem}");
            let Some(model) = db.get_item(&key) else {
                missing_items.push(stem);
                continue;
            };
            if model.elements.is_empty() && model.obj_faces.is_empty() {
                if stem != "air" {
                    empty_geom_items.push(stem);
                }
                continue;
            }
            let mut min_v = glam::Vec3::splat(f32::INFINITY);
            let mut max_v = glam::Vec3::splat(f32::NEG_INFINITY);
            for el in &model.elements {
                for face in el.faces.values() {
                    for v in &face.vertices {
                        min_v = min_v.min(*v);
                        max_v = max_v.max(*v);
                    }
                }
            }
            if min_v.x < -1.0
                || min_v.y < -1.0
                || min_v.z < -1.0
                || max_v.x > 2.5
                || max_v.y > 2.5
                || max_v.z > 2.5
            {
                abnormal_bounds_items.push((stem, min_v, max_v));
            }
        }

        println!(
            "=== FULL VANILLA ITEM AUDIT: {total_items} total | {} missing | {} empty | {} abnormal bounds ===",
            missing_items.len(),
            empty_geom_items.len(),
            abnormal_bounds_items.len()
        );
        if !missing_items.is_empty() {
            println!("Missing items: {missing_items:?}");
        }
        if !empty_geom_items.is_empty() {
            println!("Empty geometry items: {empty_geom_items:?}");
        }
        if !abnormal_bounds_items.is_empty() {
            println!("Abnormal bounds items: {abnormal_bounds_items:?}");
        }
        assert_eq!(
            missing_items,
            vec!["shield".to_string()],
            "only shield (no builtin entity mesh) should be missing across all 1537 vanilla items"
        );
        assert!(
            empty_geom_items.is_empty(),
            "no non-air item should have empty geometry: {empty_geom_items:?}"
        );
        assert!(
            abnormal_bounds_items.is_empty(),
            "no item should have abnormal bounds: {abnormal_bounds_items:?}"
        );
    }
}

#[cfg(feature = "zip")]
#[test]
fn spbr_animated_item_texture_bakes_single_frame_0() {
    let Some(spbr_zip) = mtk_testkit::resource_pack_zip() else {
        mtk_testkit::skip("no SPBR resource pack zip");
        return;
    };
    let Some(vanilla_root) = mtk_testkit::real_assets_root() else {
        mtk_testkit::skip("no vanilla real assets root");
        return;
    };

    let mut stack = ResourcePackStack::new();
    stack.push_pack(Box::new(DirectoryPack::new("Vanilla", &vanilla_root)));
    stack.push_pack(Box::new(
        mtk_resource::ZipPack::from_file("SPBR", &spbr_zip).expect("open SPBR zip"),
    ));

    let db = libmtk::prebake_all_models(&stack, None).expect("prebake vanilla + SPBR");
    for item in ["minecraft:item/soul_campfire", "minecraft:item/campfire"] {
        let model = db
            .get_item(item)
            .unwrap_or_else(|| panic!("{item} must be baked with SPBR"));
        assert!(!model.elements.is_empty(), "{item} must have geometry");
        for el in &model.elements {
            for face in el.faces.values() {
                for v in &face.vertices {
                    // Frame 0 is 16x16, so every vertex Y coordinate must align to the 1/16 pixel
                    // grid (never squashed to 1/128 slices from the 16x128 animation strip).
                    let scaled_y = v.y * 16.0;
                    assert!(
                        (scaled_y - scaled_y.round()).abs() < 1e-4,
                        "{item} vertex Y={} is not on 1/16 grid (scaled={scaled_y}): animated strip was not cropped to frame 0",
                        v.y
                    );
                }
            }
        }
    }
}
