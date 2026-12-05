use super::*;

#[test]
fn test_deserialize_block_model_cube() {
    let json_data = r##"{
        "parent": "minecraft:block/block",
        "textures": {
            "particle": "#all",
            "all": "minecraft:block/stone"
        },
        "elements": [
            {
                "from": [0, 0, 0],
                "to": [16, 16, 16],
                "faces": {
                    "down":  { "uv": [0, 0, 16, 16], "texture": "#all", "cullface": "down" },
                    "up":    { "uv": [0, 0, 16, 16], "texture": "#all", "cullface": "up" },
                    "north": { "uv": [0, 0, 16, 16], "texture": "#all", "cullface": "north" },
                    "south": { "uv": [0, 0, 16, 16], "texture": "#all", "cullface": "south" },
                    "west":  { "uv": [0, 0, 16, 16], "texture": "#all", "cullface": "west" },
                    "east":  { "uv": [0, 0, 16, 16], "texture": "#all", "cullface": "east" }
                }
            }
        ]
    }"##;

    let model: BlockModelJson = serde_json::from_str(json_data).unwrap();
    assert_eq!(model.parent, Some("minecraft:block/block".to_string()));
    let textures = model.textures.as_ref().unwrap();
    assert_eq!(
        textures.get("all").unwrap().as_str(),
        "minecraft:block/stone"
    );
    assert_eq!(model.elements.as_ref().unwrap().len(), 1);

    // Test hierarchy and texture resolution
    let resolved = model.resolve_hierarchy("test:model", |_| None).unwrap();
    assert_eq!(
        resolved.textures.get("all").unwrap(),
        "minecraft:block/stone"
    );
    assert_eq!(
        resolved.textures.get("particle").unwrap(),
        "minecraft:block/stone"
    );
    assert_eq!(resolved.elements.len(), 1);
    assert_eq!(
        resolved.elements[0].faces.get("up").unwrap().texture,
        "minecraft:block/stone"
    );
}

#[test]
fn test_parent_inheritance() {
    let parent_json = r##"{
        "textures": {
            "base": "minecraft:block/dirt"
        },
        "elements": [
            {
                "from": [0, 0, 0],
                "to": [16, 8, 16],
                "faces": {
                    "up": { "texture": "#base" }
                }
            }
        ]
    }"##;

    let child_json = r##"{
        "parent": "minecraft:block/slab_base",
        "textures": {
            "base": "minecraft:block/oak_planks"
        }
    }"##;

    let child: BlockModelJson = serde_json::from_str(child_json).unwrap();
    let parent: BlockModelJson = serde_json::from_str(parent_json).unwrap();

    let resolved = child
        .resolve_hierarchy("minecraft:block/oak_slab", |id| {
            if id == "minecraft:block/slab_base" {
                Some(parent.clone())
            } else {
                None
            }
        })
        .unwrap();

    assert_eq!(resolved.elements.len(), 1);
    assert_eq!(resolved.elements[0].to, [16.0, 8.0, 16.0]);
    // Child's texture should override parent's
    assert_eq!(
        resolved.elements[0].faces.get("up").unwrap().texture,
        "minecraft:block/oak_planks"
    );
}

#[test]
fn test_display_transforms_deserialization_and_inheritance() {
    let parent_json = r##"{
        "gui_light": "side",
        "display": {
            "thirdperson_righthand": {
                "rotation": [75, 45, 0],
                "translation": [0, 2.5, 0],
                "scale": [0.375, 0.375, 0.375]
            },
            "fixed": {
                "rotation": [0, 180, 0],
                "translation": [0, 0, 0],
                "scale": [0.5, 0.5, 0.5]
            }
        }
    }"##;

    let child_json = r##"{
        "parent": "minecraft:item/parent_tool",
        "gui_light": "front",
        "display": {
            "gui": {
                "rotation": [0, 0, 0],
                "translation": [0, 0, 0],
                "scale": [1.0, 1.0, 1.0]
            }
        },
        "overrides": [
            {
                "predicate": { "damaged": 1.0, "damage": 0.5 },
                "model": "minecraft:item/broken_tool"
            }
        ]
    }"##;

    let parent: BlockModelJson = serde_json::from_str(parent_json).unwrap();
    let child: BlockModelJson = serde_json::from_str(child_json).unwrap();

    assert_eq!(parent.gui_light, Some(GuiLight::Side));
    assert_eq!(child.gui_light, Some(GuiLight::Front));
    assert_eq!(child.overrides.as_ref().unwrap().len(), 1);

    let resolved = child
        .resolve_hierarchy("minecraft:item/sword", |id| {
            if id == "minecraft:item/parent_tool" {
                Some(parent.clone())
            } else {
                None
            }
        })
        .unwrap();

    // 1. gui_light: child overrides parent
    assert_eq!(resolved.gui_light, Some(GuiLight::Front));

    // 2. overrides: inherited from child
    assert_eq!(resolved.overrides.len(), 1);
    assert_eq!(resolved.overrides[0].model, "minecraft:item/broken_tool");
    assert_eq!(resolved.overrides[0].predicate.get("damaged"), Some(&1.0));

    // 3. display slots:
    // gui is defined on child
    let gui_tf = resolved.transforms.get(ItemDisplayContext::Gui).unwrap();
    assert_eq!(gui_tf.scale, [1.0, 1.0, 1.0]);

    // fixed is inherited from parent
    let fixed_tf = resolved.transforms.get(ItemDisplayContext::Fixed).unwrap();
    assert_eq!(fixed_tf.rotation, [0.0, 180.0, 0.0]);
    assert_eq!(fixed_tf.scale, [0.5, 0.5, 0.5]);

    // thirdperson_righthand is inherited from parent
    let tp_right = resolved
        .transforms
        .get(ItemDisplayContext::ThirdpersonRighthand)
        .unwrap();
    assert_eq!(tp_right.rotation, [75.0, 45.0, 0.0]);
    // translation in pixels [0, 2.5, 0] scaled by 0.0625 = [0, 0.15625, 0]
    assert_eq!(tp_right.translation, [0.0, 2.5 * 0.0625, 0.0]);

    // thirdperson_lefthand was not specified, so it falls back to thirdperson_righthand
    let tp_left = resolved
        .transforms
        .get(ItemDisplayContext::ThirdpersonLefthand)
        .unwrap();
    assert_eq!(tp_left, tp_right);

    // ground was not specified anywhere, so it is None
    assert!(resolved
        .transforms
        .get(ItemDisplayContext::Ground)
        .is_none());
}

#[test]
fn test_light_emission_deserialization() {
    let json_data = r##"{
        "elements": [
            {
                "from": [0, 0, 0],
                "to": [16, 16, 16],
                "light_emission": 15,
                "faces": {
                    "up": { "texture": "#all" }
                }
            }
        ]
    }"##;

    let model: BlockModelJson = serde_json::from_str(json_data).unwrap();
    let resolved = model.resolve_hierarchy("test:light", |_| None).unwrap();
    assert_eq!(resolved.elements.len(), 1);
    assert_eq!(resolved.elements[0].light_emission, 15);
}
