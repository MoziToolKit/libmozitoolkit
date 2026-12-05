use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::curseforge::scan_curseforge_instances;
use super::mod_loader::scan_directory_mods;
use super::modrinth::scan_modrinth_instances;
use super::official::{scan_official_instances, scan_single_official_version_dir};
use super::packs::resolve_instance_resource_packs;
use super::prism::scan_single_prism_instance;
use super::types::{DiscoveredInstance, ISOLATION_ISOLATED, LAUNCHER_CUSTOM, LOADER_UNKNOWN};
use super::util::sorted_dir_entries;

fn tag_custom_source(
    mut instances: Vec<DiscoveredInstance>,
    source_dir: &Path,
) -> Vec<DiscoveredInstance> {
    for inst in &mut instances {
        inst.custom_source_dir = Some(source_dir.to_path_buf());
    }
    instances
}

fn looks_like_single_version_dir(path: &Path) -> bool {
    if path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().eq_ignore_ascii_case("versions"))
        .unwrap_or(false)
    {
        return true;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if path.join(format!("{}.json", name)).is_file() || path.join(format!("{}.jar", name)).is_file()
    {
        return true;
    }
    path.join("PCL").is_dir()
        || path.join(".hmcl").exists()
        || path.join("hmclversion.cfg").is_file()
}

/// Intelligently inspects a user-supplied directory and identifies Minecraft instances.
pub fn scan_custom_directory(target_path: &Path) -> Vec<DiscoveredInstance> {
    let path = target_path
        .canonicalize()
        .unwrap_or_else(|_| target_path.to_path_buf());
    if !path.is_dir() {
        return Vec::new();
    }

    // 1. Prism instance
    if path.join("instance.cfg").is_file() || path.join("mmc-pack.json").is_file() {
        let parent_root = if path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n == "instances")
            .unwrap_or(false)
        {
            path.parent().and_then(|p| p.parent())
        } else {
            path.parent()
        };
        if let Some(inst) = scan_single_prism_instance(&path, LAUNCHER_CUSTOM, None, parent_root) {
            return tag_custom_source(vec![inst], &path);
        }
    }

    // 2. Modrinth profile
    if path.join("profile.json").is_file() {
        if let Some(root) = path.parent().and_then(|p| p.parent()) {
            let matching: Vec<DiscoveredInstance> = scan_modrinth_instances(root)
                .into_iter()
                .filter(|i| i.game_dir == path)
                .collect();
            if !matching.is_empty() {
                return tag_custom_source(matching, &path);
            }
        }
    }

    // 3. CurseForge instance
    if path.join("minecraftinstance.json").is_file() {
        if let Some(parent) = path.parent() {
            let matching: Vec<DiscoveredInstance> = scan_curseforge_instances(parent)
                .into_iter()
                .filter(|i| i.game_dir == path)
                .collect();
            if !matching.is_empty() {
                return tag_custom_source(matching, &path);
            }
        }
    }

    // 4. versions/ or .minecraft/versions/ or versions dir itself
    if path.join("versions").is_dir() {
        let found = scan_official_instances(&path);
        if !found.is_empty() {
            return tag_custom_source(found, &path);
        }
    }
    if path.join(".minecraft").join("versions").is_dir() {
        let found = scan_official_instances(&path.join(".minecraft"));
        if !found.is_empty() {
            return tag_custom_source(found, &path);
        }
    }
    if path
        .file_name()
        .map(|n| n.to_string_lossy().eq_ignore_ascii_case("versions"))
        .unwrap_or(false)
    {
        if let Some(parent) = path.parent() {
            let found = scan_official_instances(parent);
            if !found.is_empty() {
                return tag_custom_source(found, &path);
            }
        }
    }

    // 5. Single isolated version dir
    if looks_like_single_version_dir(&path) {
        let versions_dir = path.parent().filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().eq_ignore_ascii_case("versions"))
                .unwrap_or(false)
        });
        let mc_root = versions_dir.and_then(|v| v.parent());
        if let Some(inst) = scan_single_official_version_dir(
            &path,
            mc_root,
            versions_dir,
            None,
            None,
            None,
            None,
            true,
        ) {
            return tag_custom_source(vec![inst], &path);
        }
    }

    // 6. Nested *.minecraft/versions dirs
    let mut nested_found = Vec::new();
    for child in sorted_dir_entries(&path) {
        if !child.is_dir() {
            continue;
        }
        let cname = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if cname.starts_with('.') || !child.join("versions").is_dir() {
            continue;
        }
        if cname.to_ascii_lowercase().ends_with(".minecraft")
            || child.join("PCL.ini").is_file()
            || child.join("launcher_profiles.json").is_file()
        {
            nested_found.extend(scan_official_instances(&child));
        }
    }
    if !nested_found.is_empty() {
        return tag_custom_source(nested_found, &path);
    }

    // 7. Generic isolated folder with packs/mods/saves
    let packs = resolve_instance_resource_packs(&path, &[]);
    let empty_disabled = HashSet::new();
    let (mods, skipped_mods) = scan_directory_mods(&path.join("mods"), &empty_disabled);
    if !packs.is_empty() || !mods.is_empty() || path.join("saves").is_dir() {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return tag_custom_source(
            vec![DiscoveredInstance {
                name,
                launcher_kind: LAUNCHER_CUSTOM.to_string(),
                isolation_mode: ISOLATION_ISOLATED.to_string(),
                game_dir: path.clone(),
                minecraft_version: "custom".to_string(),
                loader: LOADER_UNKNOWN.to_string(),
                client_jar: None,
                resource_packs: packs,
                mods,
                skipped_functional_mods: skipped_mods,
                icon_key: None,
                extra: HashMap::new(),
                custom_source_dir: None,
            }],
            &path,
        );
    }

    Vec::new()
}
