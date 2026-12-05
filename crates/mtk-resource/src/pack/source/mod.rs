mod directory;
mod memory;
#[cfg(feature = "zip")]
mod zip;

pub use directory::DirectoryPack;
pub use memory::MemoryPack;
#[cfg(feature = "zip")]
pub use zip::ZipPack;

pub(crate) use directory::{detect_vanilla_version_from_path, directory_content_entries};

use std::fs;
use std::path::PathBuf;

use crate::error::ResourceError;
use crate::identifier::ResourceFilterSection;

use super::mcmeta::{PackFormat, PackMetaFile, VanillaVersionInfo};

fn is_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub(super) fn normalize_relative_path(path: &str) -> Option<PathBuf> {
    if is_windows_drive_prefix(path) || path.starts_with('/') || path.starts_with('\\') {
        return None;
    }
    let clean = path.replace('\\', "/");
    let path_obj = std::path::Path::new(&clean);
    let mut normalized = PathBuf::new();
    let mut has_normal = false;
    for comp in path_obj.components() {
        match comp {
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::ParentDir => return None,
            std::path::Component::Normal(c) => {
                let s = c.to_string_lossy();
                if is_windows_drive_prefix(&s) {
                    return None;
                }
                has_normal = true;
                normalized.push(c);
            }
            std::path::Component::CurDir => {}
        }
    }
    if has_normal {
        Some(normalized)
    } else {
        None
    }
}

/// Trait defining a readable Minecraft resource pack source.
pub trait ResourcePack: Send + Sync {
    /// Friendly name or identifier of this pack.
    fn name(&self) -> &str;

    /// Open and read the raw bytes of a file inside the pack given its relative path
    /// (e.g. `"assets/minecraft/textures/block/stone.png"`).
    ///
    /// `Ok(None)` means the pack genuinely does not hold that path (including paths that escape the
    /// pack root, which are treated as absent). `Err` means the path is in this pack but could not
    /// be read: the stack must report that instead of falling back to a lower-priority pack.
    fn open(&self, relative_path: &str) -> Result<Option<Vec<u8>>, ResourceError>;

    /// List all relative paths starting with the given prefix.
    fn list_files(&self, prefix: &str) -> Vec<String>;

    /// Locations this pack hides, from itself and from every lower-priority pack
    /// (`pack.mcmeta`'s `filter.block`).
    fn filter(&self) -> Option<&ResourceFilterSection> {
        None
    }

    /// Parsed `pack.mcmeta` metadata, if present.
    fn pack_meta(&self) -> Option<&PackMetaFile> {
        None
    }

    /// Authoritative Vanilla client version from `version.json`, if this pack is a Vanilla base.
    fn vanilla_version(&self) -> Option<&VanillaVersionInfo> {
        None
    }

    /// Re-evaluates applicable overlay directories for the given base client resource format.
    fn set_target_format(&mut self, _target: PackFormat) {}

    /// Cheap, deterministic identity of the pack's *content*.
    fn content_entries(&self) -> Vec<PackContentEntry> {
        self.list_files("")
            .into_iter()
            .map(|path| PackContentEntry {
                path,
                size: 0,
                modified_secs: 0,
            })
            .collect()
    }

    /// Absolute location of this pack on disk, when it has one.
    fn source_label(&self) -> String {
        self.name().to_string()
    }
}

/// Modification time of a file in whole seconds since the Unix epoch (0 when unavailable).
pub(crate) fn modified_secs(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// One file inside a pack, described without reading its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackContentEntry {
    /// Path relative to the pack root, using `/` separators.
    pub path: String,
    /// File size in bytes.
    pub size: u64,
    /// Modification time in seconds since the Unix epoch (0 when unknown).
    pub modified_secs: i64,
}
