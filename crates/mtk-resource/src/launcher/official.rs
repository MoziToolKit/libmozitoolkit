use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::probe::PackProbe;

use super::mod_loader::{detect_loader_from_version_json, scan_directory_mods};
use super::packs::resolve_instance_resource_packs;
use super::types::{
    DiscoveredInstance, DiscoveredMod, DiscoveredResourcePack, ISOLATION_ISOLATED,
    ISOLATION_SHARED, LAUNCHER_HMCL, LAUNCHER_OFFICIAL, LAUNCHER_PCL, LOADER_VANILLA,
};
use super::util::{is_hidden_dir, sorted_dir_entries, verify_client_jar};

fn resolve_version_client_jar(
    ver_dir: &Path,
    ver_id: &str,
    versions_dir: Option<&Path>,
    inherits_from: Option<&str>,
    jar_id: Option<&str>,
) -> (Option<PathBuf>, Option<PackProbe>) {
    let mut candidates: Vec<PathBuf> = vec![ver_dir.join(format!("{}.jar", ver_id))];
    if let Some(vdir) = versions_dir {
        if vdir.is_dir() {
            if let Some(jid) = jar_id {
                candidates.push(vdir.join(jid).join(format!("{}.jar", jid)));
            }
            if let Some(inh) = inherits_from {
                candidates.push(vdir.join(inh).join(format!("{}.jar", inh)));
            }
        }
    }

    let mut seen: HashSet<PathBuf> = HashSet::new();
    for cand in candidates {
        if !seen.insert(cand.clone()) {
            continue;
        }
        if let Some(probe) = verify_client_jar(&cand) {
            return (Some(cand), Some(probe));
        }
    }

    for entry in sorted_dir_entries(ver_dir) {
        if entry.is_file()
            && entry
                .extension()
                .map(|e| e.to_string_lossy().eq_ignore_ascii_case("jar"))
                .unwrap_or(false)
            && !seen.contains(&entry)
        {
            if let Some(probe) = verify_client_jar(&entry) {
                return (Some(entry), Some(probe));
            }
        }
    }
    (None, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scan_single_official_version_dir(
    ver_dir: &Path,
    root: Option<&Path>,
    versions_dir: Option<&Path>,
    profiles_by_version: Option<&HashMap<String, serde_json::Value>>,
    global_packs: Option<&[DiscoveredResourcePack]>,
    global_mods: Option<&[DiscoveredMod]>,
    global_skipped_mods: Option<&[DiscoveredMod]>,
    force_isolated: bool,
) -> Option<DiscoveredInstance> {
    if !ver_dir.is_dir() {
        return None;
    }
    let ver_id = ver_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut ver_json_file = ver_dir.join(format!("{}.json", ver_id));
    if !ver_json_file.is_file() {
        const SKIP_JSONS: &[&str] = &[
            "usercache.json",
            "usernamecache.json",
            "irisupdateinfo.json",
            "patchouli_data.json",
            "launcher_profiles.json",
            "profile.json",
            "minecraftinstance.json",
            "mmc-pack.json",
        ];
        for cand in sorted_dir_entries(ver_dir) {
            if !cand.is_file() {
                continue;
            }
            let lower = cand
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !lower.ends_with(".json") || SKIP_JSONS.contains(&lower.as_str()) {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&cand) {
                if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes) {
                    if map.contains_key("mainClass") || map.contains_key("inheritsFrom") {
                        ver_json_file = cand;
                        break;
                    }
                }
            }
        }
    }

    let mut loader = LOADER_VANILLA.to_string();
    let mut mc_version = ver_id.clone();
    let mut inherits_from: Option<String> = None;
    let mut jar_id: Option<String> = None;

    if ver_json_file.is_file() {
        if let Ok(bytes) = std::fs::read(&ver_json_file) {
            if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes) {
                inherits_from = map
                    .get("inheritsFrom")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                jar_id = map.get("jar").and_then(|v| v.as_str()).map(String::from);
                loader = detect_loader_from_version_json(&map, &ver_id).to_string();
            }
        }
    }

    if let Some(ref inh) = inherits_from {
        mc_version = inh.clone();
    }

    let mut is_isolated = force_isolated;
    let mut launcher_kind = LAUNCHER_OFFICIAL.to_string();
    let effective_root = match root {
        Some(r) if r.is_dir() => r,
        _ => ver_dir,
    };
    let mut game_dir = if force_isolated {
        ver_dir.to_path_buf()
    } else {
        effective_root.to_path_buf()
    };

    let has_isolated_mods = ver_dir.join("mods").is_dir();
    let has_isolated_packs = ver_dir.join("resourcepacks").is_dir();
    let has_isolated_saves = ver_dir.join("saves").is_dir();
    let has_hmcl_marker =
        ver_dir.join(".hmcl").exists() || ver_dir.join("hmclversion.cfg").is_file();
    let has_pcl_marker =
        ver_dir.join("PCL").is_dir() || root.map(|r| r.join("PCL.ini").is_file()).unwrap_or(false);

    if has_hmcl_marker
        || has_pcl_marker
        || has_isolated_mods
        || has_isolated_packs
        || has_isolated_saves
    {
        is_isolated = true;
        game_dir = ver_dir.to_path_buf();
        if has_hmcl_marker {
            launcher_kind = LAUNCHER_HMCL.to_string();
        } else if has_pcl_marker {
            launcher_kind = LAUNCHER_PCL.to_string();
        }
    }

    let mut inst_name = ver_id.clone();
    let mut icon_key: Option<String> = None;
    if let Some(p_info) = profiles_by_version.and_then(|m| m.get(&ver_id)) {
        if let Some(n) = p_info.get("name").and_then(|v| v.as_str()) {
            inst_name = n.to_string();
        }
        icon_key = p_info
            .get("icon")
            .and_then(|v| v.as_str())
            .map(String::from);
        if let Some(cdir) = p_info.get("gameDir").and_then(|v| v.as_str()) {
            let p = PathBuf::from(cdir);
            if p.is_dir() {
                game_dir = p;
                is_isolated = true;
            }
        }
    }

    let empty_disabled = HashSet::new();
    let fallback_roots: Vec<PathBuf> = match root {
        Some(r) if r.is_dir() && r != game_dir.as_path() => vec![r.to_path_buf()],
        _ => Vec::new(),
    };

    let (packs, mods, skipped_mods, isolation_mode) = if is_isolated {
        let p = resolve_instance_resource_packs(&game_dir, &fallback_roots);
        let (mut m, mut sm) = scan_directory_mods(&game_dir.join("mods"), &empty_disabled);
        if m.is_empty() && !game_dir.join("mods").is_dir() {
            if let Some(r) = root {
                if r.join("mods").is_dir() {
                    let (rm, rsm) = scan_directory_mods(&r.join("mods"), &empty_disabled);
                    m = rm;
                    sm = rsm;
                }
            }
        }
        (p, m, sm, ISOLATION_ISOLATED.to_string())
    } else {
        let p = global_packs
            .map(|s| s.to_vec())
            .unwrap_or_else(|| resolve_instance_resource_packs(effective_root, &[]));
        let (m, sm) = match global_mods {
            Some(gm) => (
                gm.to_vec(),
                global_skipped_mods.map(|s| s.to_vec()).unwrap_or_default(),
            ),
            None => scan_directory_mods(&effective_root.join("mods"), &empty_disabled),
        };
        (p, m, sm, ISOLATION_SHARED.to_string())
    };

    let (client_jar, jar_probe) = resolve_version_client_jar(
        ver_dir,
        &ver_id,
        versions_dir,
        inherits_from.as_deref(),
        jar_id.as_deref(),
    );

    if inherits_from.is_none() {
        if let Some(probe) = jar_probe {
            if let Some(v) = probe.details.get("mc_version").and_then(|v| v.as_str()) {
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    mc_version = trimmed.to_string();
                }
            }
        }
    }

    let mut extra = HashMap::new();
    extra.insert("version_id".to_string(), ver_id);
    if let Some(vdir) = versions_dir {
        extra.insert(
            "versions_dir".to_string(),
            vdir.to_string_lossy().into_owned(),
        );
    }

    Some(DiscoveredInstance {
        name: inst_name,
        launcher_kind,
        isolation_mode,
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

pub(super) fn scan_official_instances(root: &Path) -> Vec<DiscoveredInstance> {
    if !root.is_dir() {
        return Vec::new();
    }
    let versions_dir = root.join("versions");
    if !versions_dir.is_dir() {
        return Vec::new();
    }

    let mut profiles_by_version: HashMap<String, serde_json::Value> = HashMap::new();
    let profiles_file = root.join("launcher_profiles.json");
    if let Ok(bytes) = std::fs::read(&profiles_file) {
        if let Ok(data) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Some(profiles) = data.get("profiles").and_then(|v| v.as_object()) {
                for (_, p_info) in profiles {
                    if let Some(last_ver) = p_info.get("lastVersionId").and_then(|v| v.as_str()) {
                        profiles_by_version.insert(last_ver.to_string(), p_info.clone());
                    }
                }
            }
        }
    }

    let global_packs = resolve_instance_resource_packs(root, &[]);
    let empty_disabled = HashSet::new();
    let (global_mods, global_skipped_mods) =
        scan_directory_mods(&root.join("mods"), &empty_disabled);

    let mut results = Vec::new();
    for ver_dir in sorted_dir_entries(&versions_dir) {
        if is_hidden_dir(&ver_dir) {
            continue;
        }
        if let Some(inst) = scan_single_official_version_dir(
            &ver_dir,
            Some(root),
            Some(&versions_dir),
            Some(&profiles_by_version),
            Some(&global_packs),
            Some(&global_mods),
            Some(&global_skipped_mods),
            false,
        ) {
            results.push(inst);
        }
    }
    results
}
