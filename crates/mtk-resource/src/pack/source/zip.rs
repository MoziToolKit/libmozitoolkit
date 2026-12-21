use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use crate::error::ResourceError;
use crate::identifier::ResourceFilterSection;
use crate::pack::mcmeta::{
    PackFormat, PackMetaFile, VanillaVersionInfo, DEFAULT_CLIENT_RESOURCE_FORMAT,
};

use super::{modified_secs, normalize_relative_path, PackContentEntry, ResourcePack};

enum ZipBackend {
    /// On-demand file-backed archive: only the normalized path -> entry index map is kept in RAM.
    File {
        archive: std::sync::Mutex<zip::ZipArchive<std::io::BufReader<fs::File>>>,
        entry_index: HashMap<String, usize>,
    },
    /// In-memory archive created via `ZipPack::from_bytes`.
    Memory(HashMap<String, Vec<u8>>),
}

impl std::fmt::Debug for ZipBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File { entry_index, .. } => f
                .debug_struct("ZipBackend::File")
                .field("indexed_entries", &entry_index.len())
                .finish(),
            Self::Memory(map) => f
                .debug_struct("ZipBackend::Memory")
                .field("entries", &map.len())
                .finish(),
        }
    }
}

/// Returns `false` for non-asset JVM bytecode/metadata entries that never participate in Minecraft
/// resource/data loading, avoiding indexing thousands of `.class` files in mod JARs.
#[inline]
fn is_indexable_zip_entry(raw_name: &str) -> bool {
    !raw_name.ends_with(".class") && !raw_name.starts_with("META-INF/")
}

/// A resource pack backed by a `.zip` or `.jar` archive file.
#[derive(Debug)]
pub struct ZipPack {
    name: String,
    backend: ZipBackend,
    archive_meta: Option<(u64, i64)>,
    source_label: Option<String>,
    pack_meta: Option<PackMetaFile>,
    vanilla_version: Option<VanillaVersionInfo>,
    target_format: PackFormat,
    overlay_prefixes: Vec<String>,
    filter: Option<ResourceFilterSection>,
}

impl ZipPack {
    /// Maximum allowed uncompressed size for a single entry inside an archive (256 MiB).
    pub const MAX_ENTRY_SIZE: u64 = 256 * 1024 * 1024;

    /// Opens a ZIP or JAR archive and indexes its Central Directory for on-demand reads without
    /// decompressing all entries into memory.
    pub fn from_file(
        name: impl Into<String>,
        path: impl AsRef<Path>,
    ) -> Result<Self, ResourceError> {
        let path = path.as_ref();
        let archive_meta = fs::metadata(path)
            .ok()
            .map(|meta| (meta.len(), modified_secs(&meta)));
        let file = fs::File::open(path)?;
        let reader = std::io::BufReader::with_capacity(64 * 1024, file);
        let mut archive = zip::ZipArchive::new(reader)?;
        let entry_index = Self::index_archive(&mut archive)?;

        let pack_meta = entry_index
            .get("pack.mcmeta")
            .and_then(|&idx| Self::read_entry_by_index(&mut archive, idx, "pack.mcmeta").ok())
            .and_then(|bytes| PackMetaFile::parse_json(&bytes));
        let vanilla_version = entry_index
            .get("version.json")
            .and_then(|&idx| Self::read_entry_by_index(&mut archive, idx, "version.json").ok())
            .and_then(|bytes| VanillaVersionInfo::parse_json(&bytes));

        let label = std::fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .display()
            .to_string();

        Ok(Self::from_parts(
            name.into(),
            ZipBackend::File {
                archive: std::sync::Mutex::new(archive),
                entry_index,
            },
            archive_meta,
            Some(label),
            pack_meta,
            vanilla_version,
        ))
    }

    /// Load and cache from a raw byte slice.
    pub fn from_bytes(name: impl Into<String>, bytes: &[u8]) -> Result<Self, ResourceError> {
        let cursor = std::io::Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(cursor)?;
        let file_map = Self::load_archive(&mut archive)?;
        let pack_meta = file_map
            .get("pack.mcmeta")
            .and_then(|bytes| PackMetaFile::parse_json(bytes));
        let vanilla_version = file_map
            .get("version.json")
            .and_then(|bytes| VanillaVersionInfo::parse_json(bytes));

        Ok(Self::from_parts(
            name.into(),
            ZipBackend::Memory(file_map),
            None,
            None,
            pack_meta,
            vanilla_version,
        ))
    }

    fn from_parts(
        name: String,
        backend: ZipBackend,
        archive_meta: Option<(u64, i64)>,
        source_label: Option<String>,
        pack_meta: Option<PackMetaFile>,
        vanilla_version: Option<VanillaVersionInfo>,
    ) -> Self {
        let target_format = vanilla_version
            .as_ref()
            .map(|v| v.resource_pack_format)
            .unwrap_or(DEFAULT_CLIENT_RESOURCE_FORMAT);
        let overlay_prefixes = Self::resolve_overlays(pack_meta.as_ref(), target_format);
        let filter = pack_meta.as_ref().and_then(|meta| meta.filter.clone());
        Self {
            name,
            backend,
            archive_meta,
            source_label,
            pack_meta,
            vanilla_version,
            target_format,
            overlay_prefixes,
            filter,
        }
    }

    fn resolve_overlays(meta: Option<&PackMetaFile>, target_format: PackFormat) -> Vec<String> {
        meta.map(|m| m.applicable_overlays(target_format))
            .unwrap_or_default()
            .into_iter()
            .map(|directory| format!("{directory}/"))
            .collect()
    }

    fn layers(&self) -> impl Iterator<Item = &str> {
        self.overlay_prefixes
            .iter()
            .rev()
            .map(String::as_str)
            .chain(std::iter::once(""))
    }

    fn index_archive<R: Read + std::io::Seek>(
        archive: &mut zip::ZipArchive<R>,
    ) -> Result<HashMap<String, usize>, ResourceError> {
        let mut entry_index = HashMap::new();
        for i in 0..archive.len() {
            let entry = archive.by_index_raw(i)?;
            if !entry.is_file() {
                continue;
            }
            let raw_name = entry.name()?.replace('\\', "/");
            if !is_indexable_zip_entry(&raw_name) {
                continue;
            }
            let Some(norm_path) = normalize_relative_path(&raw_name) else {
                continue;
            };
            let norm_name = norm_path.to_string_lossy().replace('\\', "/");
            let declared_size = entry.size();
            if declared_size > Self::MAX_ENTRY_SIZE {
                return Err(ResourceError::ZipEntryTooLarge {
                    name: norm_name,
                    size: declared_size,
                    max: Self::MAX_ENTRY_SIZE,
                });
            }
            entry_index.insert(norm_name, i);
        }
        Ok(entry_index)
    }

    fn read_entry_by_index<R: Read + std::io::Seek>(
        archive: &mut zip::ZipArchive<R>,
        index: usize,
        name: &str,
    ) -> Result<Vec<u8>, ResourceError> {
        let mut file_entry = archive.by_index(index)?;
        let declared_size = file_entry.size();
        if declared_size > Self::MAX_ENTRY_SIZE {
            return Err(ResourceError::ZipEntryTooLarge {
                name: name.to_string(),
                size: declared_size,
                max: Self::MAX_ENTRY_SIZE,
            });
        }
        let mut buf = Vec::with_capacity(declared_size.min(16 * 1024 * 1024) as usize);
        let mut take = (&mut file_entry).take(Self::MAX_ENTRY_SIZE + 1);
        take.read_to_end(&mut buf)?;
        if buf.len() as u64 > Self::MAX_ENTRY_SIZE {
            return Err(ResourceError::ZipEntryTooLarge {
                name: name.to_string(),
                size: buf.len() as u64,
                max: Self::MAX_ENTRY_SIZE,
            });
        }
        Ok(buf)
    }

    fn load_archive<R: Read + std::io::Seek>(
        archive: &mut zip::ZipArchive<R>,
    ) -> Result<HashMap<String, Vec<u8>>, ResourceError> {
        let mut file_map = HashMap::new();

        for i in 0..archive.len() {
            let mut file_entry = archive.by_index(i)?;
            if file_entry.is_file() {
                let raw_name = file_entry.name()?.replace('\\', "/");
                if !is_indexable_zip_entry(&raw_name) {
                    continue;
                }
                let Some(norm_path) = normalize_relative_path(&raw_name) else {
                    continue;
                };
                let norm_name = norm_path.to_string_lossy().replace('\\', "/");

                let declared_size = file_entry.size();
                if declared_size > Self::MAX_ENTRY_SIZE {
                    return Err(ResourceError::ZipEntryTooLarge {
                        name: norm_name,
                        size: declared_size,
                        max: Self::MAX_ENTRY_SIZE,
                    });
                }

                let mut buf = Vec::with_capacity(declared_size.min(16 * 1024 * 1024) as usize);
                let mut take = (&mut file_entry).take(Self::MAX_ENTRY_SIZE + 1);
                take.read_to_end(&mut buf)?;

                if buf.len() as u64 > Self::MAX_ENTRY_SIZE {
                    return Err(ResourceError::ZipEntryTooLarge {
                        name: norm_name,
                        size: buf.len() as u64,
                        max: Self::MAX_ENTRY_SIZE,
                    });
                }

                file_map.insert(norm_name, buf);
            }
        }

        Ok(file_map)
    }
}

impl ResourcePack for ZipPack {
    fn name(&self) -> &str {
        &self.name
    }

    fn filter(&self) -> Option<&ResourceFilterSection> {
        self.filter.as_ref()
    }

    fn pack_meta(&self) -> Option<&PackMetaFile> {
        self.pack_meta.as_ref()
    }

    fn vanilla_version(&self) -> Option<&VanillaVersionInfo> {
        self.vanilla_version.as_ref()
    }

    fn set_target_format(&mut self, target: PackFormat) {
        if self.target_format != target {
            self.target_format = target;
            self.overlay_prefixes = Self::resolve_overlays(self.pack_meta.as_ref(), target);
        }
    }

    fn source_label(&self) -> String {
        self.source_label
            .clone()
            .unwrap_or_else(|| self.name.clone())
    }

    fn content_entries(&self) -> Vec<PackContentEntry> {
        if let Some((size, modified_secs)) = self.archive_meta {
            return vec![PackContentEntry {
                path: String::new(),
                size,
                modified_secs,
            }];
        }
        let mut out: Vec<PackContentEntry> = match &self.backend {
            ZipBackend::Memory(file_map) => file_map
                .iter()
                .map(|(path, bytes)| PackContentEntry {
                    path: path.clone(),
                    size: bytes.len() as u64,
                    modified_secs: 0,
                })
                .collect(),
            ZipBackend::File { entry_index, .. } => entry_index
                .keys()
                .map(|path| PackContentEntry {
                    path: path.clone(),
                    size: 0,
                    modified_secs: 0,
                })
                .collect(),
        };
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    fn open(&self, relative_path: &str) -> Result<Option<Vec<u8>>, ResourceError> {
        let Some(norm_path) = normalize_relative_path(relative_path) else {
            return Ok(None);
        };
        let clean = norm_path.to_string_lossy().replace('\\', "/");
        match &self.backend {
            ZipBackend::Memory(file_map) => {
                for prefix in self.layers() {
                    if let Some(bytes) = file_map.get(&format!("{prefix}{clean}")) {
                        return Ok(Some(bytes.clone()));
                    }
                }
                Ok(None)
            }
            ZipBackend::File {
                archive,
                entry_index,
            } => {
                for prefix in self.layers() {
                    let key = format!("{prefix}{clean}");
                    if let Some(&idx) = entry_index.get(&key) {
                        let mut guard = archive.lock().unwrap_or_else(|e| e.into_inner());
                        let bytes = Self::read_entry_by_index(&mut guard, idx, &key)?;
                        return Ok(Some(bytes));
                    }
                }
                Ok(None)
            }
        }
    }

    fn list_files(&self, prefix: &str) -> Vec<String> {
        let norm_prefix = prefix.replace('\\', "/");
        let mut results = Vec::new();
        let mut seen = std::collections::HashSet::new();

        let keys_iter: Box<dyn Iterator<Item = &String> + '_> = match &self.backend {
            ZipBackend::Memory(file_map) => Box::new(file_map.keys()),
            ZipBackend::File { entry_index, .. } => Box::new(entry_index.keys()),
        };
        let all_keys: Vec<&String> = keys_iter.collect();

        for (index, layer) in self.layers().enumerate() {
            let is_root = index == self.overlay_prefixes.len();
            for key in &all_keys {
                let Some(rel) = key.strip_prefix(layer) else {
                    continue;
                };
                if is_root
                    && self
                        .overlay_prefixes
                        .iter()
                        .any(|overlay| key.starts_with(overlay.as_str()))
                {
                    continue;
                }
                if !norm_prefix.is_empty() && !rel.starts_with(&norm_prefix) {
                    continue;
                }
                if seen.insert(rel.to_string()) {
                    results.push(rel.to_string());
                }
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn zip_entries_with_dot_prefix_and_double_slashes_normalize_consistently() {
        let mut raw = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut raw));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("./assets/modx/textures/block/foo.png", opts)
                .unwrap();
            zw.write_all(b"png-bytes").unwrap();
            zw.start_file("assets//modx/models/block/bar.json", opts)
                .unwrap();
            zw.write_all(b"{}").unwrap();
            zw.finish().unwrap();
        }

        // 1. In-memory ZipPack::from_bytes
        let mem_pack = ZipPack::from_bytes("mem", &raw).unwrap();
        assert_eq!(
            mem_pack
                .open("assets/modx/textures/block/foo.png")
                .unwrap()
                .as_deref(),
            Some(b"png-bytes".as_slice())
        );
        assert_eq!(
            mem_pack
                .open("assets/modx/models/block/bar.json")
                .unwrap()
                .as_deref(),
            Some(b"{}".as_slice())
        );

        // 2. File-backed ZipPack::from_file
        let tmp =
            std::env::temp_dir().join(format!("mtk_zip_norm_test_{}.zip", std::process::id()));
        fs::write(&tmp, &raw).unwrap();
        let file_pack = ZipPack::from_file("file", &tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!(
            file_pack
                .open("assets/modx/textures/block/foo.png")
                .unwrap()
                .as_deref(),
            Some(b"png-bytes".as_slice())
        );
        assert_eq!(
            file_pack
                .open("assets/modx/models/block/bar.json")
                .unwrap()
                .as_deref(),
            Some(b"{}".as_slice())
        );
    }
}
