use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::mod_loader::{detect_loader_from_label, scan_directory_mods};
use super::packs::resolve_instance_resource_packs;
use super::types::{DiscoveredInstance, ISOLATION_ISOLATED, LOADER_VANILLA};
use super::util::{is_hidden_dir, sorted_dir_entries};

pub(super) fn scan_single_prism_instance(
    inst_dir: &Path,
    launcher_kind: &str,
    client_cache: Option<&HashMap<String, PathBuf>>,
    library_search_root: Option<&Path>,
) -> Option<DiscoveredInstance> {
    let cfg_file = inst_dir.join("instance.cfg");
    let pack_file = inst_dir.join("mmc-pack.json");
    if !cfg_file.is_file() && !pack_file.is_file() {
        return None;
    }

    let mut cfg_props: HashMap<String, String> = HashMap::new();
    if let Ok(bytes) = std::fs::read(&cfg_file) {
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                if let Some((k, v)) = trimmed.split_once('=') {
                    cfg_props.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
    }

    let dir_name = inst_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let inst_name = cfg_props
        .get("name")
        .cloned()
        .unwrap_or_else(|| dir_name.clone());
    let icon_key = cfg_props.get("iconKey").cloned();

    let mut mc_version = cfg_props
        .get("IntendedVersion")
        .cloned()
        .unwrap_or_default();
    let mut loader = LOADER_VANILLA.to_string();

    if let Ok(bytes) = std::fs::read(&pack_file) {
        if let Ok(data) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Some(components) = data.get("components").and_then(|v| v.as_array()) {
                for comp in components {
                    let uid = comp.get("uid").and_then(|v| v.as_str()).unwrap_or("");
                    let cached_ver = comp
                        .get("cachedVersion")
                        .or_else(|| comp.get("version"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if uid == "net.minecraft" {
                        if !cached_ver.is_empty() {
                            mc_version = cached_ver.to_string();
                        }
                    } else {
                        let detected = detect_loader_from_label(uid);
                        if detected != LOADER_VANILLA {
                            loader = detected.to_string();
                        }
                    }
                }
            }
        }
    }

    if mc_version.is_empty() {
        mc_version = dir_name;
    }

    let mc_dir = inst_dir.join("minecraft");
    let game_dir = if mc_dir.is_dir() {
        mc_dir
    } else {
        let dot_mc = inst_dir.join(".minecraft");
        if dot_mc.is_dir() {
            dot_mc
        } else {
            inst_dir.to_path_buf()
        }
    };

    let packs = resolve_instance_resource_packs(&game_dir, &[]);
    let empty_disabled = HashSet::new();
    let (mods, skipped_mods) = scan_directory_mods(&game_dir.join("mods"), &empty_disabled);

    let mut client_jar = client_cache.and_then(|c| c.get(&mc_version).cloned());
    if client_jar.is_none() {
        if let Some(lib_root) = library_search_root {
            let cand = lib_root
                .join("libraries")
                .join("com")
                .join("mojang")
                .join("minecraft")
                .join(&mc_version)
                .join(format!("minecraft-{}-client.jar", mc_version));
            if cand.is_file() {
                client_jar = Some(cand);
            }
        }
    }

    let mut extra = HashMap::new();
    extra.insert(
        "instance_root".to_string(),
        inst_dir.to_string_lossy().into_owned(),
    );

    Some(DiscoveredInstance {
        name: inst_name,
        launcher_kind: launcher_kind.to_string(),
        isolation_mode: ISOLATION_ISOLATED.to_string(),
        game_dir,
        minecraft_version: mc_version,
        loader,
        client_jar,
        resource_packs: packs,
        mods,
        skipped_functional_mods: skipped_mods,
        icon_key,
        extra,
        custom_source_dir: None,
    })
}

pub(super) fn scan_prism_instances(root: &Path, launcher_kind: &str) -> Vec<DiscoveredInstance> {
    let instances_dir = root.join("instances");
    if !instances_dir.is_dir() {
        return Vec::new();
    }

    let mut client_cache: HashMap<String, PathBuf> = HashMap::new();
    let mojang_lib_dir = root
        .join("libraries")
        .join("com")
        .join("mojang")
        .join("minecraft");
    if mojang_lib_dir.is_dir() {
        for ver_dir in sorted_dir_entries(&mojang_lib_dir) {
            if ver_dir.is_dir() {
                if let Some(ver_name) = ver_dir.file_name() {
                    let ver_str = ver_name.to_string_lossy().into_owned();
                    let c_jar = ver_dir.join(format!("minecraft-{}-client.jar", ver_str));
                    if c_jar.is_file() {
                        client_cache.insert(ver_str, c_jar);
                    }
                }
            }
        }
    }

    let mut results = Vec::new();
    for inst_dir in sorted_dir_entries(&instances_dir) {
        if is_hidden_dir(&inst_dir) {
            continue;
        }
        if let Some(inst) =
            scan_single_prism_instance(&inst_dir, launcher_kind, Some(&client_cache), Some(root))
        {
            results.push(inst);
        }
    }
    results
}
