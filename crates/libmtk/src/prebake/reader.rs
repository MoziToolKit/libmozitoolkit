//! Asset cache reader and manifest verification for `.mtkcache` packages.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mtk_material::BiomeResolver;
use mtk_model::BakedModelDatabase;
use mtk_package::{MtkPackageReader, PackageProfile, CURRENT_VERSION_MAJOR};
use mtk_texture::AtlasAddressMap;

use crate::MtkError;

/// Error for a payload the caller requires but the package does not carry.
fn missing(chunk_id: &str) -> MtkError {
    MtkError::Package(mtk_package::PackageError::ChunkNotFound(
        chunk_id.to_string(),
    ))
}

pub use crate::package::ASSET_CACHE_FORMAT_VERSION;

/// Derives the 16-byte package-header fingerprint from a fingerprint string.
///
/// The whole string is hashed with two independent seeds. Parsing `mtk_fp_<hex>` as a `u64` (the
/// previous behaviour) ignored everything after the first 16 hex digits, and the fallback path
/// truncated to 16 bytes, so two distinct fingerprints could map to one cache key.
pub fn fingerprint_str_to_bytes16(fp: &str) -> [u8; 16] {
    let bytes = fp.as_bytes();
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&xxhash_rust::xxh64::xxh64(bytes, 0).to_le_bytes());
    out[8..].copy_from_slice(&xxhash_rust::xxh64::xxh64(bytes, 1).to_le_bytes());
    out
}

/// High-performance reader for precompiled asset cache packages (`.mtkcache`).
pub struct AssetCacheReader {
    reader: MtkPackageReader,
}

impl AssetCacheReader {
    /// Opens an asset cache package file using memory mapping (read-only, no side effects).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MtkError> {
        let reader = MtkPackageReader::open_file(path)?;
        Ok(Self { reader })
    }

    /// Parses an in-memory `.mtkcache` package buffer and validates its profile & format version.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, MtkError> {
        let reader = MtkPackageReader::from_bytes(bytes)?;
        let profile = reader.header().profile;
        if profile != PackageProfile::AssetCache {
            return Err(MtkError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Invalid package profile for asset cache: expected AssetCache, found {profile:?}"
                ),
            )));
        }
        let instance = Self { reader };
        let manifest = instance.manifest()?;
        if manifest.format_version != ASSET_CACHE_FORMAT_VERSION {
            return Err(MtkError::UnsupportedCacheFormatVersion {
                found: manifest.format_version,
            });
        }
        Ok(instance)
    }

    /// Checks whether `path` is a cache package this build can serve for `fingerprint`.
    ///
    /// The 64-byte header is only a first filter: it carries the fingerprint and the *package*
    /// format version, not the asset-cache format version. Caches written before a baking change
    /// keep a matching header, so the manifest is consulted as well; otherwise an old cache is
    /// served as if it were current and the host renders stale geometry.
    pub fn is_valid_cache_file(path: impl AsRef<Path>, fingerprint: &str) -> bool {
        let p = path.as_ref();
        if !p.exists() || !p.is_file() {
            return false;
        }
        let Ok(hdr) = MtkPackageReader::read_header_only(p) else {
            return false;
        };
        let fp_bytes = fingerprint_str_to_bytes16(fingerprint);
        if hdr.fingerprint != fp_bytes || hdr.version_major != CURRENT_VERSION_MAJOR {
            return false;
        }
        crate::PackageManifest::read_from_package(p)
            .is_some_and(|manifest| manifest.is_valid_cache_for(fingerprint))
    }

    /// Returns package header reference.
    pub fn header(&self) -> &mtk_package::PackageHeader {
        self.reader.header()
    }

    /// Returns 16-byte fingerprint.
    pub fn fingerprint(&self) -> &[u8; 16] {
        self.reader.fingerprint()
    }

    /// Reads cache manifest metadata.
    pub fn manifest(&self) -> Result<crate::PackageManifest, MtkError> {
        let manifest: crate::PackageManifest = self.reader.read_chunk_json("manifest")?;
        Ok(manifest)
    }

    /// Typed access to the payloads shared with the scene package.
    pub fn contents(&self) -> crate::PackageContents<'_> {
        crate::PackageContents::new(&self.reader)
    }

    /// Loads baked model database directly from package.
    pub fn load_models(&self) -> Result<BakedModelDatabase, MtkError> {
        self.contents()
            .models()?
            .ok_or_else(|| missing(crate::chunks::MODELS_DATABASE))
    }

    /// Loads atlas address mapping directly from package.
    pub fn load_atlas_mapping(&self) -> Result<AtlasAddressMap, MtkError> {
        self.contents()
            .atlas_mapping()?
            .ok_or_else(|| missing(crate::chunks::ATLAS_MAPPING))
    }

    /// Loads raw atlas mapping JSON string directly from package.
    pub fn load_atlas_mapping_json(&self) -> Result<String, MtkError> {
        self.contents()
            .atlas_mapping_json()?
            .ok_or_else(|| missing(crate::chunks::ATLAS_MAPPING))
    }

    /// Reads raw PNG bytes for an atlas texture chunk without decoding pixels in Rust.
    pub fn read_texture_png(&self, chunk_id: &str) -> Result<Vec<u8>, MtkError> {
        self.contents().texture_png(chunk_id)
    }

    /// Lists all atlas texture chunk identifiers present in this cache.
    pub fn texture_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .reader
            .iter_chunk_identifiers(*b"ATLS")
            .filter(|id| id.starts_with(crate::chunks::ATLAS_TEXTURE_PREFIX))
            .map(str::to_string)
            .collect();
        names.sort();
        names
    }

    /// Reads and decodes a texture chunk (PNG) directly into an RgbaBuffer in memory.
    pub fn read_texture_rgba(&self, chunk_id: &str) -> Result<mtk_texture::RgbaBuffer, MtkError> {
        self.read_texture_rgba_with_orientation(chunk_id, false)
    }

    /// Reads and decodes a texture chunk (PNG) with optional vertical flipping.
    pub fn read_texture_rgba_with_orientation(
        &self,
        chunk_id: &str,
        flip_v: bool,
    ) -> Result<mtk_texture::RgbaBuffer, MtkError> {
        self.contents().texture_rgba(chunk_id, flip_v)
    }

    /// Reads and decodes a texture chunk (PNG) directly into normalized [0.0, 1.0] float32 pixels with optional vertical flipping.
    pub fn read_texture_f32_with_orientation(
        &self,
        chunk_id: &str,
        flip_v: bool,
    ) -> Result<(u32, u32, Vec<f32>), MtkError> {
        self.contents().texture_f32(chunk_id, flip_v)
    }

    /// Reads raw decompressed bytes for any chunk in package.
    pub fn read_chunk_bytes(&self, chunk_id: &str) -> Result<Vec<u8>, MtkError> {
        let bytes = self.reader.read_chunk_decompressed(chunk_id)?;
        Ok(bytes)
    }

    /// Loads biome resolver directly from package.
    pub fn load_biome_resolver(&self) -> Result<BiomeResolver, MtkError> {
        self.contents()
            .biome_resolver()?
            .ok_or_else(|| missing(crate::chunks::BIOME_MAPPING))
    }

    /// Loads cached CTM rules if present in the package.
    pub fn load_ctm_rules(&self) -> Result<Option<Vec<mtk_resource::CtmRule>>, MtkError> {
        self.contents().ctm_rules()
    }

    /// Loads cached indexed CTM solver directly from the package if present.
    pub fn load_ctm_solver(&self) -> Result<Option<mtk_resource::CtmSolver>, MtkError> {
        if !self.reader.has_chunk("ctm/rules") {
            return Ok(None);
        }
        let json_str = self.reader.read_chunk_str("ctm/rules")?;
        let solver = mtk_resource::CtmSolver::from_json(&json_str)?;
        Ok(Some(solver))
    }

    /// Loads painting variant dimensions `(width, height, asset_id)` from the packaged
    /// `entities/painting_variants` chunk for direct injection into `MesherConfig::painting_variants`.
    pub fn load_painting_variants(
        &self,
    ) -> Result<Option<HashMap<String, (u8, u8, String)>>, MtkError> {
        let Some(raw) = self.contents().painting_variants()? else {
            return Ok(None);
        };
        let mut parsed = HashMap::with_capacity(raw.len());
        for (variant_id, val) in raw {
            let width = val
                .get("width")
                .and_then(|v| v.as_u64())
                .and_then(|w| u8::try_from(w).ok())
                .unwrap_or(1)
                .max(1);
            let height = val
                .get("height")
                .and_then(|v| v.as_u64())
                .and_then(|h| u8::try_from(h).ok())
                .unwrap_or(1)
                .max(1);
            let asset_id = val
                .get("asset_id")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| variant_id.clone());
            parsed.insert(variant_id, (width, height, asset_id));
        }
        Ok(Some(parsed))
    }

    /// Loads a pre-populated `BannerBaker` containing cached base cloth and pattern sprites.
    pub fn load_banner_baker(&self) -> Result<mtk_texture::BannerBaker, MtkError> {
        let mut baker = mtk_texture::BannerBaker::default();
        let base_png = if self.reader.has_chunk("banner/base") {
            Some(self.reader.read_chunk_decompressed("banner/base")?)
        } else {
            None
        };
        let patterns: HashMap<String, Vec<u8>> = if self.reader.has_chunk("banner/patterns") {
            let bytes = self.reader.read_chunk_decompressed("banner/patterns")?;
            postcard::from_bytes(&bytes).map_err(|e| {
                MtkError::Resource(mtk_resource::ResourceError::NotFound(format!(
                    "Corrupted 'banner/patterns' chunk: {e}"
                )))
            })?
        } else {
            HashMap::new()
        };
        baker
            .load_from_bytes(base_png.as_deref(), &patterns)
            .map_err(MtkError::Texture)?;
        Ok(baker)
    }

    /// Extracts a specific atlas texture chunk to disk.
    pub fn extract_atlas_texture(
        &self,
        filename: &str,
        output_path: impl AsRef<Path>,
    ) -> Result<(), MtkError> {
        let chunk_id = format!("atlas/textures/{}", filename);
        self.reader.extract_chunk_to_file(&chunk_id, output_path)?;
        Ok(())
    }

    /// Extracts all atlas textures (`atlas/textures/*`) and `atlas_mapping.json` into the target directory.
    pub fn extract_all_atlas_textures(
        &self,
        output_dir: impl AsRef<Path>,
    ) -> Result<Vec<PathBuf>, MtkError> {
        let out_dir = output_dir.as_ref();
        let mut targets_to_extract = Vec::new();

        for id in self.reader.iter_chunk_identifiers(*b"ATLS") {
            if let Some(filename) = id.strip_prefix("atlas/textures/") {
                let filename_path = Path::new(filename);
                if filename.is_empty() || filename_path.as_os_str().is_empty() {
                    return Err(MtkError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("Empty chunk filename in '{}'", id),
                    )));
                }

                for segment in filename.split(['/', '\\']) {
                    if segment == ".." {
                        return Err(MtkError::Io(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            format!("Path traversal with '..' rejected in chunk id '{}'", id),
                        )));
                    }
                }

                let mut target = out_dir.to_path_buf();
                for comp in filename_path.components() {
                    match comp {
                        std::path::Component::Normal(c) => target.push(c),
                        std::path::Component::CurDir => {}
                        std::path::Component::ParentDir => {
                            return Err(MtkError::Io(std::io::Error::new(
                                std::io::ErrorKind::InvalidInput,
                                format!("Path traversal with '..' rejected in chunk id '{}'", id),
                            )));
                        }
                        std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                            return Err(MtkError::Io(std::io::Error::new(
                                std::io::ErrorKind::InvalidInput,
                                format!("Absolute path rejected in chunk id '{}'", id),
                            )));
                        }
                    }
                }

                if target == out_dir {
                    return Err(MtkError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("Invalid target path for chunk id '{}'", id),
                    )));
                }

                targets_to_extract.push((id, target));
            }
        }

        fs::create_dir_all(out_dir)?;
        let mut extracted = Vec::new();

        for (id, target) in targets_to_extract {
            self.reader.extract_chunk_to_file(id, &target)?;
            extracted.push(target);
        }

        if let Ok(mapping_str) = self.reader.read_chunk_str("atlas/mapping") {
            let target = out_dir.join("atlas_mapping.json");
            fs::write(&target, mapping_str)?;
            extracted.push(target);
        }
        Ok(extracted)
    }

    /// Loads resident colormaps carried by this asset cache without global side effects.
    pub fn load_colormaps(&self) -> Result<Option<Arc<mtk_material::VanillaColormaps>>, MtkError> {
        self.contents().colormaps()
    }

    /// Raw package reader accessor.
    pub fn package_reader(&self) -> &MtkPackageReader {
        &self.reader
    }
}
