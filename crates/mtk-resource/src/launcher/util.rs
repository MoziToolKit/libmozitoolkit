use std::path::{Path, PathBuf};

use crate::probe::{probe_pack, PackProbe};

pub(super) fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort_by_key(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    });
    entries
}

pub(super) fn is_hidden_dir(path: &Path) -> bool {
    !path.is_dir()
        || path
            .file_name()
            .map(|n| n.to_string_lossy().starts_with('.'))
            .unwrap_or(true)
}

pub(super) fn is_disabled_ext(lower_name: &str) -> bool {
    lower_name.ends_with(".disabled")
        || lower_name.ends_with(".disable")
        || lower_name.ends_with(".bak")
        || lower_name.ends_with(".off")
}

pub(super) fn verify_client_jar(jar_path: &Path) -> Option<PackProbe> {
    if !jar_path.is_file() {
        return None;
    }
    let probe = probe_pack(jar_path);
    if probe.kind == "VANILLA_CLIENT" {
        Some(probe)
    } else {
        None
    }
}
