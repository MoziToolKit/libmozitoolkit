//! Cross-DCC Minecraft launcher and game instance discovery engine.
//!
//! Supports Official Launcher, Prism Launcher, MultiMC, HMCL, PCL, Modrinth App,
//! CurseForge, and custom/isolated user directories. Host layers supply candidate root
//! directories explicitly (environment probing belongs to host bindings).

mod curseforge;
mod custom;
mod mod_loader;
mod modrinth;
mod official;
mod packs;
mod prism;
mod types;
mod util;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub use custom::scan_custom_directory;
pub use types::{
    DiscoveredInstance, DiscoveredMod, DiscoveredResourcePack, LAUNCHER_CURSEFORGE,
    LAUNCHER_MODRINTH, LAUNCHER_MULTIMC, LAUNCHER_OFFICIAL, LAUNCHER_PRISM,
};

use curseforge::scan_curseforge_instances;
use modrinth::scan_modrinth_instances;
use official::scan_official_instances;
use prism::scan_prism_instances;

/// Scans caller-provided launcher roots plus optional custom directories,
/// cross-references client JARs by Minecraft version, deduplicates, and returns a sorted list.
pub fn scan_all_instances(
    search_roots: &HashMap<String, Vec<PathBuf>>,
    custom_directories: &[PathBuf],
) -> Vec<DiscoveredInstance> {
    let mut found: Vec<DiscoveredInstance> = Vec::new();

    if let Some(list) = search_roots.get(LAUNCHER_OFFICIAL) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_official_instances(r));
            }
        }
    }
    if let Some(list) = search_roots.get(LAUNCHER_PRISM) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_prism_instances(r, LAUNCHER_PRISM));
            }
        }
    }
    if let Some(list) = search_roots.get(LAUNCHER_MULTIMC) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_prism_instances(r, LAUNCHER_MULTIMC));
            }
        }
    }
    if let Some(list) = search_roots.get(LAUNCHER_MODRINTH) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_modrinth_instances(r));
            }
        }
    }
    if let Some(list) = search_roots.get(LAUNCHER_CURSEFORGE) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_curseforge_instances(r));
            }
        }
    }

    for c_path in custom_directories {
        if c_path.is_dir() {
            found.extend(scan_custom_directory(c_path));
        }
    }

    // Cross-reference missing client JARs by minecraft_version
    let mut version_jar_map: HashMap<String, PathBuf> = HashMap::new();
    for inst in &found {
        if let Some(ref jar) = inst.client_jar {
            if jar.is_file() && !inst.minecraft_version.is_empty() {
                version_jar_map
                    .entry(inst.minecraft_version.clone())
                    .or_insert_with(|| jar.clone());
            }
        }
    }
    for inst in &mut found {
        if inst.client_jar.is_none() {
            if let Some(jar) = version_jar_map.get(&inst.minecraft_version) {
                inst.client_jar = Some(jar.clone());
            }
        }
    }

    // Deduplicate by (resolved game_dir, name)
    let mut unique = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for inst in found {
        let resolved_dir = inst
            .game_dir
            .canonicalize()
            .unwrap_or_else(|_| inst.game_dir.clone());
        let key = format!("{}:{}", resolved_dir.to_string_lossy(), inst.name);
        if seen.insert(key) {
            unique.push(inst);
        }
    }

    unique.sort_by(|a, b| {
        a.launcher_kind.cmp(&b.launcher_kind).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    unique
}
