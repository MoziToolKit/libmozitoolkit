//! Reader for `.mtkscene` scene interchange packages.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::container::{MtkPackageReader, PackageProfile};
use mtk_model::BakedModelDatabase;
use mtk_texture::AtlasAddressMap;
use mtk_voxel::SparseVoxelPayload;

use super::validator::{validate_scene_package, ValidationReport};
use crate::error::PackageError;
use crate::schema::PackageManifest;

/// Unpacked contents of a `.mtkscene` scene interchange package.
#[derive(Debug, Clone)]
pub struct SceneBundle {
    pub metadata: PackageManifest,
    pub sparse_voxels: SparseVoxelPayload,
    pub models: Option<BakedModelDatabase>,
    pub atlas_mapping: Option<AtlasAddressMap>,
    pub atlas_mapping_json: Option<String>,
    pub texture_names: Vec<String>,
    pub biome_resolver: Option<mtk_material::BiomeResolver>,
    pub colormaps: Option<Arc<mtk_material::VanillaColormaps>>,
    pub dynamic_entity_slots: Option<HashMap<String, (u16, u16)>>,
    pub ctm_solver: Option<mtk_resource::CtmSolver>,
    pub painting_variants: Option<HashMap<String, (u8, u8, String)>>,
}

/// High-level reader for `.mtkscene` packages.
pub struct ScenePackageReader {
    reader: MtkPackageReader,
    metadata: PackageManifest,
}

impl ScenePackageReader {
    /// Opens an `.mtkscene` package from a file path.
    pub fn open_file(path: impl AsRef<Path>) -> Result<Self, PackageError> {
        let reader = MtkPackageReader::open_file(path)?;
        Self::validate_and_build(reader)
    }

    /// Typed access to the payloads shared with the asset cache.
    pub fn contents(&self) -> crate::schema::PackageContents<'_> {
        crate::schema::PackageContents::new(&self.reader)
    }

    /// Unpacks all major components of the scene package in a single pass.
    pub fn unpack(&self) -> Result<SceneBundle, PackageError> {
        let metadata = self.effective_metadata();
        let sparse_voxels = self.read_sparse_voxels()?;
        let models = self.read_models()?;
        let atlas_mapping = self.read_atlas_mapping()?;
        let atlas_mapping_json = if self.reader.has_chunk("atlas/mapping") {
            Some(self.reader.read_chunk_str("atlas/mapping")?)
        } else {
            None
        };
        let texture_names = self.texture_names();
        let biome_resolver = self.read_biome_resolver()?;
        let colormaps = self.read_colormaps()?;
        let dynamic_entity_slots = self.read_dynamic_entity_slots()?;
        let ctm_solver = self.read_ctm_solver()?;
        let painting_variants = self.read_painting_variants()?;

        Ok(SceneBundle {
            metadata,
            sparse_voxels,
            models,
            atlas_mapping,
            atlas_mapping_json,
            texture_names,
            biome_resolver,
            colormaps,
            dynamic_entity_slots,
            ctm_solver,
            painting_variants,
        })
    }

    /// Creates a reader from in-memory package bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, PackageError> {
        let reader = MtkPackageReader::from_bytes(bytes)?;
        Self::validate_and_build(reader)
    }

    fn validate_and_build(reader: MtkPackageReader) -> Result<Self, PackageError> {
        let profile = reader.header().profile;
        if profile != PackageProfile::SceneInterchange {
            return Err(PackageError::InvalidSceneProfile(profile));
        }

        let metadata: PackageManifest = reader.read_chunk_json("manifest")?;
        if metadata.format_version != crate::schema::SCENE_PACKAGE_FORMAT_VERSION {
            return Err(PackageError::UnsupportedSceneFormatVersion {
                found: metadata.format_version,
            });
        }

        Ok(Self { reader, metadata })
    }

    /// Returns the global scene metadata.
    #[inline]
    pub fn metadata(&self) -> &PackageManifest {
        &self.metadata
    }

    /// Returns the raw underlying package reader.
    #[inline]
    pub fn inner_reader(&self) -> &MtkPackageReader {
        &self.reader
    }

    /// Reads and deserializes the sparse voxel grid payload.
    pub fn read_sparse_voxels(&self) -> Result<SparseVoxelPayload, PackageError> {
        self.contents().sparse_voxels()
    }

    /// Reads the tree-shaken baked model database if present.
    pub fn read_models(&self) -> Result<Option<BakedModelDatabase>, PackageError> {
        self.contents().models()
    }

    /// Reads the scene mini-atlas address map if present.
    pub fn read_atlas_mapping(&self) -> Result<Option<AtlasAddressMap>, PackageError> {
        self.contents().atlas_mapping()
    }

    /// Lists all atlas texture chunk identifiers present in this scene package.
    pub fn texture_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .reader
            .iter_chunk_identifiers(*b"ATLS")
            .filter(|id| id.starts_with(crate::schema::chunks::ATLAS_TEXTURE_PREFIX))
            .map(str::to_string)
            .collect();
        names.sort();
        names
    }

    /// Reads all mini-atlas textures (`atlas/textures/*.png`) present in the package.
    pub fn read_atlas_textures(&self) -> Result<HashMap<String, Vec<u8>>, PackageError> {
        let mut textures = HashMap::new();
        for id in self.reader.iter_chunk_identifiers(*b"ATLS") {
            if id.starts_with("atlas/textures/") {
                let bytes = self.reader.get_chunk_raw(id)?;
                textures.insert(id.to_string(), bytes.to_vec());
            }
        }
        Ok(textures)
    }

    /// Reads raw PNG bytes for a texture chunk without decoding pixels in Rust.
    pub fn read_texture_png(&self, chunk_id: &str) -> Result<Vec<u8>, PackageError> {
        self.contents().texture_png(chunk_id)
    }

    /// Reads and decodes a texture chunk (PNG) directly into an `RgbaBuffer` in memory with optional vertical flip.
    pub fn read_texture_rgba_with_orientation(
        &self,
        chunk_id: &str,
        flip_v: bool,
    ) -> Result<mtk_texture::RgbaBuffer, PackageError> {
        self.contents().texture_rgba(chunk_id, flip_v)
    }

    /// Reads and decodes a texture chunk (PNG) directly into normalized [0.0, 1.0] float32 pixels.
    pub fn read_texture_f32_with_orientation(
        &self,
        chunk_id: &str,
        flip_v: bool,
    ) -> Result<(u32, u32, Vec<f32>), PackageError> {
        self.contents().texture_f32(chunk_id, flip_v)
    }

    /// Extracts a single texture chunk to disk.
    pub fn extract_atlas_texture(
        &self,
        chunk_id: &str,
        output_path: impl AsRef<Path>,
    ) -> Result<(), PackageError> {
        let normalized_id = if chunk_id.starts_with("atlas/textures/") {
            chunk_id.to_string()
        } else {
            format!("atlas/textures/{}", chunk_id)
        };
        let bytes = self.reader.get_chunk_raw(&normalized_id)?;
        if let Some(parent) = output_path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(output_path, bytes)?;
        Ok(())
    }

    /// Checks whether the package contains custom resource pack colormaps.
    pub fn has_colormaps(&self) -> bool {
        self.contents().has_colormaps()
    }

    /// Reads raw decompressed PNG bytes for a specific colormap channel (e.g. `"grass"`, `"foliage"`).
    pub fn read_colormap(&self, name: &str) -> Result<Option<Vec<u8>>, PackageError> {
        self.contents().colormap(name)
    }

    /// Reads resident colormaps carried by this scene package without global side effects.
    pub fn read_colormaps(
        &self,
    ) -> Result<Option<Arc<mtk_material::VanillaColormaps>>, PackageError> {
        self.contents().colormaps()
    }

    /// Reads the packaged BiomeResolver if present in the package.
    pub fn read_biome_resolver(&self) -> Result<Option<mtk_material::BiomeResolver>, PackageError> {
        self.contents().biome_resolver()
    }

    /// Checks whether custom CTM rules are carried in this package.
    pub fn has_ctm_rules(&self) -> bool {
        self.contents().has(crate::schema::chunks::CTM_RULES)
    }

    /// Reads raw CTM rules JSON from this package if present.
    pub fn read_ctm_rules_json(&self) -> Result<Option<String>, PackageError> {
        self.contents().ctm_rules_json()
    }

    /// Reads and constructs an indexed CtmSolver from the packaged rules if present.
    pub fn read_ctm_solver(&self) -> Result<Option<mtk_resource::CtmSolver>, PackageError> {
        if let Some(json) = self.read_ctm_rules_json()? {
            let solver = mtk_resource::CtmSolver::from_json(&json).map_err(PackageError::Json)?;
            Ok(Some(solver))
        } else {
            Ok(None)
        }
    }

    /// Checks whether dynamic entity slots mapping is carried in this package.
    pub fn has_dynamic_entity_slots(&self) -> bool {
        self.contents().has(crate::schema::chunks::ENTITY_SLOTS)
    }

    /// Reads dynamic entity slots mapping `key -> (chunk_id, slot_idx)` from this package if present.
    pub fn read_dynamic_entity_slots(
        &self,
    ) -> Result<Option<HashMap<String, (u16, u16)>>, PackageError> {
        self.contents().entity_slots()
    }

    /// Reads parsed painting variant dimensions `(width, height, asset_id)` from this package if present.
    pub fn read_painting_variants(
        &self,
    ) -> Result<Option<HashMap<String, (u8, u8, String)>>, PackageError> {
        self.contents().parsed_painting_variants()
    }

    /// Returns the effective capabilities of this scene package.
    pub fn effective_capabilities(&self) -> crate::schema::SceneCapabilities {
        let mut caps = self.metadata.capabilities;
        if !caps.has_colormaps && self.has_colormaps() {
            caps.has_colormaps = true;
        }
        if !caps.has_ctm && self.has_ctm_rules() {
            caps.has_ctm = true;
        }
        if let Ok(Some(map)) = self.read_atlas_mapping() {
            if !caps.has_pbr {
                caps.has_pbr = map.chunks.iter().any(|c| {
                    c.has_normal
                        || c.has_orm
                        || c.has_aux
                        || c.pbr.is_some()
                        || self
                            .reader
                            .has_chunk(&format!("atlas/textures/{}_n.png", c.file_stem()))
                        || self
                            .reader
                            .has_chunk(&format!("atlas/textures/{}_orm.png", c.file_stem()))
                        || self
                            .reader
                            .has_chunk(&format!("atlas/textures/{}_aux.png", c.file_stem()))
                });
            }
            if !caps.has_dynamic_entities {
                caps.has_dynamic_entities = (self.has_dynamic_entity_slots()
                    && self
                        .read_dynamic_entity_slots()
                        .map(|opt| opt.map(|s| !s.is_empty()).unwrap_or(false))
                        .unwrap_or(false))
                    || map.sprites.keys().any(|k| {
                        k.path.starts_with("skin/")
                            || k.path.starts_with("banner/")
                            || k.path.starts_with("dynamic/")
                            || k.namespace == "skin"
                            || k.namespace == "banner"
                    });
            }
        } else if !caps.has_dynamic_entities && self.has_dynamic_entity_slots() {
            caps.has_dynamic_entities = self
                .read_dynamic_entity_slots()
                .map(|opt| opt.map(|s| !s.is_empty()).unwrap_or(false))
                .unwrap_or(false);
        }
        caps
    }

    /// Returns the reconciled scene metadata with effective capabilities.
    pub fn effective_metadata(&self) -> crate::schema::PackageManifest {
        let mut meta = self.metadata.clone();
        meta.capabilities = self.effective_capabilities();
        meta
    }

    /// Performs an integrity check on models, atlas textures, colormaps, dynamic entities, and CTM rules.
    pub fn validate(&self) -> Result<ValidationReport, PackageError> {
        validate_scene_package(self)
    }
}
