use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::mod_loader::{detect_loader_from_label, scan_directory_mods};
use super::packs::resolve_instance_resource_packs;
use super::types::{DiscoveredInstance, ISOLATION_ISOLATED, LAUNCHER_CURSEFORGE};
use super::util::{is_hidden_dir, sorted_dir_entries};

pub(super) fn scan_curseforge_instances(instances_dir: &Path) -> Vec<DiscoveredInstance> {
    if !instances_dir.is_dir() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for inst_dir in sorted_dir_entries(instances_dir) {
        if is_hidden_dir(&inst_dir) {
            continue;
        }
        let manifest_file = inst_dir.join("minecraftinstance.json");
        let Ok(bytes) = std::fs::read(&manifest_file) else {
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
                inst_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        let mc_ver = data
            .get("gameVersion")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let raw_loader = data
            .get("baseModLoader")
            .and_then(|v| v.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let loader = detect_loader_from_label(raw_loader).to_string();

        let packs = resolve_instance_resource_packs(&inst_dir, &[]);
        let empty_disabled = HashSet::new();
        let (mods, skipped_mods) = scan_directory_mods(&inst_dir.join("mods"), &empty_disabled);

        let mut extra = HashMap::new();
        extra.insert(
            "instance_dir".to_string(),
            inst_dir.to_string_lossy().into_owned(),
        );

        results.push(DiscoveredInstance {
            name,
            launcher_kind: LAUNCHER_CURSEFORGE.to_string(),
            isolation_mode: ISOLATION_ISOLATED.to_string(),
            game_dir: inst_dir,
            minecraft_version: mc_ver,
            loader,
            client_jar: None,
            resource_packs: packs,
            mods,
            skipped_functional_mods: skipped_mods,
            icon_key: None,
            extra,
            custom_source_dir: None,
        });
    }
    results
}
