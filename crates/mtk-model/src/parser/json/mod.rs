mod display;
mod resolve;
mod schema;

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::parser::mod_loaders::ResolvedObjSpec;

pub use display::{GuiLight, ItemDisplayContext, ItemTransforms, ModelTransform};
pub use schema::{
    BlockModelJson, BuiltinTransform, ElementJson, FaceJson, ModelOverride, RotationJson,
    RotationValue, TextureValue,
};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

/// Fully canonical resolved Block Model with parent hierarchy and texture variables flattened.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResolvedBlockModel {
    pub ambientocclusion: bool,
    pub gui_light: Option<GuiLight>,
    pub textures: HashMap<String, String>,
    pub elements: Vec<ResolvedElement>,
    #[serde(default)]
    pub obj_specs: Vec<ResolvedObjSpec>,
    pub transforms: ItemTransforms,
    pub overrides: Vec<ModelOverride>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl ResolvedBlockModel {
    /// Returns `true` when this resolved model carries box elements or OBJ geometry.
    #[inline]
    pub fn has_geometry(&self) -> bool {
        !self.elements.is_empty() || !self.obj_specs.is_empty()
    }
}

/// Resolved element with concrete textures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedElement {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub rotation: Option<RotationJson>,
    pub transform: Option<BuiltinTransform>,
    #[serde(default)]
    pub root_transform: Option<[f32; 16]>,
    pub shade: bool,
    pub light_emission: u8,
    pub faces: HashMap<String, ResolvedFace>,
}

/// Resolved element face with concrete texture identifier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedFace {
    pub uv: Option<[f32; 4]>,
    pub texture: String,
    pub cullface: Option<String>,
    pub rotation: u32,
    pub tintindex: i16,
}
