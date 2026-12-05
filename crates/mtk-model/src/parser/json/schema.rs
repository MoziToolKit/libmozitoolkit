use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::parser::mod_loaders::{is_obj_loader, ModelRootTransformJson};

use super::display::{GuiLight, ItemTransformsJson};

/// Model override rule based on item predicates (e.g. pulling bow, damage, clock time).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelOverride {
    pub predicate: HashMap<String, f32>,
    pub model: String,
}

/// High-level representation of a Minecraft Block Model JSON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BlockModelJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambientocclusion: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gui_light: Option<GuiLight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub textures: Option<HashMap<String, TextureValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elements: Option<Vec<ElementJson>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<ItemTransformsJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Vec<ModelOverride>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<String>,
    #[serde(
        default,
        rename = "porting_lib:loader",
        skip_serializing_if = "Option::is_none"
    )]
    pub porting_lib_loader: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtl_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip_v: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<HashMap<String, bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<HashMap<String, BlockModelJson>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_render_order: Option<Vec<String>>,
    #[serde(
        default,
        alias = "root_transforms",
        skip_serializing_if = "Option::is_none"
    )]
    pub transform: Option<ModelRootTransformJson>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl BlockModelJson {
    /// Parses a Minecraft model JSON byte slice (strict fast path with Gson-like trailing-token tolerance).
    pub fn from_json_slice(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        crate::parser::parse_minecraft_json_slice(bytes)
    }

    /// Collects all `(obj_model_path, mtl_override)` pairs declared on this model and any nested composite children.
    pub fn obj_model_references(&self) -> Vec<(&str, Option<&str>)> {
        let mut out = Vec::new();
        self.collect_obj_refs_recursive(&mut out);
        out
    }

    fn collect_obj_refs_recursive<'a>(&'a self, out: &mut Vec<(&'a str, Option<&'a str>)>) {
        let eff_loader = self
            .loader
            .as_deref()
            .or(self.porting_lib_loader.as_deref())
            .unwrap_or("");
        if (is_obj_loader(eff_loader) || eff_loader.is_empty()) && self.model.is_some() {
            if let Some(ref m) = self.model {
                out.push((m.as_str(), self.mtl_override.as_deref()));
            }
        }
        if let Some(ref children) = self.children {
            for child in children.values() {
                child.collect_obj_refs_recursive(out);
            }
        }
    }

    /// Collects all non-variable texture references declared on this model and any nested composite children.
    pub fn texture_references(&self) -> Vec<&str> {
        let mut out = Vec::new();
        self.collect_tex_refs_recursive(&mut out);
        out
    }

    fn collect_tex_refs_recursive<'a>(&'a self, out: &mut Vec<&'a str>) {
        if let Some(ref textures) = self.textures {
            for val in textures.values() {
                let s = val.as_str();
                if !s.is_empty() && !s.starts_with('#') {
                    out.push(s);
                }
            }
        }
        if let Some(ref children) = self.children {
            for child in children.values() {
                child.collect_tex_refs_recursive(out);
            }
        }
    }
}

/// Represents texture entries in Minecraft model JSON, which can be either a simple path
/// or a 1.21+ modern sprite object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TextureValue {
    Path(String),
    SpriteObject {
        sprite: String,
        #[serde(default)]
        force_translucent: Option<bool>,
    },
}

impl TextureValue {
    /// Returns the target sprite string path or reference.
    pub fn as_str(&self) -> &str {
        match self {
            TextureValue::Path(s) => s.as_str(),
            TextureValue::SpriteObject { sprite, .. } => sprite.as_str(),
        }
    }
}

/// Optional 3D transformation for elements (used by the builtin generators).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltinTransform {
    pub rotate: [f32; 3],
    pub pivot: [f32; 3],
}

impl Default for BuiltinTransform {
    fn default() -> Self {
        Self {
            rotate: [0.0, 0.0, 0.0],
            pivot: [8.0, 8.0, 8.0],
        }
    }
}

/// 3D box element within a model definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElementJson {
    pub from: [f32; 3],
    pub to: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<RotationJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<BuiltinTransform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shade: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_emission: Option<u8>,
    pub faces: HashMap<String, FaceJson>,
}

/// Rotation specification for an element around a fixed origin point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RotationJson {
    pub origin: [f32; 3],
    #[serde(flatten)]
    pub value: RotationValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rescale: Option<bool>,
}

/// Element rotation payload (`SingleAxis` or three-axis `Euler`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RotationValue {
    SingleAxis {
        axis: String,
        angle: f32,
    },
    Euler {
        #[serde(default)]
        x: f32,
        #[serde(default)]
        y: f32,
        #[serde(default)]
        z: f32,
    },
}

impl RotationJson {
    pub fn single_axis(&self) -> Option<(&str, f32)> {
        match &self.value {
            RotationValue::SingleAxis { axis, angle } => Some((axis.as_str(), *angle)),
            RotationValue::Euler { .. } => None,
        }
    }

    pub fn euler(&self) -> Option<(f32, f32, f32)> {
        match &self.value {
            RotationValue::Euler { x, y, z } => Some((*x, *y, *z)),
            RotationValue::SingleAxis { .. } => None,
        }
    }
}

/// Face properties of an element.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<[f32; 4]>,
    pub texture: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cullface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tintindex: Option<i16>,
}
