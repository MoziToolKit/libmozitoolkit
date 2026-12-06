//! High-level typed BlockEntity representation decoupled from BlockState strings.

pub mod banner;
pub(crate) mod pot;
pub mod skull;

pub use banner::BannerPatternLayer;
pub use skull::{PlayerProfileData, SkullKind};

use serde::{Deserialize, Serialize};

use crate::static_entity::{FramedItemData, OrderedF32};

/// Canonical SSOT list of Minecraft BlockEntity type IDs supported by `mtk-model` / `mtk-save` /
/// `mtk-voxel`.
///
/// Advertised by `mtk-sync` clients during handshake (`Packet::Hello.supported_block_entities`)
/// so server-side mods (`yefira`) dynamically filter matching block entities and forward their
/// native NBT bytes without hardcoding per-mod serializers.
pub const SUPPORTED_BLOCK_ENTITY_IDS: &[&str] = &[
    "minecraft:decorated_pot",
    "minecraft:banner",
    "minecraft:skull",
    "minecraft:shelf",
    "yuushya:showblockentity",
];

#[inline]
fn default_banner_base_color() -> String {
    "white".to_string()
}

#[inline]
fn default_zero_vec3() -> [OrderedF32; 3] {
    [OrderedF32::new(0.0); 3]
}

#[inline]
fn default_unit_scale() -> [OrderedF32; 3] {
    [OrderedF32::new(1.0); 3]
}

/// One affine-transformed blockstate layer inside [`BlockEntityData::TransformedBlocks`].
///
/// The transform follows standard Minecraft `PoseStack` composition around the block center
/// `(0.5, 0.5, 0.5)` inside the host block's facing-rotated frame:
/// `T(+0.5) * S(scale) * T(-0.5) * T(translation) * T(+0.5) * Rz * Ry * Rx * T(-0.5)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TransformedBlockLayer {
    /// Canonical blockstate string of the displayed sub-block (e.g. `"yuushya:chair[facing=north]"`).
    pub block_state: String,
    /// Translation in block units (e.g. pixel offset `/ 16.0`), applied in the scaled local frame.
    #[serde(default = "default_zero_vec3")]
    pub translation: [OrderedF32; 3],
    /// Intrinsic Z -> Y -> X Euler rotation in degrees (`[rx, ry, rz]`) around `(0.5, 0.5, 0.5)`.
    #[serde(default = "default_zero_vec3")]
    pub rotation_zyx_deg: [OrderedF32; 3],
    /// Scale `[sx, sy, sz]` around `(0.5, 0.5, 0.5)`.
    #[serde(default = "default_unit_scale")]
    pub scale: [OrderedF32; 3],
}

impl TransformedBlockLayer {
    /// Constructs a transformed block layer from plain `f32` vectors.
    #[inline]
    pub fn new(
        block_state: impl Into<String>,
        translation: [f32; 3],
        rotation_zyx_deg: [f32; 3],
        scale: [f32; 3],
    ) -> Self {
        Self {
            block_state: block_state.into(),
            translation: translation.map(OrderedF32::new),
            rotation_zyx_deg: rotation_zyx_deg.map(OrderedF32::new),
            scale: scale.map(OrderedF32::new),
        }
    }

    #[inline]
    pub fn translation_f32(&self) -> [f32; 3] {
        self.translation.map(OrderedF32::as_f32)
    }

    #[inline]
    pub fn rotation_zyx_deg_f32(&self) -> [f32; 3] {
        self.rotation_zyx_deg.map(OrderedF32::as_f32)
    }

    #[inline]
    pub fn scale_f32(&self) -> [f32; 3] {
        self.scale.map(OrderedF32::as_f32)
    }
}

/// High-level typed BlockEntity representation decoupled from BlockState strings.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "id")]
pub enum BlockEntityData {
    /// Decorated Pot with up to 4 sherd patterns.
    #[serde(rename = "minecraft:decorated_pot", alias = "decorated_pot")]
    DecoratedPot {
        /// Sherd patterns on [back, left, right, front].
        /// `None` indicates default undecorated brick side.
        sherds: [Option<String>; 4],
    },
    /// Banner with base color and pattern layers.
    #[serde(rename = "minecraft:banner", alias = "banner")]
    Banner {
        #[serde(default = "default_banner_base_color")]
        base_color: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        patterns: Vec<BannerPatternLayer>,
    },
    /// Skull or Player Head with species, rotation, and optional profile.
    #[serde(rename = "minecraft:skull", alias = "skull")]
    Skull {
        kind: SkullKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        rotation: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        profile: Option<PlayerProfileData>,
    },
    /// Vanilla 1.21.9+ / 26.2 Shelf displaying up to 3 items.
    #[serde(rename = "minecraft:shelf", alias = "shelf")]
    Shelf {
        /// When `true`, items align flush with the bottom of the shelf recess (`align_items_to_bottom`).
        #[serde(default)]
        align_items_to_bottom: bool,
        /// The 3 display slots `[slot 0, slot 1, slot 2]` (`None` for empty slots).
        items: Box<[Option<FramedItemData>; 3]>,
    },
    /// Host-agnostic composite transformed-block container (e.g. Yuushya Modelling `showblockentity`).
    /// Each layer renders a regular blockstate model with an affine transform in the host block's
    /// facing-rotated local space.
    #[serde(rename = "transformed_blocks")]
    TransformedBlocks {
        /// Visible transformed sub-block layers in slot order.
        layers: Vec<TransformedBlockLayer>,
    },
    /// Generic or custom block entity with an explicit type ID and raw NBT payload.
    #[serde(rename = "generic")]
    Generic {
        custom_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        nbt_bytes: Vec<u8>,
    },
    /// Raw generic NBT payload for unsupported or custom block entities without parsed ID.
    #[serde(rename = "raw")]
    Raw { data: Vec<u8> },
}

impl BlockEntityData {
    /// Normalizes a Minecraft Pottery Sherd item ID or pattern name into a standard pattern key.
    #[inline]
    pub fn normalize_sherd_pattern(item_id: &str) -> Option<&'static str> {
        pot::normalize_sherd_pattern(item_id)
    }

    /// Resolves the static texture identifier for a specific sherd side without heap allocation.
    #[inline]
    pub fn sherd_texture_ref(pattern: Option<&str>) -> &'static str {
        pot::sherd_texture_ref(pattern)
    }

    /// Resolves the texture identifier for a specific sherd side.
    #[inline]
    pub fn sherd_texture(pattern: Option<&str>) -> String {
        pot::sherd_texture(pattern)
    }

    /// Constructs a canonical `DecoratedPot` data struct, normalizing each sherd into a clean pattern stem.
    pub fn new_decorated_pot(sherds: [Option<&str>; 4]) -> Self {
        Self::DecoratedPot {
            sherds: [
                sherds[0]
                    .and_then(Self::normalize_sherd_pattern)
                    .map(str::to_string),
                sherds[1]
                    .and_then(Self::normalize_sherd_pattern)
                    .map(str::to_string),
                sherds[2]
                    .and_then(Self::normalize_sherd_pattern)
                    .map(str::to_string),
                sherds[3]
                    .and_then(Self::normalize_sherd_pattern)
                    .map(str::to_string),
            ],
        }
    }

    /// Constructs a canonical `Banner` data struct.
    pub fn new_banner(
        base_color: impl Into<String>,
        patterns: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self::Banner {
            base_color: base_color.into(),
            patterns: patterns
                .into_iter()
                .map(|(p, c)| BannerPatternLayer::new(p, c))
                .collect(),
        }
    }

    /// Constructs a canonical `Skull` data struct.
    pub fn new_skull(
        kind: SkullKind,
        rotation: Option<u8>,
        profile: Option<PlayerProfileData>,
    ) -> Self {
        Self::Skull {
            kind,
            rotation,
            profile,
        }
    }

    /// Constructs a generic custom block entity with an explicit identifier.
    pub fn new_generic(custom_id: impl Into<String>, nbt_bytes: Vec<u8>) -> Self {
        Self::Generic {
            custom_id: custom_id.into(),
            nbt_bytes,
        }
    }

    /// Computes the canonical dynamic texture identifier for this block entity (if applicable).
    pub fn texture_identifier(&self) -> Option<String> {
        match self {
            Self::Banner {
                base_color,
                patterns,
            } => Some(banner::banner_texture_identifier(base_color, patterns)),
            Self::Skull { profile, kind, .. } => {
                if let Some(prof) = profile {
                    Some(prof.texture_identifier())
                } else {
                    Some(kind.default_texture_path().to_string())
                }
            }
            _ => None,
        }
    }

    /// Normalizes sherds of a decorated pot to canonical pattern stems, turning invalid or brick patterns into `None`.
    pub fn normalize_sherds(&mut self) {
        if let Self::DecoratedPot { sherds } = self {
            for sherd in sherds.iter_mut() {
                *sherd = sherd
                    .as_deref()
                    .and_then(Self::normalize_sherd_pattern)
                    .map(str::to_string);
            }
        }
    }

    /// Normalizes block-state-derived properties (Banner `base_color` and Skull `kind`)
    /// from the host block's canonical blockstate string.
    pub fn normalize_for_block_state(&mut self, state_str: &str) {
        match self {
            Self::Banner { base_color, .. } => {
                if let Some(resolved_color) = banner::extract_banner_color_from_state(state_str) {
                    *base_color = resolved_color.to_string();
                }
            }
            Self::Skull { kind, profile, .. } => {
                if profile.is_none() {
                    if let Some(resolved_kind) = SkullKind::from_block_name(state_str) {
                        *kind = resolved_kind;
                    }
                }
            }
            _ => {}
        }
    }

    /// Serializes to a clean, canonical Visual NBT JSON string suitable for point clouds,
    /// `.mtkscene` files, and persistent state storage.
    pub fn to_visual_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Deserializes from a Visual NBT JSON string and normalizes sherds into canonical representation.
    pub fn from_visual_json(json_str: &str) -> Option<Self> {
        let mut data: Self = serde_json::from_str(json_str).ok()?;
        data.normalize_sherds();
        Some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_canonical_visual_nbt_json_roundtrip() {
        let pot = BlockEntityData::new_decorated_pot([
            Some("minecraft:angler_pottery_sherd"),
            Some("brick"),
            Some("miner_pottery_pattern"),
            Some("blade"),
        ]);

        let json = pot.to_visual_json();
        assert!(json.contains("\"minecraft:decorated_pot\""));
        assert!(json.contains("\"angler\""));
        assert!(json.contains("\"miner\""));
        assert!(json.contains("\"blade\""));
        assert!(!json.contains("brick"));

        let parsed = BlockEntityData::from_visual_json(&json).expect("Must parse visual json");
        assert_eq!(pot, parsed);
    }

    #[test]
    fn test_banner_and_skull_roundtrip() {
        let banner =
            BlockEntityData::new_banner("white", vec![("stripe_top", "blue"), ("flower", "red")]);
        let b_json = banner.to_visual_json();
        assert!(b_json.contains("\"minecraft:banner\""));
        assert!(b_json.contains("\"stripe_top\""));
        let b_parsed = BlockEntityData::from_visual_json(&b_json).unwrap();
        assert_eq!(banner, b_parsed);

        let skull = BlockEntityData::new_skull(
            SkullKind::Player,
            Some(4),
            Some(PlayerProfileData::new(
                Some("Steve".to_string()),
                None,
                Some("http://textures.minecraft.net/texture/abc123def".to_string()),
                None,
            )),
        );
        let s_json = skull.to_visual_json();
        assert!(s_json.contains("\"minecraft:skull\""));
        assert!(s_json.contains("\"player\""));
        assert!(s_json.contains("\"Steve\""));
        let s_parsed = BlockEntityData::from_visual_json(&s_json).unwrap();
        assert_eq!(skull, s_parsed);
    }

    #[test]
    fn test_plain_banner_json() {
        let json = r#"{"id":"minecraft:banner","base_color":"red"}"#;
        let parsed = BlockEntityData::from_visual_json(json);
        assert!(
            parsed.is_some(),
            "Must parse plain banner without patterns field"
        );
    }

    #[test]
    fn test_block_entities_roundtrip() {
        // 1. Generic Custom
        let generic = BlockEntityData::new_generic("custom:copper_statue", vec![1, 2, 3, 4]);
        let g_json = generic.to_visual_json();
        assert!(g_json.contains("\"generic\""));
        assert!(g_json.contains("\"custom:copper_statue\""));
        let g_parsed = BlockEntityData::from_visual_json(&g_json).expect("Parse generic");
        assert_eq!(generic, g_parsed);
    }

    #[test]
    fn test_decorated_pot_normalization_alignment() {
        // Deserializing unnormalized sherd names or empty/brick strings normalizes to canonical stems and null
        let raw_json = r#"{"id":"minecraft:decorated_pot","sherds":["minecraft:angler_pottery_sherd","","minecraft:brick","archer_pottery_pattern"]}"#;
        let pot = BlockEntityData::from_visual_json(raw_json).expect("Must parse");
        assert_eq!(
            pot,
            BlockEntityData::DecoratedPot {
                sherds: [
                    Some("angler".to_string()),
                    None,
                    None,
                    Some("archer".to_string()),
                ],
            }
        );

        let canonical_json = pot.to_visual_json();
        assert_eq!(
            canonical_json,
            r#"{"id":"minecraft:decorated_pot","sherds":["angler",null,null,"archer"]}"#
        );
    }

    #[test]
    fn test_entity_category_decoupling() {
        let pot = BlockEntityData::new_decorated_pot([Some("angler"), None, None, None]);
        assert_eq!(pot.texture_identifier(), None);

        let banner = BlockEntityData::new_banner("red", Vec::<(&str, &str)>::new());
        assert!(banner.texture_identifier().is_some());

        let skull = BlockEntityData::new_skull(SkullKind::Skeleton, None, None);
        assert!(skull.texture_identifier().is_some());
    }

    #[test]
    fn test_transformed_blocks_roundtrip() {
        let be = BlockEntityData::TransformedBlocks {
            layers: vec![TransformedBlockLayer::new(
                "minecraft:oak_planks",
                [0.25, -0.5, 0.125],
                [15.0, 45.0, 90.0],
                [0.5, 1.0, 0.5],
            )],
        };
        let json = be.to_visual_json();
        assert!(json.contains("\"transformed_blocks\""));
        assert!(json.contains("\"minecraft:oak_planks\""));
        let parsed =
            BlockEntityData::from_visual_json(&json).expect("Must parse transformed_blocks");
        assert_eq!(be, parsed);
    }

    #[test]
    fn test_normalize_for_block_state_banner_and_skull() {
        let mut banner = BlockEntityData::new_banner("white", Vec::<(&str, &str)>::new());
        banner.normalize_for_block_state("minecraft:light_blue_wall_banner[facing=south]");
        assert_eq!(
            banner,
            BlockEntityData::new_banner("light_blue", Vec::<(&str, &str)>::new())
        );

        let mut skull = BlockEntityData::new_skull(SkullKind::Skeleton, Some(4), None);
        skull.normalize_for_block_state("minecraft:creeper_wall_head[facing=north]");
        assert_eq!(
            skull,
            BlockEntityData::new_skull(SkullKind::Creeper, Some(4), None)
        );
    }
}
