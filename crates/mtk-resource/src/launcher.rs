//! Cross-DCC Minecraft launcher and game instance discovery engine.
//!
//! Supports Official Launcher, Prism Launcher, MultiMC, HMCL, PCL, Modrinth App,
//! CurseForge, and custom/isolated user directories, plus parallel JAR probing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

use crate::probe::{probe_pack, PackProbe};

pub const LAUNCHER_OFFICIAL: &str = "OFFICIAL";
pub const LAUNCHER_PRISM: &str = "PRISM";
pub const LAUNCHER_MULTIMC: &str = "MULTIMC";
pub const LAUNCHER_MODRINTH: &str = "MODRINTH";
pub const LAUNCHER_CURSEFORGE: &str = "CURSEFORGE";
pub const LAUNCHER_HMCL: &str = "HMCL";
pub const LAUNCHER_PCL: &str = "PCL";
pub const LAUNCHER_CUSTOM: &str = "CUSTOM";

pub const ISOLATION_ISOLATED: &str = "ISOLATED";
pub const ISOLATION_SHARED: &str = "SHARED";

pub const LOADER_VANILLA: &str = "vanilla";
pub const LOADER_FABRIC: &str = "fabric";
pub const LOADER_NEOFORGE: &str = "neoforge";
pub const LOADER_FORGE: &str = "forge";
pub const LOADER_QUILT: &str = "quilt";
pub const LOADER_UNKNOWN: &str = "unknown";

pub const RESOURCE_PACK_DIR_NAMES: &[&str] = &[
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

/// Probes a batch of pack/JAR paths in parallel using Rayon.
pub fn probe_packs_batch(paths: &[PathBuf]) -> Vec<PackProbe> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        paths.par_iter().map(|p| probe_pack(p)).collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        paths.iter().map(|p| probe_pack(p)).collect()
    }
}

/// Returns candidate root directories for supported launchers on the current OS.
pub fn get_default_search_roots() -> HashMap<String, Vec<PathBuf>> {
    let mut roots: HashMap<String, Vec<PathBuf>> = HashMap::new();
    roots.insert(LAUNCHER_OFFICIAL.to_string(), Vec::new());
    roots.insert(LAUNCHER_PRISM.to_string(), Vec::new());
    roots.insert(LAUNCHER_MULTIMC.to_string(), Vec::new());
    roots.insert(LAUNCHER_MODRINTH.to_string(), Vec::new());
    roots.insert(LAUNCHER_CURSEFORGE.to_string(), Vec::new());

    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default();

    #[cfg(target_os = "macos")]
    {
        let app_support = home.join("Library").join("Application Support");
        roots
            .get_mut(LAUNCHER_OFFICIAL)
            .unwrap()
            .extend([app_support.join("minecraft"), home.join(".minecraft")]);
        roots
            .get_mut(LAUNCHER_PRISM)
            .unwrap()
            .push(app_support.join("PrismLauncher"));
        roots
            .get_mut(LAUNCHER_MULTIMC)
            .unwrap()
            .push(app_support.join("MultiMC"));
        roots
            .get_mut(LAUNCHER_MODRINTH)
            .unwrap()
            .push(app_support.join("com.modrinth.theseus"));
        roots.get_mut(LAUNCHER_CURSEFORGE).unwrap().push(
            home.join("Documents")
                .join("curseforge")
                .join("minecraft")
                .join("Instances"),
        );
    }

    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        roots
            .get_mut(LAUNCHER_OFFICIAL)
            .unwrap()
            .push(appdata.join(".minecraft"));
        roots
            .get_mut(LAUNCHER_PRISM)
            .unwrap()
            .push(appdata.join("PrismLauncher"));
        roots
            .get_mut(LAUNCHER_MULTIMC)
            .unwrap()
            .push(appdata.join("MultiMC"));
        roots
            .get_mut(LAUNCHER_MODRINTH)
            .unwrap()
            .push(appdata.join("com.modrinth.theseus"));
        roots.get_mut(LAUNCHER_CURSEFORGE).unwrap().push(
            home.join("curseforge")
                .join("minecraft")
                .join("Instances"),
        );
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        roots
            .get_mut(LAUNCHER_OFFICIAL)
            .unwrap()
            .push(home.join(".minecraft"));
        roots.get_mut(LAUNCHER_PRISM).unwrap().extend([
            home.join(".local").join("share").join("PrismLauncher"),
            home.join(".var")
                .join("app")
                .join("org.prismlauncher.PrismLauncher")
                .join("data")
                .join("PrismLauncher"),
        ]);
        roots
            .get_mut(LAUNCHER_MULTIMC)
            .unwrap()
            .push(home.join(".local").join("share").join("multimc"));
        roots
            .get_mut(LAUNCHER_MODRINTH)
            .unwrap()
            .push(home.join(".local").join("share").join("com.modrinth.theseus"));
        roots.get_mut(LAUNCHER_CURSEFORGE).unwrap().push(
            home.join("curseforge")
                .join("minecraft")
                .join("Instances"),
        );
    }

    roots
}

fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        if plus_as_space && bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses `resourcePacks:[...]` from a Minecraft `options.txt` file.
pub fn parse_options_resource_packs(options_path: &Path) -> Vec<String> {
    if !options_path.is_file() {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(options_path) else {
        return Vec::new();
    };
    let content = String::from_utf8_lossy(&bytes);

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("resourcePacks:") {
            let raw_val = rest.trim();
            if let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(raw_val) {
                return arr
                    .into_iter()
                    .map(|v| match v {
                        serde_json::Value::String(s) => s,
                        other => other.to_string(),
                    })
                    .collect();
            }
            if raw_val.starts_with('[') && raw_val.ends_with(']') {
                let inner = raw_val[1..raw_val.len() - 1].trim();
                if inner.is_empty() {
                    return Vec::new();
                }
                // Simple quote-aware CSV split
                let mut items = Vec::new();
                let mut cur = String::new();
                let mut in_quotes = false;
                for ch in inner.chars() {
                    match ch {
                        '"' => in_quotes = !in_quotes,
                        ',' if !in_quotes => {
                            let item = cur.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
                            if !item.is_empty() {
                                items.push(item);
                            }
                            cur.clear();
                        }
                        _ => cur.push(ch),
                    }
                }
                let item = cur.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
                if !item.is_empty() {
                    items.push(item);
                }
                return items;
            }
        }
    }
    Vec::new()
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

fn collect_candidate_pack_dirs(game_dir: &Path, fallback_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let mut all_roots: Vec<&Path> = Vec::new();
    if game_dir.is_dir() {
        all_roots.push(game_dir);
    }
    for r in fallback_roots {
        if r.is_dir() && !all_roots.contains(&r.as_path()) {
            all_roots.push(r.as_path());
        }
    }

    for root in all_roots {
        for dname in RESOURCE_PACK_DIR_NAMES {
            let p = root.join(dname);
            if p.is_dir() {
                let resolved = p.canonicalize().unwrap_or_else(|_| p.clone());
                if seen.insert(resolved) {
                    dirs.push(p);
                }
            }
        }
    }
    dirs
}

fn is_disabled_ext(lower_name: &str) -> bool {
    lower_name.ends_with(".disabled")
        || lower_name.ends_with(".disable")
        || lower_name.ends_with(".bak")
        || lower_name.ends_with(".off")
}

fn scan_single_pack_dir(resourcepacks_dir: &Path) -> Vec<(PathBuf, bool)> {
    let mut found = Vec::new();
    if !resourcepacks_dir.is_dir() {
        return found;
    }

    for entry in sorted_dir_entries(resourcepacks_dir) {
        let Some(name_os) = entry.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let lower_name = name.to_ascii_lowercase();
        let disabled = is_disabled_ext(&lower_name);

        if entry.is_file() {
            if lower_name.ends_with(".zip") {
                found.push((entry, !disabled));
            } else if disabled && (lower_name.contains(".zip") || lower_name.ends_with(".disabled")) {
                found.push((entry, false));
            }
        } else if entry.is_dir() {
            if entry.join("pack.mcmeta").is_file() || entry.join("assets").is_dir() {
                found.push((entry, !disabled));
            } else {
                let subdirs: Vec<PathBuf> = sorted_dir_entries(&entry)
                    .into_iter()
                    .filter(|s| {
                        s.is_dir()
                            && !s
                                .file_name()
                                .map(|n| n.to_string_lossy().starts_with('.'))
                                .unwrap_or(true)
                    })
                    .collect();
                if subdirs.len() == 1 {
                    let sub = &subdirs[0];
                    if sub.join("pack.mcmeta").is_file() || sub.join("assets").is_dir() {
                        found.push((sub.clone(), !disabled));
                    }
                }
            }
        }
    }
    found
}

pub fn resolve_instance_resource_packs(
    game_dir: &Path,
    fallback_roots: &[PathBuf],
) -> Vec<DiscoveredResourcePack> {
    let pack_dirs = collect_candidate_pack_dirs(game_dir, fallback_roots);
    if pack_dirs.is_empty() {
        return Vec::new();
    }

    let mut discovered_raw: Vec<(PathBuf, bool)> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    for p_dir in &pack_dirs {
        for (p_path, initial_enabled) in scan_single_pack_dir(p_dir) {
            let key = p_path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if seen_names.insert(key) {
                discovered_raw.push((p_path, initial_enabled));
            }
        }
    }
    if discovered_raw.is_empty() {
        return Vec::new();
    }

    let mut options_file: Option<PathBuf> = None;
    let mut all_roots: Vec<&Path> = vec![game_dir];
    for r in fallback_roots {
        all_roots.push(r.as_path());
    }
    for cand in all_roots {
        if cand.is_dir() {
            let opt = cand.join("options.txt");
            if opt.is_file() {
                options_file = Some(opt);
                break;
            }
        }
    }

    let options_packs = options_file
        .as_deref()
        .map(parse_options_resource_packs)
        .unwrap_or_default();

    if !options_packs.is_empty() {
        let mut enabled_matches: Vec<(usize, DiscoveredResourcePack)> = Vec::new();
        let mut unmatched: Vec<DiscoveredResourcePack> = Vec::new();

        for (p_path, _) in discovered_raw {
            let name = p_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let stem = p_path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let lower_name = name.to_ascii_lowercase();
            let clean_name = if lower_name.ends_with(".disabled") {
                &name[..name.len() - 9]
            } else {
                &name[..]
            };
            let clean_lower = clean_name.to_ascii_lowercase();
            let stem_lower = stem.to_ascii_lowercase();

            let mut opt_idx: Option<usize> = None;
            if !lower_name.ends_with(".disabled") {
                for (idx, opt_entry) in options_packs.iter().enumerate() {
                    let clean_opt = opt_entry.strip_prefix("file/").unwrap_or(opt_entry);
                    let c1 = clean_opt.to_ascii_lowercase();
                    let c2 = percent_decode(clean_opt, true).to_ascii_lowercase();
                    let c3 = percent_decode(clean_opt, false).to_ascii_lowercase();
                    if clean_lower == c1
                        || clean_lower == c2
                        || clean_lower == c3
                        || stem_lower == c1
                        || stem_lower == c2
                        || stem_lower == c3
                    {
                        opt_idx = Some(idx);
                        break;
                    }
                }
            }

            if let Some(idx) = opt_idx {
                enabled_matches.push((
                    idx,
                    DiscoveredResourcePack {
                        path: p_path,
                        name,
                        enabled: true,
                        priority: idx as i32,
                    },
                ));
            } else {
                unmatched.push(DiscoveredResourcePack {
                    path: p_path,
                    name,
                    enabled: false,
                    priority: 9999,
                });
            }
        }

        enabled_matches.sort_by(|a, b| b.0.cmp(&a.0));
        unmatched.sort_by_key(|p| p.name.to_ascii_lowercase());
        let mut out: Vec<DiscoveredResourcePack> = enabled_matches.into_iter().map(|(_, p)| p).collect();
        out.extend(unmatched);
        return out;
    }

    let mut enabled_packs = Vec::new();
    let mut disabled_packs = Vec::new();
    for (idx, (p_path, is_en)) in discovered_raw.into_iter().enumerate() {
        let name = p_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_en {
            enabled_packs.push(DiscoveredResourcePack {
                path: p_path,
                name,
                enabled: true,
                priority: idx as i32,
            });
        } else {
            disabled_packs.push(DiscoveredResourcePack {
                path: p_path,
                name,
                enabled: false,
                priority: 9999,
            });
        }
    }
    enabled_packs.sort_by_key(|p| p.name.to_ascii_lowercase());
    disabled_packs.sort_by_key(|p| p.name.to_ascii_lowercase());
    enabled_packs.extend(disabled_packs);
    enabled_packs
}

fn scan_directory_mods(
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
        (!a.enabled)
            .cmp(&(!b.enabled))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    (mods, Vec::new())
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

fn scan_single_prism_instance(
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

    let mut mc_version = cfg_props.get("IntendedVersion").cloned().unwrap_or_default();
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
                    } else if uid.contains("fabric") {
                        loader = LOADER_FABRIC.to_string();
                    } else if uid.contains("neoforge") {
                        loader = LOADER_NEOFORGE.to_string();
                    } else if uid.contains("forge") {
                        loader = LOADER_FORGE.to_string();
                    } else if uid.contains("quilt") {
                        loader = LOADER_QUILT.to_string();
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

pub fn scan_prism_instances(root: &Path, launcher_kind: &str) -> Vec<DiscoveredInstance> {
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
        if !inst_dir.is_dir()
            || inst_dir
                .file_name()
                .map(|n| n.to_string_lossy().starts_with('.'))
                .unwrap_or(true)
        {
            continue;
        }
        if let Some(inst) = scan_single_prism_instance(
            &inst_dir,
            launcher_kind,
            Some(&client_cache),
            Some(root),
        ) {
            results.push(inst);
        }
    }
    results
}

fn detect_loader_from_version_json(v_data: &serde_json::Map<String, serde_json::Value>, ver_id: &str) -> &'static str {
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
        if lib_names.contains("neoforge") || lib_names.contains("neoforged") || ver_lower.contains("neoforge") {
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
fn scan_single_official_version_dir(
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
    let has_pcl_marker = ver_dir.join("PCL").is_dir()
        || root.map(|r| r.join("PCL.ini").is_file()).unwrap_or(false);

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
        icon_key = p_info.get("icon").and_then(|v| v.as_str()).map(String::from);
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

pub fn scan_official_instances(root: &Path) -> Vec<DiscoveredInstance> {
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
        if !ver_dir.is_dir()
            || ver_dir
                .file_name()
                .map(|n| n.to_string_lossy().starts_with('.'))
                .unwrap_or(true)
        {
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

pub fn scan_modrinth_instances(root: &Path) -> Vec<DiscoveredInstance> {
    let profiles_dir = root.join("profiles");
    if !profiles_dir.is_dir() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for p_dir in sorted_dir_entries(&profiles_dir) {
        if !p_dir.is_dir()
            || p_dir
                .file_name()
                .map(|n| n.to_string_lossy().starts_with('.'))
                .unwrap_or(true)
        {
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
            .unwrap_or(LOADER_VANILLA)
            .to_ascii_lowercase();
        let icon_key = data.get("icon").and_then(|v| v.as_str()).map(String::from);

        let loader = if raw_loader.contains("fabric") {
            LOADER_FABRIC
        } else if raw_loader.contains("neoforge") {
            LOADER_NEOFORGE
        } else if raw_loader.contains("forge") {
            LOADER_FORGE
        } else if raw_loader.contains("quilt") {
            LOADER_QUILT
        } else {
            LOADER_VANILLA
        }
        .to_string();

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

pub fn scan_curseforge_instances(instances_dir: &Path) -> Vec<DiscoveredInstance> {
    if !instances_dir.is_dir() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for inst_dir in sorted_dir_entries(instances_dir) {
        if !inst_dir.is_dir()
            || inst_dir
                .file_name()
                .map(|n| n.to_string_lossy().starts_with('.'))
                .unwrap_or(true)
        {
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
            .unwrap_or("")
            .to_ascii_lowercase();

        let loader = if raw_loader.contains("fabric") {
            LOADER_FABRIC
        } else if raw_loader.contains("neoforge") {
            LOADER_NEOFORGE
        } else if raw_loader.contains("forge") {
            LOADER_FORGE
        } else if raw_loader.contains("quilt") {
            LOADER_QUILT
        } else {
            LOADER_VANILLA
        }
        .to_string();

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

fn tag_custom_source(mut instances: Vec<DiscoveredInstance>, source_dir: &Path) -> Vec<DiscoveredInstance> {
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
        if let Some(inst) =
            scan_single_prism_instance(&path, LAUNCHER_CUSTOM, None, parent_root)
        {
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

/// Scans all standard launcher roots (or caller-provided roots) plus optional custom directories,
/// cross-references client JARs by Minecraft version, deduplicates, and returns a sorted list.
pub fn scan_all_instances(
    search_roots_override: Option<&HashMap<String, Vec<PathBuf>>>,
    custom_directories: &[PathBuf],
) -> Vec<DiscoveredInstance> {
    let default_roots;
    let roots = match search_roots_override {
        Some(r) => r,
        None => {
            default_roots = get_default_search_roots();
            &default_roots
        }
    };

    let mut found: Vec<DiscoveredInstance> = Vec::new();

    if let Some(list) = roots.get(LAUNCHER_OFFICIAL) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_official_instances(r));
            }
        }
    }
    if let Some(list) = roots.get(LAUNCHER_PRISM) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_prism_instances(r, LAUNCHER_PRISM));
            }
        }
    }
    if let Some(list) = roots.get(LAUNCHER_MULTIMC) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_prism_instances(r, LAUNCHER_MULTIMC));
            }
        }
    }
    if let Some(list) = roots.get(LAUNCHER_MODRINTH) {
        for r in list {
            if r.is_dir() {
                found.extend(scan_modrinth_instances(r));
            }
        }
    }
    if let Some(list) = roots.get(LAUNCHER_CURSEFORGE) {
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
        a.launcher_kind
            .cmp(&b.launcher_kind)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    unique
}
