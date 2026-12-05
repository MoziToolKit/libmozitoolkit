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

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::probe::{probe_pack, PackProbe};

pub use custom::scan_custom_directory;

use curseforge::scan_curseforge_instances;
use modrinth::scan_modrinth_instances;
use official::scan_official_instances;
use prism::scan_prism_instances;

/// Supported launcher kind identifiers.
pub const LAUNCHER_OFFICIAL: &str = "OFFICIAL";
pub const LAUNCHER_PRISM: &str = "PRISM";
pub const LAUNCHER_MULTIMC: &str = "MULTIMC";
pub const LAUNCHER_MODRINTH: &str = "MODRINTH";
pub const LAUNCHER_CURSEFORGE: &str = "CURSEFORGE";
pub const LAUNCHER_HMCL: &str = "HMCL";
pub const LAUNCHER_PCL: &str = "PCL";
pub const LAUNCHER_CUSTOM: &str = "CUSTOM";

/// Instance directory isolation modes.
pub const ISOLATION_ISOLATED: &str = "ISOLATED";
pub const ISOLATION_SHARED: &str = "SHARED";

/// Canonical Minecraft mod-loader identifiers.
pub const LOADER_VANILLA: &str = "vanilla";
pub const LOADER_FABRIC: &str = "fabric";
pub const LOADER_NEOFORGE: &str = "neoforge";
pub const LOADER_FORGE: &str = "forge";
pub const LOADER_QUILT: &str = "quilt";
pub const LOADER_UNKNOWN: &str = "unknown";

/// Candidate directory names checked when discovering resource packs in a game directory.
const RESOURCE_PACK_DIR_NAMES: &[&str] = &[
    "resourcepacks",
    "texturepacks",
    "ResourcePacks",
    "resource_packs",
];

#[derive(Debug, Clone)]
pub struct DiscoveredResourcePack {
    pub path: PathBuf,
    pub name: String,
    pub enabled: bool,
    pub priority: i32,
}

#[derive(Debug, Clone)]
pub struct DiscoveredMod {
    pub path: PathBuf,
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct DiscoveredInstance {
    pub name: String,
    pub launcher_kind: String,
    pub isolation_mode: String,
    pub game_dir: PathBuf,
    pub minecraft_version: String,
    pub loader: String,
    pub client_jar: Option<PathBuf>,
    pub resource_packs: Vec<DiscoveredResourcePack>,
    pub mods: Vec<DiscoveredMod>,
    pub skipped_functional_mods: Vec<DiscoveredMod>,
    pub icon_key: Option<String>,
    pub extra: HashMap<String, String>,
    pub custom_source_dir: Option<PathBuf>,
}

fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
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

fn is_hidden_dir(path: &Path) -> bool {
    !path.is_dir()
        || path
            .file_name()
            .map(|n| n.to_string_lossy().starts_with('.'))
            .unwrap_or(true)
}

fn is_disabled_ext(lower_name: &str) -> bool {
    lower_name.ends_with(".disabled")
        || lower_name.ends_with(".disable")
        || lower_name.ends_with(".bak")
        || lower_name.ends_with(".off")
}

fn verify_client_jar(jar_path: &Path) -> Option<PackProbe> {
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

/// Builds the platform-specific candidate root directories for supported Minecraft launchers.
///
/// Hosts supply `home` (`$HOME` / `%USERPROFILE%`) and `appdata` (`%APPDATA%` on Windows)
/// explicitly so core crates never touch process-global environment variables.
pub fn default_launcher_search_roots(
    home: Option<&Path>,
    appdata: Option<&Path>,
) -> HashMap<String, Vec<PathBuf>> {
    let mut roots: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let home = home.unwrap_or_else(|| Path::new(""));

    #[cfg(target_os = "macos")]
    {
        let _ = appdata;
        let app_support = home.join("Library").join("Application Support");
        roots.insert(
            LAUNCHER_OFFICIAL.to_string(),
            vec![app_support.join("minecraft"), home.join(".minecraft")],
        );
        roots.insert(
            LAUNCHER_PRISM.to_string(),
            vec![app_support.join("PrismLauncher")],
        );
        roots.insert(
            LAUNCHER_MULTIMC.to_string(),
            vec![app_support.join("MultiMC")],
        );
        roots.insert(
            LAUNCHER_MODRINTH.to_string(),
            vec![app_support.join("com.modrinth.theseus")],
        );
        roots.insert(
            LAUNCHER_CURSEFORGE.to_string(),
            vec![home
                .join("Documents")
                .join("curseforge")
                .join("minecraft")
                .join("Instances")],
        );
    }

    #[cfg(target_os = "windows")]
    {
        let appdata_dir = appdata
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        roots.insert(
            LAUNCHER_OFFICIAL.to_string(),
            vec![appdata_dir.join(".minecraft")],
        );
        roots.insert(
            LAUNCHER_PRISM.to_string(),
            vec![appdata_dir.join("PrismLauncher")],
        );
        roots.insert(
            LAUNCHER_MULTIMC.to_string(),
            vec![appdata_dir.join("MultiMC")],
        );
        roots.insert(
            LAUNCHER_MODRINTH.to_string(),
            vec![appdata_dir.join("com.modrinth.theseus")],
        );
        roots.insert(
            LAUNCHER_CURSEFORGE.to_string(),
            vec![home.join("curseforge").join("minecraft").join("Instances")],
        );
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let _ = appdata;
        roots.insert(LAUNCHER_OFFICIAL.to_string(), vec![home.join(".minecraft")]);
        roots.insert(
            LAUNCHER_PRISM.to_string(),
            vec![
                home.join(".local").join("share").join("PrismLauncher"),
                home.join(".var")
                    .join("app")
                    .join("org.prismlauncher.PrismLauncher")
                    .join("data")
                    .join("PrismLauncher"),
            ],
        );
        roots.insert(
            LAUNCHER_MULTIMC.to_string(),
            vec![home.join(".local").join("share").join("multimc")],
        );
        roots.insert(
            LAUNCHER_MODRINTH.to_string(),
            vec![home
                .join(".local")
                .join("share")
                .join("com.modrinth.theseus")],
        );
        roots.insert(
            LAUNCHER_CURSEFORGE.to_string(),
            vec![home.join("curseforge").join("minecraft").join("Instances")],
        );
    }

    roots
}
