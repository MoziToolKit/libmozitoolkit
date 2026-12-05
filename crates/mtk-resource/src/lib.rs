#![forbid(unsafe_code)]
//! # mtk-resource
//!
//! Minecraft resource pack virtual file system, asset identifier specification,
//! `.png.mcmeta` animation metadata parser, and vanilla `atlases/*.json` data models.

mod atlas;
pub mod banner;
mod ctm;
mod error;
mod identifier;
mod launcher;
mod meta;
mod pack;
mod probe;
pub mod skin;

pub use atlas::{AtlasCategory, AtlasDefinition, AtlasSource, UnstitchRegion};
pub use ctm::{
    extract_block_name, extract_state_axis, BlockMatch, ConnectLogic, CtmConnectPredicate,
    CtmMethod, CtmOrientationMode, CtmOverlayLayer, CtmResolvedFace, CtmRule, CtmSolver,
    CtmSymmetry, CtmTileRef, NeighborSolidLookup, NeighborTileLookup,
};
pub use error::ResourceError;
pub use identifier::{
    FilterPattern, IdentifierPattern, ResourceFilterSection, ResourceLocation, TextureKeyVariants,
};
pub use launcher::{
    default_launcher_search_roots, scan_all_instances, scan_custom_directory, DiscoveredInstance,
    DiscoveredMod, DiscoveredResourcePack, LAUNCHER_CURSEFORGE, LAUNCHER_MODRINTH,
    LAUNCHER_MULTIMC, LAUNCHER_OFFICIAL, LAUNCHER_PRISM,
};
pub use meta::{AnimationFrame, AnimationMetadata};
#[cfg(feature = "zip")]
pub use pack::ZipPack;
pub use pack::{
    DirectoryPack, DiscoveredSprite, MemoryPack, PackCompatibility, PackCompatibilityReport,
    PackFormat, PackFormatRange, PalettedPermutationSpec, PbrCompanions, ResourcePack,
    ResourcePackStack, UnstitchRegionSpec, VanillaVersionInfo, DEFAULT_CLIENT_RESOURCE_FORMAT,
};
pub use probe::{
    path_provides_vanilla_client, probe_pack, probe_packs_batch, AssetSummary, PackProbe,
};
