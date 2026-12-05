use std::collections::HashMap;
use std::path::PathBuf;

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
pub(super) const RESOURCE_PACK_DIR_NAMES: &[&str] = &[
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
