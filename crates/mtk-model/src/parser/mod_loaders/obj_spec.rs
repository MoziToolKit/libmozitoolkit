use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Returns `true` when `loader` names a declarative Wavefront OBJ model loader.
#[inline]
pub(crate) fn is_obj_loader(loader: &str) -> bool {
    matches!(
        loader,
        "forge:obj" | "neoforge:obj" | "porting_lib:obj" | "immersiveengineering:ie_obj"
    )
}

/// Returns `true` when `loader` names a declarative composite model loader.
#[inline]
pub(crate) fn is_composite_loader(loader: &str) -> bool {
    matches!(
        loader,
        "forge:composite" | "neoforge:composite" | "porting_lib:composite"
    )
}

/// Resolved Wavefront OBJ model specification inside a `ResolvedBlockModel`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedObjSpec {
    pub model_path: String,
    pub fallback_namespace: String,
    pub mtl_override: Option<String>,
    pub flip_v: bool,
    pub visibility: HashMap<String, bool>,
    pub textures: HashMap<String, String>,
    pub root_transform: Option<[f32; 16]>,
}

/// Extracts the model namespace prefix (`"create"` from `"create:block/wheel"`), defaulting to `"minecraft"`.
#[inline]
pub(crate) fn model_namespace(model_id: &str) -> String {
    model_id
        .split_once(':')
        .map(|(ns, _)| ns.to_string())
        .unwrap_or_else(|| "minecraft".to_string())
}
