use serde::{Deserialize, Serialize};

pub(crate) fn default_scale_one() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

/// Viewport/render lighting mode in Minecraft models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuiLight {
    Front,
    Side,
}

/// Canonical display context enum matching vanilla Minecraft's `ItemDisplayContext`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemDisplayContext {
    ThirdpersonRighthand,
    ThirdpersonLefthand,
    FirstpersonRighthand,
    FirstpersonLefthand,
    Head,
    Gui,
    Ground,
    Fixed,
    OnShelf,
}

/// Raw JSON viewport 3D display transform (translation specified in pixels).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ItemTransformJson {
    #[serde(default)]
    pub rotation: [f32; 3],
    #[serde(default)]
    pub translation: [f32; 3],
    #[serde(default = "default_scale_one")]
    pub scale: [f32; 3],
}

impl Default for ItemTransformJson {
    fn default() -> Self {
        Self {
            rotation: [0.0, 0.0, 0.0],
            translation: [0.0, 0.0, 0.0],
            scale: default_scale_one(),
        }
    }
}

impl ItemTransformJson {
    /// Converts raw JSON transform (translation in pixels) into normalized `ModelTransform`
    /// where translation is in standard block units (scaled by 1/16 = 0.0625).
    #[inline]
    pub fn to_model_transform(self) -> ModelTransform {
        ModelTransform {
            rotation: self.rotation,
            translation: [
                self.translation[0] * 0.0625,
                self.translation[1] * 0.0625,
                self.translation[2] * 0.0625,
            ],
            scale: self.scale,
        }
    }
}

/// Raw JSON display transform dictionary across standard contexts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ItemTransformsJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thirdperson_righthand: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thirdperson_lefthand: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firstperson_righthand: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firstperson_lefthand: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gui: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<ItemTransformJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_shelf: Option<ItemTransformJson>,
}

/// Standardized 3D viewport transformation with translation normalized to block space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ModelTransform {
    #[serde(default)]
    pub rotation: [f32; 3],
    #[serde(default)]
    pub translation: [f32; 3],
    #[serde(default = "default_scale_one")]
    pub scale: [f32; 3],
}

impl Default for ModelTransform {
    fn default() -> Self {
        Self {
            rotation: [0.0, 0.0, 0.0],
            translation: [0.0, 0.0, 0.0],
            scale: default_scale_one(),
        }
    }
}

/// Fully resolved display transforms across standard viewport contexts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ItemTransforms {
    #[serde(default)]
    pub thirdperson_righthand: Option<ModelTransform>,
    #[serde(default)]
    pub thirdperson_lefthand: Option<ModelTransform>,
    #[serde(default)]
    pub firstperson_righthand: Option<ModelTransform>,
    #[serde(default)]
    pub firstperson_lefthand: Option<ModelTransform>,
    #[serde(default)]
    pub head: Option<ModelTransform>,
    #[serde(default)]
    pub gui: Option<ModelTransform>,
    #[serde(default)]
    pub ground: Option<ModelTransform>,
    #[serde(default)]
    pub fixed: Option<ModelTransform>,
    #[serde(default)]
    pub on_shelf: Option<ModelTransform>,
}

impl ItemTransforms {
    /// Returns the transform for a given display context.
    pub fn get(&self, context: ItemDisplayContext) -> Option<ModelTransform> {
        match context {
            ItemDisplayContext::ThirdpersonRighthand => self.thirdperson_righthand,
            ItemDisplayContext::ThirdpersonLefthand => self.thirdperson_lefthand,
            ItemDisplayContext::FirstpersonRighthand => self.firstperson_righthand,
            ItemDisplayContext::FirstpersonLefthand => self.firstperson_lefthand,
            ItemDisplayContext::Head => self.head,
            ItemDisplayContext::Gui => self.gui,
            ItemDisplayContext::Ground => self.ground,
            ItemDisplayContext::Fixed => self.fixed,
            ItemDisplayContext::OnShelf => self.on_shelf,
        }
    }

    /// Sets the transform for a given display context.
    pub fn set(&mut self, context: ItemDisplayContext, transform: Option<ModelTransform>) {
        match context {
            ItemDisplayContext::ThirdpersonRighthand => self.thirdperson_righthand = transform,
            ItemDisplayContext::ThirdpersonLefthand => self.thirdperson_lefthand = transform,
            ItemDisplayContext::FirstpersonRighthand => self.firstperson_righthand = transform,
            ItemDisplayContext::FirstpersonLefthand => self.firstperson_lefthand = transform,
            ItemDisplayContext::Head => self.head = transform,
            ItemDisplayContext::Gui => self.gui = transform,
            ItemDisplayContext::Ground => self.ground = transform,
            ItemDisplayContext::Fixed => self.fixed = transform,
            ItemDisplayContext::OnShelf => self.on_shelf = transform,
        }
    }
}
