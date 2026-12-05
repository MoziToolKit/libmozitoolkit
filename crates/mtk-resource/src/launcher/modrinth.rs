use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::mod_loader::{detect_loader_from_label, scan_directory_mods};
use super::packs::resolve_instance_resource_packs;
use super::types::{DiscoveredInstance, ISOLATION_ISOLATED, LAUNCHER_MODRINTH, LOADER_VANILLA};
use super::util::{is_hidden_dir, sorted_dir_entries, verify_client_jar};

pub(super) fn scan_modrinth_instances(root: &Path) -> Vec<DiscoveredInstance> {
    let profiles_dir = root.join("profiles");
    if !profiles_dir.is_dir() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for p_dir in sorted_dir_entries(&profiles_dir) {
        if is_hidden_dir(&p_dir) {
            continue;
        }
        let p_file = p_dir.join("profile.json");
        let Ok(bytes) = std::fs::read(&p_file) else {
            continue;
        };
        let Ok(data) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let name = data
            .get("name")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| {
                p_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        let mc_ver = data
            .get("game_version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let raw_loader = data
            .get("loader")
            .and_then(|v| v.as_str())
            .unwrap_or(LOADER_VANILLA);
        let icon_key = data.get("icon").and_then(|v| v.as_str()).map(String::from);
        let loader = detect_loader_from_label(raw_loader).to_string();

        let mut disabled_mod_names: HashSet<String> = HashSet::new();
        if let Some(files) = data.get("files").and_then(|v| v.as_array()) {
            for f_entry in files {
                if f_entry.get("disabled").and_then(|v| v.as_bool()) == Some(true) {
                    if let Some(fp) = f_entry.get("path").and_then(|v| v.as_str()) {
                        if let Some(fname) = Path::new(fp).file_name() {
                            disabled_mod_names.insert(fname.to_string_lossy().to_ascii_lowercase());
                        }
                    }
                }
            }
        }

        let packs = resolve_instance_resource_packs(&p_dir, &[]);
        let (mods, skipped_mods) = scan_directory_mods(&p_dir.join("mods"), &disabled_mod_names);

        let cand = root
            .join("meta")
            .join("versions")
            .join(&mc_ver)
            .join(format!("{}.jar", mc_ver));
        let client_jar = if verify_client_jar(&cand).is_some() {
            Some(cand)
        } else {
            None
        };

        let mut extra = HashMap::new();
        extra.insert(
            "profile_dir".to_string(),
            p_dir.to_string_lossy().into_owned(),
        );

        results.push(DiscoveredInstance {
            name,
            launcher_kind: LAUNCHER_MODRINTH.to_string(),
            isolation_mode: ISOLATION_ISOLATED.to_string(),
            game_dir: p_dir,
            minecraft_version: mc_ver,
            loader,
            client_jar,
            resource_packs: packs,
            mods,
            skipped_functional_mods: skipped_mods,
            icon_key,
            extra,
            custom_source_dir: None,
        });
    }
    results
}
