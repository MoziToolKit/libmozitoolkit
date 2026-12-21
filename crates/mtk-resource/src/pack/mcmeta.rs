//! Pack version metadata (`pack.mcmeta` and Vanilla `version.json`), format ranges, overlays,
//! and compatibility checks modeled after Minecraft's `PackFormat`, `PackCompatibility`, and
//! `OverlayMetadataSection`.

use crate::identifier::ResourceFilterSection;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Default client resource-pack format used only when a stack has no Vanilla base pack with
/// `version.json` (e.g. synthetic unit-test stacks).
///
/// Value tracks `Minecraft_Source/version.json` -> `pack_version.resource_major` (26.2 = 88.0).
pub const DEFAULT_CLIENT_RESOURCE_FORMAT: PackFormat = PackFormat::of(88);

/// A Minecraft resource pack format `(major, minor)`, mirroring `PackFormat.java`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PackFormat {
    pub major: u32,
    pub minor: u32,
}

impl PackFormat {
    /// Creates a `PackFormat` with `minor = 0` (`PackFormat.of(int)`).
    pub const fn of(major: u32) -> Self {
        Self { major, minor: 0 }
    }

    /// Creates a `PackFormat` with explicit `(major, minor)`.
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major, minor }
    }

    /// Creates the upper bound covering every minor of `major` (`PackFormat.TOP_CODEC` bare int).
    pub const fn top_of(major: u32) -> Self {
        Self {
            major,
            minor: u32::MAX,
        }
    }
}

impl fmt::Display for PackFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.minor == u32::MAX {
            write!(f, "{}.*", self.major)
        } else {
            write!(f, "{}.{}", self.major, self.minor)
        }
    }
}

/// An inclusive range of supported `PackFormat` versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackFormatRange {
    pub min_inclusive: PackFormat,
    pub max_inclusive: PackFormat,
}

impl PackFormatRange {
    pub const fn new(min_inclusive: PackFormat, max_inclusive: PackFormat) -> Self {
        Self {
            min_inclusive,
            max_inclusive,
        }
    }

    pub fn contains(&self, target: PackFormat) -> bool {
        self.min_inclusive <= target && target <= self.max_inclusive
    }
}

impl fmt::Display for PackFormatRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.min_inclusive.major == self.max_inclusive.major
            && self.min_inclusive.minor == 0
            && self.max_inclusive.minor == u32::MAX
        {
            write!(f, "{}", self.min_inclusive.major)
        } else if self.min_inclusive == self.max_inclusive {
            write!(f, "{}", self.min_inclusive)
        } else {
            write!(f, "{}..{}", self.min_inclusive, self.max_inclusive)
        }
    }
}

/// Compatibility of an upper pack against the base pack's resource format (`PackCompatibility.java`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackCompatibility {
    Compatible,
    TooOld,
    TooNew,
    Unknown,
}

impl PackCompatibility {
    pub fn is_compatible(self) -> bool {
        matches!(self, Self::Compatible)
    }

    /// Evaluates `declared` against the base pack's `target` format, mirroring
    /// `PackCompatibility.forVersion`.
    pub fn for_version(declared: Option<PackFormatRange>, target: PackFormat) -> Self {
        let Some(range) = declared else {
            return Self::Unknown;
        };
        if range.max_inclusive < target {
            Self::TooOld
        } else if target < range.min_inclusive {
            Self::TooNew
        } else {
            Self::Compatible
        }
    }
}

/// Authoritative Minecraft client version metadata parsed from a base pack's `version.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VanillaVersionInfo {
    pub id: String,
    pub name: String,
    pub world_version: Option<u32>,
    pub resource_pack_format: PackFormat,
}

#[derive(Debug, Deserialize)]
struct VersionJsonFile {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    world_version: Option<u32>,
    #[serde(default)]
    pack_version: Option<VersionPackField>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum VersionPackField {
    /// Modern 1.21.9+ / 26.x object: `{ "resource_major": 88, "resource_minor": 0, ... }`
    /// or 1.18–1.21.8 object: `{ "resource": 34, "data": 48 }`.
    Object {
        resource_major: Option<u32>,
        resource_minor: Option<u32>,
        resource: Option<u32>,
    },
    /// Legacy 1.14–1.17 scalar: `"pack_version": 7`.
    Scalar(u32),
}

impl VanillaVersionInfo {
    /// Parses a Vanilla client `version.json` payload. Returns `None` if malformed or missing
    /// client resource pack format information.
    pub fn parse_json(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let parsed: VersionJsonFile = serde_json::from_slice(bytes).ok()?;
        let resource_pack_format = match parsed.pack_version? {
            VersionPackField::Object {
                resource_major: Some(major),
                resource_minor,
                ..
            } => PackFormat::new(major, resource_minor.unwrap_or(0)),
            VersionPackField::Object {
                resource: Some(major),
                ..
            } => PackFormat::of(major),
            VersionPackField::Scalar(major) => PackFormat::of(major),
            VersionPackField::Object { .. } => return None,
        };
        let id = if parsed.id.is_empty() {
            parsed.name.clone()
        } else {
            parsed.id
        };
        let name = if parsed.name.is_empty() {
            id.clone()
        } else {
            parsed.name
        };
        Some(Self {
            id,
            name,
            world_version: parsed.world_version,
            resource_pack_format,
        })
    }
}

/// The parts of `pack.mcmeta` consumed by the resource stack.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PackMetaFile {
    /// `pack` section: declares the pack's supported Minecraft resource format(s).
    #[serde(default)]
    pub pack: Option<PackSection>,
    /// `overlays`: per-version directories that shadow the pack root.
    #[serde(default)]
    pub overlays: Option<OverlayMetadata>,
    /// `filter.block`: locations this pack hides from itself and everything below it.
    #[serde(default)]
    pub filter: Option<ResourceFilterSection>,
    /// Fusion Mod `fusion` section (`overrides_folder` acts as an overlay shadowing the pack root).
    #[serde(default)]
    pub fusion: Option<FusionPackSection>,
}

/// `pack.mcmeta` -> `fusion`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FusionPackSection {
    #[serde(default)]
    pub overrides_folder: Option<String>,
}

/// `pack.mcmeta` -> `pack`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PackSection {
    #[serde(default)]
    pub min_format: Option<VersionValue>,
    #[serde(default)]
    pub max_format: Option<VersionValue>,
    #[serde(default)]
    pub pack_format: Option<u32>,
    #[serde(default)]
    pub supported_formats: Option<RangeValue>,
}

/// `pack.mcmeta` -> `overlays`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OverlayMetadata {
    #[serde(default)]
    pub entries: Vec<OverlayEntryFile>,
}

/// One overlay declaration: a directory plus the pack formats it applies to.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OverlayEntryFile {
    #[serde(default)]
    pub min_format: Option<VersionValue>,
    #[serde(default)]
    pub max_format: Option<VersionValue>,
    #[serde(default)]
    pub formats: Option<RangeValue>,
    #[serde(default)]
    pub directory: String,
}

/// A pack format, written either as `88` or as `[88, 0]`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
pub enum VersionValue {
    Major(u32),
    Pair(u32, u32),
}

impl VersionValue {
    /// Lower-bound decode (`PackFormat.BOTTOM_CODEC`): bare int `N` -> `(N, 0)`.
    fn as_bottom(self) -> PackFormat {
        match self {
            VersionValue::Major(major) => PackFormat::of(major),
            VersionValue::Pair(major, minor) => PackFormat::new(major, minor),
        }
    }

    /// Upper-bound decode (`PackFormat.TOP_CODEC`): bare int `N` -> `(N, u32::MAX)`.
    fn as_top(self) -> PackFormat {
        match self {
            VersionValue::Major(major) => PackFormat::top_of(major),
            VersionValue::Pair(major, minor) => PackFormat::new(major, minor),
        }
    }
}

/// An inclusive range of pack formats, in any shape Mojang's codec accepts.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
pub enum RangeValue {
    Single(u32),
    Pair(u32, u32),
    Bounds {
        min_inclusive: u32,
        max_inclusive: u32,
    },
}

impl RangeValue {
    fn to_format_range(self) -> PackFormatRange {
        let (min, max) = match self {
            RangeValue::Single(value) => (value, value),
            RangeValue::Pair(min, max) => (min, max),
            RangeValue::Bounds {
                min_inclusive,
                max_inclusive,
            } => (min_inclusive, max_inclusive),
        };
        PackFormatRange::new(PackFormat::of(min), PackFormat::top_of(max))
    }
}

impl PackSection {
    /// Resolves the declared supported format range, mirroring `PackFormat.IntermediaryFormat`:
    /// `min_format`/`max_format` (post-64) take precedence over `supported_formats`, which takes
    /// precedence over bare `pack_format`.
    pub fn declared_format_range(&self) -> Option<PackFormatRange> {
        match (self.min_format, self.max_format) {
            (Some(min), Some(max)) => {
                let range = PackFormatRange::new(min.as_bottom(), max.as_top());
                (range.min_inclusive <= range.max_inclusive).then_some(range)
            }
            _ => {
                if let Some(supported) = self.supported_formats {
                    let range = supported.to_format_range();
                    (range.min_inclusive <= range.max_inclusive).then_some(range)
                } else {
                    self.pack_format.map(|fmt| {
                        PackFormatRange::new(PackFormat::of(fmt), PackFormat::top_of(fmt))
                    })
                }
            }
        }
    }
}

impl OverlayEntryFile {
    /// The format range this overlay entry applies to, or `None` when it declares none.
    fn applicable_range(&self) -> Option<PackFormatRange> {
        match (self.min_format, self.max_format) {
            (Some(min), Some(max)) => {
                let range = PackFormatRange::new(min.as_bottom(), max.as_top());
                (range.min_inclusive <= range.max_inclusive).then_some(range)
            }
            (None, None) => self.formats.map(RangeValue::to_format_range),
            _ => None,
        }
    }

    /// Whether this overlay applies to `target` (the base client's resource format).
    pub fn is_applicable(&self, target: PackFormat) -> bool {
        self.applicable_range()
            .is_some_and(|range| range.contains(target))
    }
}

impl PackMetaFile {
    /// Parses a `pack.mcmeta` body. Unknown sections are ignored, as in Minecraft.
    pub fn parse_json(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        serde_json::from_slice(bytes).ok()
    }

    /// Declared supported format range from the `pack` section, if present and valid.
    pub fn declared_format_range(&self) -> Option<PackFormatRange> {
        self.pack
            .as_ref()
            .and_then(PackSection::declared_format_range)
    }

    /// Applicable overlay directories for `target`, in declaration order.
    ///
    /// [`crate::pack::source::DirectoryPack`] / `ZipPack` give later entries the higher priority
    /// (`CompositePackResources` stacks `reverse(overlays)` in front of the pack root).
    pub fn applicable_overlays(&self, target: PackFormat) -> Vec<String> {
        let mut out: Vec<String> = self
            .overlays
            .as_ref()
            .map(|overlays| {
                overlays
                    .entries
                    .iter()
                    .filter(|entry| entry.is_applicable(target))
                    .map(|entry| entry.directory.clone())
                    .filter(|directory| is_valid_overlay_dir(directory))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(folder) = self
            .fusion
            .as_ref()
            .and_then(|f| f.overrides_folder.as_deref())
        {
            if is_valid_overlay_dir(folder) && !out.iter().any(|d| d == folder) {
                out.push(folder.to_string());
            }
        }
        out
    }
}

/// Minecraft validates the directory name as `[-_a-zA-Z0-9.]+` and rejects `.`/`..` so an overlay
/// can never escape the pack root.
fn is_valid_overlay_dir(directory: &str) -> bool {
    !directory.is_empty()
        && directory != "."
        && directory != ".."
        && directory
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}
