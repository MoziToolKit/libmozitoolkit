use std::collections::HashSet;
use std::path::Path;

use super::types::{
    DiscoveredMod, LOADER_FABRIC, LOADER_FORGE, LOADER_NEOFORGE, LOADER_QUILT, LOADER_VANILLA,
};
use super::util::{is_disabled_ext, sorted_dir_entries};

/// Maps a raw loader label or component UID substring to a canonical loader name.
pub(super) fn detect_loader_from_label(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("fabric") {
        LOADER_FABRIC
    } else if lower.contains("neoforge") || lower.contains("neoforged") {
        LOADER_NEOFORGE
    } else if lower.contains("forge") {
        LOADER_FORGE
    } else if lower.contains("quilt") {
        LOADER_QUILT
    } else {
        LOADER_VANILLA
    }
}

pub(super) fn detect_loader_from_version_json(
    v_data: &serde_json::Map<String, serde_json::Value>,
    ver_id: &str,
) -> &'static str {
    let main_class = v_data
        .get("mainClass")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if main_class.contains("fabric") {
        return LOADER_FABRIC;
    }
    if main_class.contains("quilt") {
        return LOADER_QUILT;
    }
    if main_class.contains("neoforge") {
        return LOADER_NEOFORGE;
    }

    let mut lib_names = String::new();
    if let Some(libs) = v_data.get("libraries").and_then(|v| v.as_array()) {
        for lib in libs {
            if let Some(name) = lib.get("name").and_then(|v| v.as_str()) {
                lib_names.push(' ');
                lib_names.push_str(&name.to_ascii_lowercase());
            }
        }
    }
    let ver_lower = ver_id.to_ascii_lowercase();

    if main_class.contains("cpw.mods.bootstraplauncher") {
        if lib_names.contains("neoforge")
            || lib_names.contains("neoforged")
            || ver_lower.contains("neoforge")
        {
            return LOADER_NEOFORGE;
        }
        return LOADER_FORGE;
    }
    if main_class.contains("forge") {
        return LOADER_FORGE;
    }
    if lib_names.contains("net.fabricmc") {
        return LOADER_FABRIC;
    }
    if lib_names.contains("org.quiltmc") {
        return LOADER_QUILT;
    }
    if lib_names.contains("net.neoforged") {
        return LOADER_NEOFORGE;
    }
    if lib_names.contains("net.minecraftforge") {
        return LOADER_FORGE;
    }
    LOADER_VANILLA
}

pub(super) fn scan_directory_mods(
    mods_dir: &Path,
    disabled_mod_names: &HashSet<String>,
) -> (Vec<DiscoveredMod>, Vec<DiscoveredMod>) {
    if !mods_dir.is_dir() {
        return (Vec::new(), Vec::new());
    }
    let mut mods = Vec::new();
    for entry in sorted_dir_entries(mods_dir) {
        if !entry.is_file() {
            continue;
        }
        let Some(name_os) = entry.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let is_jar = lower.ends_with(".jar");
        let disabled_ext = is_disabled_ext(&lower);
        if !is_jar && !(disabled_ext && lower.contains(".jar")) {
            continue;
        }
        let stem_lower = entry
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let enabled = is_jar
            && !disabled_ext
            && !disabled_mod_names.contains(&lower)
            && !disabled_mod_names.contains(&stem_lower);
        mods.push(DiscoveredMod {
            path: entry,
            name,
            enabled,
        });
    }
    mods.sort_by(|a, b| {
        (!a.enabled).cmp(&(!b.enabled)).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    (mods, Vec::new())
}
