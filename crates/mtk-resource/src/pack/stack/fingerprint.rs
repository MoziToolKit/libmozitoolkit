use std::path::Path;

use xxhash_rust::xxh64::Xxh64;

use crate::pack::mcmeta::{PackFormat, DEFAULT_CLIENT_RESOURCE_FORMAT};
use crate::pack::source::{
    detect_vanilla_version_from_path, directory_content_entries, modified_secs, PackContentEntry,
};

use super::ResourcePackStack;

/// Domain separator: bump when the fingerprint's meaning changes, so old caches stop matching.
const FINGERPRINT_DOMAIN: &str = "mtk_pack_fp_v2";

impl ResourcePackStack {
    /// Computes the stack fingerprint that keys the asset cache.
    pub fn compute_stack_fingerprint(&self) -> String {
        let mut hasher = Xxh64::new(0);
        hasher.update(FINGERPRINT_DOMAIN.as_bytes());
        hasher.update(&(self.packs.len() as u64).to_le_bytes());
        for pack in &self.packs {
            hash_pack_content(&mut hasher, &pack.source_label(), pack.content_entries());
        }
        format!("mtk_fp_{:016x}", hasher.digest())
    }

    /// Computes the same fingerprint from pack paths, without building a stack.
    pub fn compute_fingerprint_from_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> String {
        let paths: Vec<&str> = paths.into_iter().collect();
        let canonical_paths: Vec<std::path::PathBuf> = paths
            .iter()
            .map(|p| {
                let resolved = Path::new(p);
                std::fs::canonicalize(resolved).unwrap_or_else(|_| resolved.to_path_buf())
            })
            .collect();
        let target_format = canonical_paths
            .iter()
            .rev()
            .find_map(|p| detect_vanilla_version_from_path(p).map(|v| v.resource_pack_format))
            .unwrap_or(DEFAULT_CLIENT_RESOURCE_FORMAT);

        let mut hasher = Xxh64::new(0);
        hasher.update(FINGERPRINT_DOMAIN.as_bytes());
        hasher.update(&(canonical_paths.len() as u64).to_le_bytes());
        for canonical in &canonical_paths {
            let label = canonical.display().to_string();
            hash_pack_content(
                &mut hasher,
                &label,
                content_entries_from_path(canonical, target_format),
            );
        }
        format!("mtk_fp_{:016x}", hasher.digest())
    }
}

fn content_entries_from_path(path: &Path, target_format: PackFormat) -> Vec<PackContentEntry> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if meta.is_file() {
        return vec![PackContentEntry {
            path: String::new(),
            size: meta.len(),
            modified_secs: modified_secs(&meta),
        }];
    }
    if !meta.is_dir() {
        return Vec::new();
    }
    directory_content_entries(path, target_format)
}

fn hash_pack_content(hasher: &mut Xxh64, label: &str, mut entries: Vec<PackContentEntry>) {
    hasher.update(&(label.len() as u64).to_le_bytes());
    hasher.update(label.as_bytes());
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    hasher.update(&(entries.len() as u64).to_le_bytes());
    for entry in entries {
        hasher.update(&(entry.path.len() as u64).to_le_bytes());
        hasher.update(entry.path.as_bytes());
        hasher.update(&entry.size.to_le_bytes());
        hasher.update(&entry.modified_secs.to_le_bytes());
    }
}
