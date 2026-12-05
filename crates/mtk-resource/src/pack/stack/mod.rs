pub mod collector;
mod fingerprint;
pub mod sprite;

pub use sprite::{DiscoveredSprite, PalettedPermutationSpec, PbrCompanions, UnstitchRegionSpec};

use crate::atlas::AtlasDefinition;
use crate::error::ResourceError;
use crate::identifier::{ResourceFilterSection, ResourceLocation};
use crate::pack::mcmeta::{
    PackCompatibility, PackFormat, PackFormatRange, VanillaVersionInfo,
    DEFAULT_CLIENT_RESOURCE_FORMAT,
};
use crate::pack::source::ResourcePack;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Per-pack version compatibility entry evaluated against the stack's base Vanilla pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackCompatibilityReport {
    pub pack_name: String,
    pub pack_index: usize,
    pub is_base_pack: bool,
    pub declared_range: Option<PackFormatRange>,
    pub target_format: PackFormat,
    pub compatibility: PackCompatibility,
}

/// Ordered hierarchy of resource packs evaluated from top (highest priority) to bottom (vanilla fallback).
pub struct ResourcePackStack {
    packs: Vec<Box<dyn ResourcePack>>,
    target_format: PackFormat,
}

impl Default for ResourcePackStack {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourcePackStack {
    pub fn new() -> Self {
        Self {
            packs: Vec::new(),
            target_format: DEFAULT_CLIENT_RESOURCE_FORMAT,
        }
    }

    /// Push a resource pack to the top of the stack (highest priority).
    pub fn push_pack(&mut self, pack: Box<dyn ResourcePack>) {
        self.packs.insert(0, pack);
        self.sync_target_format();
    }

    /// Append a resource pack to the bottom of the stack (lowest priority fallback anchor).
    pub fn append_pack(&mut self, pack: Box<dyn ResourcePack>) {
        self.packs.push(pack);
        self.sync_target_format();
    }

    /// Resolves the authoritative target resource format from the lowest-priority pack providing
    /// `version.json` (the Vanilla client base pack) and propagates it to every pack's overlays.
    fn sync_target_format(&mut self) {
        let resolved = self
            .packs
            .iter()
            .rev()
            .find_map(|pack| pack.vanilla_version().map(|v| v.resource_pack_format))
            .unwrap_or(DEFAULT_CLIENT_RESOURCE_FORMAT);
        self.target_format = resolved;
        for pack in &mut self.packs {
            pack.set_target_format(resolved);
        }
    }

    /// Authoritative Vanilla version info from the base pack's `version.json`, if present.
    pub fn base_vanilla_version(&self) -> Option<&VanillaVersionInfo> {
        self.packs
            .iter()
            .rev()
            .find_map(|pack| pack.vanilla_version())
    }

    /// Active target client resource format used for overlay selection and compatibility checks.
    pub fn target_pack_format(&self) -> PackFormat {
        self.target_format
    }

    /// Checks every pack in the stack against the base pack's resource format.
    pub fn check_compatibility(&self) -> Vec<PackCompatibilityReport> {
        let target = self.target_format;
        let base_idx = self
            .packs
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, pack)| pack.vanilla_version().map(|_| idx));

        self.packs
            .iter()
            .enumerate()
            .map(|(idx, pack)| {
                let is_base_pack = base_idx == Some(idx);
                let declared_range = pack
                    .pack_meta()
                    .and_then(|meta| meta.declared_format_range());
                let compatibility = if is_base_pack {
                    PackCompatibility::Compatible
                } else {
                    PackCompatibility::for_version(declared_range, target)
                };
                PackCompatibilityReport {
                    pack_name: pack.name().to_string(),
                    pack_index: idx,
                    is_base_pack,
                    declared_range,
                    target_format: target,
                    compatibility,
                }
            })
            .collect()
    }

    /// Number of packs in the stack.
    pub fn len(&self) -> usize {
        self.packs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.packs.is_empty()
    }

    /// Returns true if the stack contains at least one pack providing vanilla minecraft client assets
    /// (e.g. `assets/minecraft/textures/` or `assets/minecraft/blockstates/` or `assets/minecraft/models/`).
    pub fn has_vanilla_client_base(&self) -> bool {
        self.list_asset_files("assets/minecraft/")
            .iter()
            .any(|file| {
                file.starts_with("assets/minecraft/textures/")
                    || file.starts_with("assets/minecraft/blockstates/")
                    || file.starts_with("assets/minecraft/models/")
            })
    }

    /// Returns the slice of active resource packs in priority order.
    pub fn packs(&self) -> &[Box<dyn ResourcePack>] {
        &self.packs
    }

    /// Open a file by its explicit asset path, returning the first match from top to bottom.
    ///
    /// A pack that holds the file but cannot read it aborts the lookup: continuing would serve a
    /// lower-priority pack's bytes and hide the failure from the user.
    ///
    /// `pack.mcmeta`'s `filter.block` stops the lookup the way
    /// `FallbackResourceManager.getResource` does: the pack's own resource wins, then its filter
    /// hides the path from every lower pack.
    pub fn open_asset_raw(&self, asset_path: &str) -> Result<Option<Vec<u8>>, ResourceError> {
        Ok(self.open_asset_with_pack_index(asset_path)?.map(|(_, b)| b))
    }

    /// Open a file by its explicit asset path, returning both the winning pack index and bytes.
    pub fn open_asset_with_pack_index(
        &self,
        asset_path: &str,
    ) -> Result<Option<(usize, Vec<u8>)>, ResourceError> {
        self.open_asset_from_index(asset_path, 0)
    }

    /// Open a file by its explicit asset path starting at `start_idx` (for falling back to
    /// lower-priority packs when a higher-priority pack's asset is malformed or incompatible).
    pub fn open_asset_from_index(
        &self,
        asset_path: &str,
        start_idx: usize,
    ) -> Result<Option<(usize, Vec<u8>)>, ResourceError> {
        for (offset, pack) in self.packs.iter().skip(start_idx).enumerate() {
            let idx = start_idx + offset;
            if let Some(bytes) = pack.open(asset_path)? {
                return Ok(Some((idx, bytes)));
            }
            if let Some(filter) = pack.filter() {
                if is_filtered_asset_path(filter, asset_path) {
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }

    /// Open an asset directly from the specified pack index (for same-pack `.mcmeta` lookup).
    pub(crate) fn open_pack_asset_raw(
        &self,
        pack_idx: usize,
        asset_path: &str,
    ) -> Result<Option<Vec<u8>>, ResourceError> {
        let Some(pack) = self.packs.get(pack_idx) else {
            return Ok(None);
        };
        pack.open(asset_path)
    }

    /// Returns the name of the highest-priority pack providing `asset_path`, respecting `pack.filter()`.
    pub fn find_asset_pack_name(&self, asset_path: &str) -> Option<String> {
        for pack in &self.packs {
            if matches!(pack.open(asset_path), Ok(Some(_))) {
                return Some(pack.name().to_string());
            }
            if let Some(filter) = pack.filter() {
                if is_filtered_asset_path(filter, asset_path) {
                    return None;
                }
            }
        }
        None
    }

    /// List asset paths under `prefix`, with every pack's `filter.block` applied.
    ///
    /// Mirrors `FallbackResourceManager.listResources`: packs are visited lowest priority first, a
    /// pack's filter prunes what the packs below it contributed, and then its own entries are
    /// added. The result is sorted and de-duplicated.
    pub fn list_asset_files(&self, prefix: &str) -> Vec<String> {
        let mut accumulated: BTreeMap<String, ()> = BTreeMap::new();
        for pack in self.packs.iter().rev() {
            if let Some(filter) = pack.filter() {
                if filter.is_active() {
                    accumulated.retain(|path, _| !is_filtered_asset_path(filter, path));
                }
            }
            for path in pack.list_files(prefix) {
                accumulated.insert(path, ());
            }
        }
        accumulated.into_keys().collect()
    }

    /// Open a specific categorized asset (e.g. category `"textures"`, ext `"png"`).
    pub fn open_texture_raw(
        &self,
        location: &ResourceLocation,
    ) -> Result<Option<Vec<u8>>, ResourceError> {
        let path = location.to_asset_path("textures", "png");
        self.open_asset_raw(&path)
    }

    /// List all unique blockstate resource locations discovered across all active packs in the stack.
    pub fn list_all_blockstate_locations(&self) -> Vec<ResourceLocation> {
        let mut seen = HashSet::new();
        let mut results = Vec::new();

        for file in self.list_asset_files("assets/") {
            if !file.ends_with(".json") {
                continue;
            }
            if let Some(loc) = ResourceLocation::from_asset_path(&file, "blockstates", "json") {
                if seen.insert(loc.clone()) {
                    results.push(loc);
                }
            }
        }

        results
    }

    /// List all unique atlas resource locations discovered across all active packs in the stack.
    pub fn list_all_atlas_locations(&self) -> Vec<ResourceLocation> {
        let mut seen = HashSet::new();
        let mut results = Vec::new();

        for file in self.list_asset_files("assets/") {
            if !file.ends_with(".json") {
                continue;
            }
            if let Some(loc) = ResourceLocation::from_asset_path(&file, "atlases", "json") {
                if seen.insert(loc.clone()) {
                    results.push(loc);
                }
            }
        }

        results
    }

    /// Read and merge `assets/<namespace>/atlases/<name>.json` from every pack in the stack.
    ///
    /// Minecraft's `SpriteSourceList.load` iterates `resourceManager.getResourceStack(id)` and
    /// appends each file's `sources`, so the lists are concatenated from the lowest priority pack
    /// to the highest. A pack may therefore add sprites without repeating the vanilla list, and a
    /// higher pack's `filter` can remove what a lower pack contributed.
    ///
    /// A pack that ships an unparseable definition is reported instead of being dropped: silently
    /// skipping it would render the pack's additions as missing textures with no hint why.
    pub fn load_atlas_definition(
        &self,
        location: &ResourceLocation,
    ) -> Result<AtlasDefinition, ResourceError> {
        let path = location.to_asset_path("atlases", "json");

        let mut merged: Option<AtlasDefinition> = None;
        // `packs()` is highest priority first; Minecraft appends from lowest to highest.
        for pack in self.packs.iter().rev() {
            let Some(bytes) = pack.open(&path)? else {
                continue;
            };
            let json_str = std::str::from_utf8(&bytes).map_err(|e| {
                ResourceError::AtlasConfig(format!(
                    "Invalid UTF-8 in atlas JSON '{}' from pack '{}': {}",
                    path,
                    pack.name(),
                    e
                ))
            })?;
            let definition = AtlasDefinition::parse_json(json_str).map_err(|e| {
                ResourceError::AtlasConfig(format!(
                    "Invalid atlas JSON '{}' from pack '{}': {}",
                    path,
                    pack.name(),
                    e
                ))
            })?;

            match merged.as_mut() {
                Some(accumulated) => accumulated.sources.extend(definition.sources),
                None => merged = Some(definition),
            }
        }

        merged.ok_or_else(|| ResourceError::NotFound(format!("Atlas definition not found: {path}")))
    }

    /// Read and parse an atlas definition for a category.
    ///
    /// No pack shipping the file is the one case that falls back to the category's built-in
    /// definition (Minecraft's client always has the vanilla file, so the built-in list is our
    /// equivalent). A file that exists but cannot be read or parsed is returned as an error:
    /// swallowing it would discard every pack's sources and render the atlas without them.
    pub fn load_atlas_category(
        &self,
        category: &crate::atlas::AtlasCategory,
    ) -> Result<AtlasDefinition, ResourceError> {
        let loc = category.atlas_location();
        let mut def = match self.load_atlas_definition(&loc) {
            Ok(definition) => definition,
            Err(ResourceError::NotFound(_)) => category.default_definition(),
            Err(err) => return Err(err),
        };

        if matches!(category, crate::atlas::AtlasCategory::Blocks) {
            for end_portal_path in ["entity/end_portal/end_portal", "entity/end_portal"] {
                let end_portal_loc = ResourceLocation::vanilla(end_portal_path);
                let has_end_portal = def.sources.iter().any(|s| match s {
                    crate::atlas::AtlasSource::Single { resource, .. } => {
                        resource == &end_portal_loc
                    }
                    _ => false,
                });
                if !has_end_portal {
                    def.sources.push(crate::atlas::AtlasSource::Single {
                        resource: end_portal_loc,
                        sprite: None,
                    });
                }
            }
        } else if matches!(category, crate::atlas::AtlasCategory::Paintings) {
            // Vanilla paintings.json defines `prefix: ""` which strips category prefix.
            // Canonicalize to `painting/` so all painting sprites are consistently
            // namespaced (e.g. `minecraft:painting/kebab`), preventing fluid collisions
            // and atlas stitching duplication.
            for source in &mut def.sources {
                if let crate::atlas::AtlasSource::Directory {
                    source: src,
                    prefix,
                } = source
                {
                    if src == "painting" && prefix.is_empty() {
                        *prefix = "painting/".to_string();
                    }
                }
            }
        }

        Ok(def)
    }

    /// Open a model JSON by its identifier, resolving standard candidate asset paths.
    pub fn open_model_raw(&self, model_id: &str) -> Result<Option<Vec<u8>>, ResourceError> {
        for path in ResourceLocation::model_candidate_asset_paths(model_id) {
            if let Some(bytes) = self.open_asset_raw(&path)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

/// Maps an asset path to the resource id `pack.mcmeta` filters are written against.
///
/// `assets/minecraft/textures/block/stone.png` -> `minecraft:textures/block/stone.png`.
fn asset_path_location(asset_path: &str) -> Option<ResourceLocation> {
    let rest = asset_path.strip_prefix("assets/")?;
    let (namespace, path) = rest.split_once('/')?;
    Some(ResourceLocation::new(namespace, path))
}

/// Whether `filter` hides `asset_path` (paths outside `assets/` are never filtered).
pub(crate) fn is_filtered_asset_path(filter: &ResourceFilterSection, asset_path: &str) -> bool {
    asset_path_location(asset_path).is_some_and(|location| filter.is_filtered(&location))
}

#[cfg(test)]
mod tests;
