//! Procedural geometry for block kinds whose client renderer draws them instead of a block model.
//!
//! Each family gets one module that returns a `BlockModelJson`, so the ordinary model baker handles
//! UVs, culling and atlas binding. Values are transcribed from the client's own model classes; the
//! conversion rules (model space, plane/v conventions) are documented in
//! `docs/archive/review-2026-11/MIEX_REMOVAL_PLAN.md`.

pub(crate) mod banner;
pub(crate) mod bell;
pub(crate) mod chest;
pub(crate) mod copper_statue;
pub(crate) mod cube;
pub(crate) mod decorated_pot;
pub(crate) mod end_portal;
pub(crate) mod shulker;
pub(crate) mod skull;

use std::collections::HashMap;

use crate::parser::blockstate::BlockState;
use crate::parser::json::FaceJson;
use crate::BakedModel;

pub use decorated_pot::create_decorated_pot_baked_model;

/// Families that produce a ready `BakedModel` directly (their geometry bypasses the model format).
pub(crate) fn get_baked_block_entity_model(
    blockstate: &BlockState,
    entity: Option<&crate::block_entity::BlockEntityData>,
) -> Option<BakedModel> {
    let clean = blockstate
        .name
        .strip_prefix("minecraft:")
        .unwrap_or(&blockstate.name);

    if clean == "copper_golem_statue" || clean.ends_with("_copper_golem_statue") {
        return Some(copper_statue::create_copper_statue_baked_model(blockstate));
    }

    if clean == "decorated_pot" {
        if let Some(crate::block_entity::BlockEntityData::DecoratedPot { sherds }) = entity {
            let facing = blockstate
                .properties
                .get("facing")
                .and_then(|f| mtk_core::Direction::parse_loose(f))
                .unwrap_or(mtk_core::Direction::North);
            return Some(create_decorated_pot_baked_model(facing, sherds));
        }
    }
    None
}

/// Helper to create UV-explicit faces for a cuboid element with given texture variable and UVs.
pub fn make_box_faces(
    tex: &str,
    up: [f32; 4],
    down: [f32; 4],
    north: [f32; 4],
    south: [f32; 4],
    east: [f32; 4],
    west: [f32; 4],
) -> HashMap<String, FaceJson> {
    let mut map = HashMap::new();
    let entries = [
        ("up", up),
        ("down", down),
        ("north", north),
        ("south", south),
        ("east", east),
        ("west", west),
    ];
    for (dir, uv) in entries {
        map.insert(
            dir.to_string(),
            FaceJson {
                uv: Some(uv),
                texture: tex.to_string(),
                cullface: None,
                rotation: None,
                tintindex: None,
            },
        );
    }
    map
}

/// Faces with no explicit UV: the baker derives them from the element's own bounds.
pub fn make_simple_faces(tex: &str) -> HashMap<String, FaceJson> {
    let mut map = HashMap::new();
    for dir in &["north", "south", "east", "west", "up", "down"] {
        map.insert(
            dir.to_string(),
            FaceJson {
                uv: None,
                texture: tex.to_string(),
                cullface: None,
                rotation: None,
                tintindex: None,
            },
        );
    }
    map
}
