use std::path::Path;

use mtk_model::{BlockModelJson, BlockStateDefinition};
use mtk_testkit::{blockstate_json_path, model_json_path};

/// Reads a vanilla blockstate definition through the shared `mtk-testkit` asset resolver.
pub(crate) fn read_vanilla_blockstate(root: &Path, block_id: &str) -> Option<BlockStateDefinition> {
    std::fs::read_to_string(blockstate_json_path(root, block_id))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

/// Builds a model loader closure resolving parent models through `mtk-testkit`.
pub(crate) fn vanilla_model_loader(root: &Path) -> impl Fn(&str) -> Option<BlockModelJson> + '_ {
    move |id: &str| {
        std::fs::read_to_string(model_json_path(root, id))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
    }
}

#[path = "baker_integration/builtin_entities.rs"]
mod builtin_entities;
#[path = "baker_integration/culling_and_uv.rs"]
mod culling_and_uv;
#[path = "baker_integration/dedup_and_plants.rs"]
mod dedup_and_plants;
#[path = "baker_integration/special_models_and_rotations.rs"]
mod special_models_and_rotations;
