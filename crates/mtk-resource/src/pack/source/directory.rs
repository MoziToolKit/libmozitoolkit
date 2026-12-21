use std::fs;
#[cfg(feature = "zip")]
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::ResourceError;
use crate::identifier::ResourceFilterSection;
use crate::pack::mcmeta::{
    PackFormat, PackMetaFile, VanillaVersionInfo, DEFAULT_CLIENT_RESOURCE_FORMAT,
};

use super::{modified_secs, normalize_relative_path, PackContentEntry, ResourcePack};

/// A resource pack backed by an unzipped directory on the local filesystem.
#[derive(Debug)]
pub struct DirectoryPack {
    name: String,
    root_dir: PathBuf,
    pack_meta: Option<PackMetaFile>,
    vanilla_version: Option<VanillaVersionInfo>,
    target_format: PackFormat,
    overlays: Vec<PathBuf>,
    filter: Option<ResourceFilterSection>,
}

impl DirectoryPack {
    pub fn new(name: impl Into<String>, root_dir: impl AsRef<Path>) -> Self {
        let root_dir = root_dir.as_ref().to_path_buf();
        let pack_meta = load_directory_meta(&root_dir);
        let vanilla_version = load_directory_vanilla_version(&root_dir);
        let target_format = vanilla_version
            .as_ref()
            .map(|v| v.resource_pack_format)
            .unwrap_or(DEFAULT_CLIENT_RESOURCE_FORMAT);
        let overlays = resolve_directory_overlays(&root_dir, pack_meta.as_ref(), target_format);
        let filter = pack_meta.as_ref().and_then(|meta| meta.filter.clone());
        Self {
            name: name.into(),
            root_dir,
            pack_meta,
            vanilla_version,
            target_format,
            overlays,
            filter,
        }
    }

    fn layers(&self) -> impl Iterator<Item = &Path> {
        self.overlays
            .iter()
            .rev()
            .map(PathBuf::as_path)
            .chain(std::iter::once(self.root_dir.as_path()))
    }

    fn overlay_prefixes(&self) -> Vec<String> {
        self.overlays
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| format!("{}/", name.to_string_lossy()))
            .collect()
    }

    fn normalize_path(path: &str) -> Option<PathBuf> {
        normalize_relative_path(path)
    }
}

fn list_layer_files(
    root: &Path,
    prefix: &str,
    skip_top: &[String],
    seen: &mut std::collections::HashSet<String>,
    results: &mut Vec<String>,
) {
    let target_dir = if prefix.is_empty() {
        root.to_path_buf()
    } else if let Some(p) = normalize_relative_path(prefix) {
        let candidate = root.join(&p);
        if candidate.is_dir() {
            candidate
        } else if prefix.ends_with('/') {
            // Exact directory prefix does not exist in this layer; no descendant can match.
            return;
        } else {
            match candidate.parent() {
                Some(parent) if parent.is_dir() => parent.to_path_buf(),
                _ => return,
            }
        }
    } else {
        // Traversal or absolute prefix cannot match any valid relative entry.
        return;
    };

    fn walk(
        root: &Path,
        current: &Path,
        prefix: &str,
        skip_top: &[String],
        seen: &mut std::collections::HashSet<String>,
        results: &mut Vec<String>,
    ) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, prefix, skip_top, seen, results);
            } else if path.is_file() {
                let Ok(rel) = path.strip_prefix(root) else {
                    continue;
                };
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if !prefix.is_empty() && !rel_str.starts_with(prefix) {
                    continue;
                }
                if skip_top.iter().any(|skip| rel_str.starts_with(skip)) {
                    continue;
                }
                if seen.insert(rel_str.clone()) {
                    results.push(rel_str);
                }
            }
        }
    }

    walk(root, &target_dir, prefix, skip_top, seen, results);
}

/// Content entries of a directory pack for `target_format`, overlays included.
pub(crate) fn directory_content_entries(
    root: &Path,
    target_format: PackFormat,
) -> Vec<PackContentEntry> {
    let pack_meta = load_directory_meta(root);
    let overlays = resolve_directory_overlays(root, pack_meta.as_ref(), target_format);
    let overlay_prefixes: Vec<String> = overlays
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| format!("{}/", name.to_string_lossy()))
        .collect();

    let mut out: Vec<PackContentEntry> = content_entries_from_dir(root)
        .into_iter()
        .filter(|entry| {
            !overlay_prefixes
                .iter()
                .any(|prefix| entry.path.starts_with(prefix))
        })
        .collect();
    for overlay in &overlays {
        out.extend(content_entries_from_dir(overlay));
    }
    out
}

fn load_directory_meta(root: &Path) -> Option<PackMetaFile> {
    let bytes = fs::read(root.join("pack.mcmeta")).ok()?;
    PackMetaFile::parse_json(&bytes)
}

pub(crate) fn load_directory_vanilla_version(root: &Path) -> Option<VanillaVersionInfo> {
    let bytes = fs::read(root.join("version.json")).ok()?;
    VanillaVersionInfo::parse_json(&bytes)
}

/// Detects `version.json` from a pack path (directory or ZIP/JAR) without loading the full archive.
pub(crate) fn detect_vanilla_version_from_path(path: &Path) -> Option<VanillaVersionInfo> {
    if path.is_dir() {
        return load_directory_vanilla_version(path);
    }
    #[cfg(feature = "zip")]
    if path.is_file() {
        let file = fs::File::open(path).ok()?;
        let mut archive = zip::ZipArchive::new(file).ok()?;
        let entry = archive.by_name("version.json").ok()?;
        let mut buf = Vec::new();
        entry.take(64 * 1024).read_to_end(&mut buf).ok()?;
        return VanillaVersionInfo::parse_json(&buf);
    }
    None
}

fn resolve_directory_overlays(
    root: &Path,
    meta: Option<&PackMetaFile>,
    target_format: PackFormat,
) -> Vec<PathBuf> {
    meta.map(|m| m.applicable_overlays(target_format))
        .unwrap_or_default()
        .into_iter()
        .map(|directory| root.join(directory))
        .collect()
}

/// Walks `root` and reports one [`PackContentEntry`] per regular file.
pub(crate) fn content_entries_from_dir(root: &Path) -> Vec<PackContentEntry> {
    fn walk(root: &Path, current: &Path, out: &mut Vec<PackContentEntry>) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                walk(root, &path, out);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            out.push(PackContentEntry {
                path: rel.to_string_lossy().replace('\\', "/"),
                size: meta.len(),
                modified_secs: modified_secs(&meta),
            });
        }
    }

    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

impl ResourcePack for DirectoryPack {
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
            self.overlays =
                resolve_directory_overlays(&self.root_dir, self.pack_meta.as_ref(), target);
        }
    }

    fn source_label(&self) -> String {
        std::fs::canonicalize(&self.root_dir)
            .unwrap_or_else(|_| self.root_dir.clone())
            .display()
            .to_string()
    }

    fn content_entries(&self) -> Vec<PackContentEntry> {
        directory_content_entries(&self.root_dir, self.target_format)
    }

    fn open(&self, relative_path: &str) -> Result<Option<Vec<u8>>, ResourceError> {
        let Some(norm) = Self::normalize_path(relative_path) else {
            return Ok(None);
        };
        for layer in self.layers() {
            let candidate = layer.join(&norm);
            match fs::read(&candidate) {
                Ok(bytes) => return Ok(Some(bytes)),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::NotFound
                            | std::io::ErrorKind::NotADirectory
                            | std::io::ErrorKind::IsADirectory
                    ) || (err.kind() == std::io::ErrorKind::PermissionDenied
                        && candidate.is_dir()) => {}
                Err(err) => {
                    return Err(ResourceError::ReadFailed {
                        pack: self.name.clone(),
                        path: relative_path.to_string(),
                        source: err,
                    })
                }
            }
        }
        Ok(None)
    }

    fn list_files(&self, prefix: &str) -> Vec<String> {
        let norm_prefix = prefix.replace('\\', "/");
        let skip_top = self.overlay_prefixes();
        let mut results = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for (index, layer) in self.layers().enumerate() {
            let skip: &[String] = if index == self.overlays.len() {
                &skip_top
            } else {
                &[]
            };
            list_layer_files(layer, &norm_prefix, skip, &mut seen, &mut results);
        }
        results
    }
}
