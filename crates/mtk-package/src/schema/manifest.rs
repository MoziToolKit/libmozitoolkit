//! The manifest chunk, shared by every package profile.
//!
//! `.mtkcache` and `.mtkscene` are the same container and now carry the same manifest shape: one
//! struct that both writers fill in, with the fields a profile does not use left at their defaults.
//! Readers validate `format_version` against their own profile constant, which is why the version
//! numbers stay profile-specific even though the layout is shared.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Payload revision of an asset-cache package.
///
/// Bump whenever the baked payloads change meaning (geometry, atlas layout, manifest layout): old
/// packages are rejected rather than served.
/// v24: tiered atlas routing promotes oversized/HD static sprites into dedicated non-POT
///      zero-padding standalone chunks (proportionally downscaled only above the 8192px GPU
///      ceiling) and isolates plain vs PBR chunks on multi-chunk sheets.
/// v23: `AtlasSpriteLocation` records pixel-accurate `alpha_mode` (`opaque` / `cutout` /
///      `translucent`) so GPU renderers (Web/wgpu) and LOD palettes route static & animated
///      translucent blocks (`ice`, `brittle_ice`, stained glass, water, portals) accurately.
/// v22: baked block and item models preserve lossless Minecraft geometry (including zero-thickness
///      opposing back faces and internal contact faces); DCC coplanar deduplication is now applied
///      at meshing time via `MesherConfig::deduplicate_coplanar_faces` so hardware backface-culled
///      renderers (Web/wgpu) and DCC hosts (Blender) consume the same cache without artifacts.
/// v21: `PackageManifest` records `base_world_version` from the base pack's `version.json`
///      so `mtk-save` DataFixer upgrades stop at the active base pack's DataVersion (e.g. keeping
///      `minecraft:chain` for 1.21.1 bases instead of upgrading to 1.21.9+ `minecraft:iron_chain`).
/// v18: adds schema-less zstd JSON chunks for `models/extra_meta` (inherited unknown/mod model
///      fields), `items/definitions` (1.21.4+ `assets/<ns>/items/*.json`), and
///      `entities/painting_variants` (`data/<ns>/painting_variant/*.json`).
/// v17: `BiomeResolver` registers tinted variant textures via blockstate ownership & parent chains.
/// v16: `uniqueFrames` animated strips (no duplicate ping-pong frames), MaxRects atlas packing,
///      per-category atlas isolation, and non-block catch-all directory filtering in `blocks.json`.
/// v15: `BakedObjFace` stores pre-mapped Atlas UVs, chunk/texture IDs, and declarative OBJ/composite models.
/// v14: CTM rules gained `inner_seams`/`biomes_negated` and the method enum lost its per-variant
///      `inner_seams` field (invalid rules are dropped, so rule sets can shrink).
/// v13: animated atlas strips follow `.mcmeta`'s `frames` list (reordered / repeated), so the
///      played strip is no longer the file order and `animation.frames` is no longer exported.
/// v12: every atlas sprite is padded (replicated edges) so bilinear/mip taps cannot read a
///      neighbour sprite; sprite rects and UVs are unchanged.
/// v11: unified manifest (scene fields are present but defaulted).
/// v10: chest up/down faces carry the corrected v orientation; copper/ender sheet selection.
pub const ASSET_CACHE_FORMAT_VERSION: u32 = 24;

/// Minimum payload revision of a scene interchange package accepted for read-only import.
///
/// Starting from the Public Beta baseline (`v11`), `.mtkscene` files in
/// `MIN_SUPPORTED_SCENE_FORMAT_VERSION..=SCENE_PACKAGE_FORMAT_VERSION` remain readable even as
/// `SCENE_PACKAGE_FORMAT_VERSION` advances. Writers always emit `SCENE_PACKAGE_FORMAT_VERSION`.
pub const MIN_SUPPORTED_SCENE_FORMAT_VERSION: u32 = 11;

/// Payload revision of a scene interchange package.
///
/// v11: bundles tree-shaken `entities/painting_variants`, crops 128×128 dynamic filled-map sprites
///      (`0xFFE0..=0xFFEF`) into the mini-atlas via the unified dynamic slot layout, and collects
///      `TransformedBlocks` builtin block-entity layer textures and `unculled_faces`.
/// v10: unified `entity_palette` static entity and item display support.
/// v9: `uniqueFrames` animated strips and MaxRects mini-atlas packing matching asset-cache v16.
/// v8: `SparseVoxelColumns` widens `state_indices` and `biome_indices` from `u16` to `u32`
///     (supports >65,536 distinct blockstates such as modded debug worlds).
/// v7: `BakedObjFace` payload matches asset-cache v15 (declarative OBJ & composite model support).
/// v6: CTM rule payload matches asset-cache v14 (per-rule `inner_seams`, `biomes_negated`).
/// v5: animated strips follow `.mcmeta`'s `frames` list, matching asset-cache v13.
/// v4: every atlas sprite is padded (replicated edges), matching asset-cache v12.
/// v3: unified manifest; the continuous visual entity payload is gone.
/// v2: removed the continuous visual entity payload.
pub const SCENE_PACKAGE_FORMAT_VERSION: u32 = 11;

/// Capability flags a package may advertise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SceneCapabilities {
    /// Whether custom colormaps (grass, foliage, dry_foliage) are bundled.
    #[serde(default)]
    pub has_colormaps: bool,
    /// Whether connected textures (CTM) rule definitions are bundled.
    #[serde(default)]
    pub has_ctm: bool,
    /// Whether canonical PBR textures (_orm, _aux) are bundled.
    #[serde(default)]
    pub has_pbr: bool,
    /// Whether dynamic entity slots or textures (skins, banners) are bundled.
    #[serde(default)]
    pub has_dynamic_entities: bool,
}

/// Manifest of a package, whatever its profile.
///
/// Every field beyond the identity triple is defaulted, so an asset cache writes the counts it
/// knows and a scene package writes its voxel description without either one inventing values for
/// the other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PackageManifest {
    /// Payload revision for the package's profile (see the two constants above).
    pub format_version: u32,
    /// Fingerprint of the resource-pack stack the package was built from.
    #[serde(default)]
    pub fingerprint: String,
    /// Generator identifier (e.g. "MoziToolKit 2.1.0 / libmozitoolkit").
    #[serde(default)]
    pub generator: String,
    /// Unix epoch seconds when the package was written.
    #[serde(default)]
    pub created_at_epoch_secs: u64,

    // ---- asset-cache counts ----
    /// Number of resource packs in the stack.
    #[serde(default)]
    pub pack_count: usize,
    /// Number of atlas chunk images.
    #[serde(default)]
    pub atlas_chunks: usize,
    /// Number of baked models.
    #[serde(default)]
    pub baked_models: usize,
    /// Authoritative `world_version` (DataVersion) from the base Vanilla pack's `version.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_world_version: Option<u32>,

    // ---- scene description ----
    /// Spatial bounding box `[min_x, min_y, min_z, size_x, size_y, size_z]`.
    #[serde(default)]
    pub bounds: [i32; 6],
    /// Total count of non-air sparse voxels.
    #[serde(default)]
    pub voxel_count: usize,
    /// Number of distinct blockstates in the palette.
    #[serde(default)]
    pub unique_states_count: usize,
    /// Number of distinct biomes in the palette.
    #[serde(default)]
    pub unique_biomes_count: usize,
    /// Number of block entities in the sparse voxel palette.
    #[serde(default)]
    pub unique_entities_count: usize,
    /// Resolution of the accompanying mini-atlas `[width, height]`, `[0, 0]` when absent.
    #[serde(default)]
    pub atlas_resolution: [u32; 2],
    /// Whether dedicated animated atlas chunks (fluid/fire) are bundled.
    #[serde(default)]
    pub has_animated_atlas: bool,
    /// Active feature and asset capabilities.
    #[serde(default)]
    pub capabilities: super::SceneCapabilities,
    /// Optional locked world-space origin anchor `[x, y, z]` in Minecraft coordinates.
    /// When `None` (including older v11 packages), importers default to bounds bottom-center.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_anchor: Option<[f32; 3]>,
    /// Custom key-value properties (title, author, tags, ...).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    #[serde(serialize_with = "mtk_core::serialize_sorted_map")]
    pub extra_props: HashMap<String, String>,
}

fn now_secs() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

fn generator_id() -> String {
    format!("libmozitoolkit {}", env!("CARGO_PKG_VERSION"))
}

impl PackageManifest {
    /// Empty manifest at the asset-cache revision.
    pub fn new_cache(fingerprint: String, pack_count: usize) -> Self {
        Self {
            format_version: ASSET_CACHE_FORMAT_VERSION,
            fingerprint,
            generator: generator_id(),
            created_at_epoch_secs: now_secs(),
            pack_count,
            ..Default::default()
        }
    }

    /// Empty manifest at the scene revision.
    pub fn new_scene(bounds: [i32; 6], voxel_count: usize) -> Self {
        Self {
            format_version: SCENE_PACKAGE_FORMAT_VERSION,
            generator: generator_id(),
            created_at_epoch_secs: now_secs(),
            bounds,
            voxel_count,
            ..Default::default()
        }
    }

    /// Reads the manifest chunk of a package file without loading anything else.
    pub fn read_from_package(path: &std::path::Path) -> Option<Self> {
        let reader = crate::container::MtkPackageReader::open_file(path).ok()?;
        reader.read_chunk_json("manifest").ok()
    }

    /// Whether this manifest describes the asset cache `fingerprint` at the current revision.
    pub fn is_valid_cache_for(&self, fingerprint: &str) -> bool {
        self.format_version == ASSET_CACHE_FORMAT_VERSION && self.fingerprint == fingerprint
    }

    /// Whether this manifest is a scene package within the supported read-only compatibility range.
    pub fn is_valid_scene(&self) -> bool {
        (MIN_SUPPORTED_SCENE_FORMAT_VERSION..=SCENE_PACKAGE_FORMAT_VERSION)
            .contains(&self.format_version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_profile_specific() {
        assert_ne!(ASSET_CACHE_FORMAT_VERSION, SCENE_PACKAGE_FORMAT_VERSION);
    }

    #[test]
    fn a_cache_manifest_is_not_a_scene_manifest() {
        let cache = PackageManifest::new_cache("mtk_fp_0011223344556677".to_string(), 2);
        assert!(cache.is_valid_cache_for("mtk_fp_0011223344556677"));
        assert!(!cache.is_valid_cache_for("mtk_fp_other"));
        assert!(!cache.is_valid_scene());

        let scene = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
        assert_eq!(scene.format_version, SCENE_PACKAGE_FORMAT_VERSION);
        assert!(scene.is_valid_scene());
        assert!(!scene.is_valid_cache_for("mtk_fp_0011223344556677"));
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn scene_version_range_accepts_min_to_current_and_rejects_outside() {
        assert!(MIN_SUPPORTED_SCENE_FORMAT_VERSION <= SCENE_PACKAGE_FORMAT_VERSION);

        let mut scene = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 1);
        scene.format_version = MIN_SUPPORTED_SCENE_FORMAT_VERSION;
        assert!(scene.is_valid_scene());

        scene.format_version = SCENE_PACKAGE_FORMAT_VERSION;
        assert!(scene.is_valid_scene());

        scene.format_version = MIN_SUPPORTED_SCENE_FORMAT_VERSION.saturating_sub(1);
        assert!(!scene.is_valid_scene());

        scene.format_version = SCENE_PACKAGE_FORMAT_VERSION + 1;
        assert!(!scene.is_valid_scene());
    }

    #[test]
    fn manifest_round_trips_through_json() {
        let mut manifest = PackageManifest::new_scene([1, 2, 3, 4, 5, 6], 42);
        manifest.capabilities.has_ctm = true;
        manifest.origin_anchor = Some([12.5, 64.0, -8.25]);
        manifest
            .extra_props
            .insert("title".to_string(), "scene".to_string());

        let json = serde_json::to_string(&manifest).expect("serializes");
        let parsed: PackageManifest = serde_json::from_str(&json).expect("parses");
        assert_eq!(parsed, manifest);
        assert_eq!(parsed.origin_anchor, Some([12.5, 64.0, -8.25]));

        // Legacy v11 JSON without `origin_anchor` deserializes cleanly as `None`.
        let legacy_json = json.replace(r#","origin_anchor":[12.5,64.0,-8.25]"#, "");
        let parsed_legacy: PackageManifest = serde_json::from_str(&legacy_json).expect("parses");
        assert_eq!(parsed_legacy.origin_anchor, None);
    }
}
