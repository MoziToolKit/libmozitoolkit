//! Canonical data model for static world entities (paintings, item frames)
//! that participate in the unified voxel storage and meshing pipeline.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use mtk_core::Direction;
use serde::{Deserialize, Serialize};

use crate::block_entity::BlockEntityData;
use crate::builtin::BuiltinModelRegistry;

/// Canonical SSOT list of Minecraft entity type IDs supported by `mtk-model` / `mtk-voxel`.
///
/// Advertised by `mtk-sync` clients during handshake (`Packet::Hello`) so server-side mods
/// (`yefira`) dynamically filter and stream matching entities without hardcoding entity lists.
pub const SUPPORTED_STATIC_ENTITY_IDS: &[&str] = &[
    "minecraft:painting",
    "minecraft:item_frame",
    "minecraft:glow_item_frame",
];

/// Canonical world-space static entity (e.g. hanging painting or item frame).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StaticEntityData {
    /// Optional stable entity UUID (populated during Live Sync for incremental upsert/removal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_uuid: Option<String>,
    /// World-space floating-point position `[x, y, z]`.
    pub pos: [f32; 3],
    /// Attached integer block coordinate `[x, y, z]` (`block_pos` / `TileX,Y,Z`).
    pub block_pos: [i32; 3],
    /// Facing direction the entity points toward.
    pub facing: Direction,
    /// Entity-specific visual payload.
    pub kind: StaticEntityKind,
}

/// Visual payload for supported static entities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum StaticEntityKind {
    /// Vanilla `minecraft:painting`.
    #[serde(rename = "minecraft:painting")]
    Painting {
        /// Canonical painting variant identifier (e.g. `"minecraft:kebab"`).
        variant: String,
    },
    /// Vanilla `minecraft:item_frame` or `minecraft:glow_item_frame`.
    #[serde(rename = "minecraft:item_frame")]
    ItemFrame {
        /// `true` for `minecraft:glow_item_frame`.
        #[serde(default)]
        glowing: bool,
        /// `true` when the wooden backing frame is hidden (`Invisible: 1b`).
        #[serde(default)]
        invisible: bool,
        /// `true` when fixed (`Fixed: 1b`).
        #[serde(default)]
        fixed: bool,
        /// Item rotation in 45° clockwise steps (`0..=7`).
        #[serde(default)]
        item_rotation: u8,
        /// Optional item displayed inside the frame.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<FramedItemData>,
    },
}

/// `f32` wrapper that implements `Eq` and `Hash` (normalizing `-0.0` to `+0.0` and NaN to a
/// canonical payload) while serializing transparently as a standard JSON/binary `f32`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OrderedF32(f32);

impl OrderedF32 {
    #[inline]
    pub fn new(value: f32) -> Self {
        Self(if value == 0.0 { 0.0 } else { value })
    }

    #[inline]
    pub fn as_f32(self) -> f32 {
        self.0
    }

    #[inline]
    fn canonical_bits(self) -> u32 {
        if self.0.is_nan() {
            0x7fc0_0000
        } else if self.0 == 0.0 {
            0
        } else {
            self.0.to_bits()
        }
    }
}

impl PartialEq for OrderedF32 {
    fn eq(&self, other: &Self) -> bool {
        self.canonical_bits() == other.canonical_bits()
    }
}

impl Eq for OrderedF32 {}

impl Hash for OrderedF32 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.canonical_bits().hash(state);
    }
}

/// 1.21.4+ `minecraft:custom_model_data` payload (also populated from legacy `tag.CustomModelData`
/// integer into `floats[0]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct CustomModelData {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floats: Vec<OrderedF32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strings: Vec<String>,
}

impl CustomModelData {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.floats.is_empty() && self.flags.is_empty() && self.strings.is_empty()
    }
}

/// Visual representation of an item stack displayed inside a static entity or shelf.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct FramedItemData {
    /// Canonical item ID (e.g. `"minecraft:diamond_sword"`, `"minecraft:grass_block"`).
    pub item_id: String,
    /// Optional 1.21.2+ `minecraft:item_model` component override (e.g. `"mymod:magic_wand"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_model: Option<String>,
    /// Optional block-state properties attached to a block item
    /// (`minecraft:block_state` component in 1.20.5+ or legacy `tag.BlockStateTag`),
    /// e.g. `{"copper_golem_pose": "star"}` or `{"honey_level": "5"}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub block_state_properties: BTreeMap<String, String>,
    /// Optional armor trim material identifier (`components["minecraft:trim"].material`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_material: Option<String>,
    /// Optional `minecraft:custom_model_data` component (or legacy `tag.CustomModelData`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_model_data: Option<CustomModelData>,
    /// Canonical component IDs explicitly present on the item stack (for `minecraft:has_component`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub present_components: BTreeSet<String>,
    /// Optional block-entity visual payload attached to the item (player head profile, banner patterns, decorated pot sherds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_entity: Option<BlockEntityData>,
    /// Optional explicit RGB dye/potion color (`0x00RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dyed_color: Option<u32>,
    /// Optional filled map ID (`minecraft:map_id` / `tag.map`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_id: Option<i32>,
}

impl FramedItemData {
    /// Returns the canonical baked item-model lookup key (`"<ns>:item/<path>"`) for this item,
    /// honoring an explicit 1.21.2+ `minecraft:item_model` override when present.
    #[inline]
    pub fn item_model_key(&self) -> String {
        let raw = self.item_model.as_deref().unwrap_or(&self.item_id);
        let (ns, path) = raw.split_once(':').unwrap_or(("minecraft", raw));
        if path.starts_with("item/") || path.starts_with("block/") {
            format!("{ns}:{path}")
        } else {
            format!("{ns}:item/{path}")
        }
    }

    /// Returns the canonical blockstate string representing this item when displayed as a
    /// stateful block or block-entity (combining vanilla item display orientation with any
    /// explicit `block_state_properties`).
    #[inline]
    pub fn display_block_state(&self) -> String {
        BuiltinModelRegistry::canonical_item_display_state(
            &self.item_id,
            &self.block_state_properties,
        )
    }
}

impl StaticEntityData {
    /// Returns the canonical painting front-face texture key (`"<ns>:painting/<path>"`) for a
    /// painting variant or `asset_id`.
    #[inline]
    pub fn painting_texture_key(asset_or_variant: &str) -> String {
        let (ns, path) = asset_or_variant
            .split_once(':')
            .unwrap_or(("minecraft", asset_or_variant));
        if path.starts_with("painting/") {
            format!("{ns}:{path}")
        } else {
            format!("{ns}:painting/{path}")
        }
    }

    /// Returns any embedded `BlockEntityData` carried by this static entity (e.g. a player skull or banner inside an item frame).
    pub fn embedded_block_entity(&self) -> Option<&BlockEntityData> {
        match &self.kind {
            StaticEntityKind::ItemFrame {
                item: Some(framed), ..
            } => framed.block_entity.as_ref(),
            _ => None,
        }
    }

    /// Canonical identifier string used as the point state in `VoxelPointCloud` / `SparseVoxelPayload`.
    #[inline]
    pub fn state_id(&self) -> &'static str {
        match &self.kind {
            StaticEntityKind::Painting { .. } => "minecraft:painting",
            StaticEntityKind::ItemFrame { glowing: true, .. } => "minecraft:glow_item_frame",
            StaticEntityKind::ItemFrame { glowing: false, .. } => "minecraft:item_frame",
        }
    }

    /// World-space floating-point center position of this static entity (used as the point-cloud vertex).
    #[inline]
    pub fn visual_center(&self) -> [f32; 3] {
        self.pos
    }

    /// Serializes this static entity into canonical visual JSON for `entity_palette` storage.
    pub fn to_visual_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Deserializes a `StaticEntityData` from an `entity_palette` visual JSON string.
    ///
    /// Returns `None` for `BlockEntityData` JSON entries (which use `{"id": ...}` rather than `{"kind": ...}`).
    pub fn from_visual_json(json: &str) -> Option<Self> {
        serde_json::from_str::<Self>(json).ok()
    }
}
