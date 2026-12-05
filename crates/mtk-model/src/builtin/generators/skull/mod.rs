//! Skull and head geometry.
//!
//! Source of truth: `SkullBlockRenderer` plus the per-kind head models (`HumanoidHeadModel`,
//! `DragonHeadModel`, `PiglinHeadModel`, ...) and `SkullBlockRenderer.getRenderType` for the sheet.

mod tables;

use std::collections::HashMap;

use crate::block_entity::skull::SkullKind;
use crate::block_entity::{BlockEntityData, PlayerProfileData};
use crate::parser::blockstate::BlockState;
use crate::parser::json::{
    BlockModelJson, BuiltinTransform, ElementJson, FaceJson, RotationJson, RotationValue,
    TextureValue,
};

use tables::{
    SkullBox, DRAGON_FLOOR, DRAGON_WALL, FACE_KEYS, PIGLIN_FLOOR, PIGLIN_WALL, PLAYER_FLOOR,
    PLAYER_WALL, SKELETON_FLOOR, SKELETON_WALL, ZOMBIE_FLOOR, ZOMBIE_WALL,
};

/// Picks the box table for `kind` and orientation.
fn boxes(kind: SkullKind, wall: bool) -> &'static [SkullBox] {
    match (kind, wall) {
        (SkullKind::Skeleton | SkullKind::WitherSkeleton | SkullKind::Creeper, false) => {
            &SKELETON_FLOOR
        }
        (SkullKind::Skeleton | SkullKind::WitherSkeleton | SkullKind::Creeper, true) => {
            &SKELETON_WALL
        }
        (SkullKind::Zombie, false) => &ZOMBIE_FLOOR,
        (SkullKind::Zombie, true) => &ZOMBIE_WALL,
        (SkullKind::Dragon, false) => &DRAGON_FLOOR,
        (SkullKind::Dragon, true) => &DRAGON_WALL,
        (SkullKind::Piglin, false) => &PIGLIN_FLOOR,
        (SkullKind::Piglin, true) => &PIGLIN_WALL,
        (SkullKind::Player, false) => &PLAYER_FLOOR,
        (SkullKind::Player, true) => &PLAYER_WALL,
    }
}

/// `SkullBlockRenderer` rotates the head by the block's `rotation` (22.5 degrees per step, offset
/// by 180) or by the wall facing.
fn rotation_degrees(blockstate: &BlockState) -> f32 {
    let is_wall = blockstate.name.contains("_wall_");
    if is_wall {
        match blockstate
            .properties
            .get("facing")
            .map(String::as_str)
            .unwrap_or("north")
        {
            "east" => 270.0,
            "south" => 0.0,
            "west" => 90.0,
            _ => 180.0,
        }
    } else {
        let step = blockstate
            .properties
            .get("rotation")
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(0.0);
        let angle = 22.5 * step + 180.0;
        if angle >= 360.0 {
            angle - 360.0
        } else {
            angle
        }
    }
}

/// Sheet for the head: the player's profile texture when one is available, otherwise the sheet the
/// kind defaults to (`SkullBlockRenderer.getRenderType`).
fn skull_sheet(
    kind: SkullKind,
    blockstate: &BlockState,
    entity: Option<&BlockEntityData>,
) -> String {
    if let Some(BlockEntityData::Skull {
        profile: Some(profile),
        ..
    }) = entity
    {
        if let Some(texture) = player_texture(profile) {
            return texture;
        }
    }
    let effective = SkullKind::from_block_name(&blockstate.name).unwrap_or(kind);
    effective.default_texture_path().to_string()
}

fn player_texture(profile: &PlayerProfileData) -> Option<String> {
    let texture = profile.texture_identifier();
    (!texture.is_empty()).then_some(texture)
}

/// Builds the skull/head model, or `None` when `blockstate` is not a skull.
pub(crate) fn build_skull_model(
    blockstate: &BlockState,
    entity: Option<&BlockEntityData>,
) -> Option<BlockModelJson> {
    let short = blockstate
        .name
        .strip_prefix("minecraft:")
        .unwrap_or(&blockstate.name);
    let kind = SkullKind::from_block_name(short)?;
    let wall = short.contains("_wall_");
    let transform = BuiltinTransform {
        rotate: [0.0, rotation_degrees(blockstate), 0.0],
        pivot: [8.0, 8.0, 8.0],
    };

    let elements = boxes(kind, wall)
        .iter()
        .map(|spec| {
            let mut faces = HashMap::new();
            for (index, key) in FACE_KEYS.iter().enumerate() {
                faces.insert(
                    (*key).to_string(),
                    FaceJson {
                        uv: Some(spec.uvs[index]),
                        texture: "#texture".to_string(),
                        cullface: None,
                        rotation: None,
                        tintindex: None,
                    },
                );
            }
            ElementJson {
                from: spec.from,
                to: spec.to,
                rotation: spec.rotation.map(|(origin, axis, angle)| RotationJson {
                    origin,
                    value: RotationValue::SingleAxis {
                        axis: axis.to_string(),
                        angle,
                    },
                    rescale: None,
                }),
                transform: Some(transform.clone()),
                shade: Some(true),
                light_emission: None,
                faces,
            }
        })
        .collect();

    let sheet = skull_sheet(kind, blockstate, entity);
    let mut textures = HashMap::new();
    textures.insert("texture".to_string(), TextureValue::Path(sheet));
    textures.insert(
        "particle".to_string(),
        TextureValue::Path("minecraft:entity/player/wide/steve".to_string()),
    );

    Some(BlockModelJson {
        parent: None,
        ambientocclusion: Some(true),
        gui_light: None,
        textures: Some(textures),
        elements: Some(elements),
        display: None,
        overrides: None,
        ..Default::default()
    })
}
