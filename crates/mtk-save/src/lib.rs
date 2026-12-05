#![forbid(unsafe_code)]
//! # mtk-save
//!
//! **mtk-save** provides high-performance Minecraft Java Edition save (Anvil MCA)
//! decoding and spatial ingestion for MoziToolKit.
//!
//! Key components:
//! - [`LevelData`]: `level.dat` metadata deserializer (classic and modern `spawn` layouts).
//! - [`RegionFile`]: Anvil `.mca` 1024-chunk location table parser, LZ4/Zlib/GZip/raw codecs, and `.mcc` external chunk reader.
//! - [`ChunkParser`]: Full Anvil 1.2–26.2 chunk decoder supporting pre-flattening (`Blocks`/`Data`/`Add` + Mojang `BlockStateData` upgrades), 1.13–1.17.1 `Level.Sections` (aligned & unaligned), and modern 1.18+ `sections`.
//! - [`SaveLoader`]: High-level bounding box slicer and dimension directory discovery engine.

mod block_entity;
mod chunk;
mod error;
mod legacy;
mod legacy_item;
mod level;
mod loader;
mod lz4;
mod map;
mod nbt;
mod plan;
mod region;
mod selection;
mod static_entity;
mod upgrade;

pub use block_entity::decode_block_entity_nbt;
pub use error::SaveError;
pub use level::LevelData;
pub use loader::{RegionBytes, SaveLoader};
pub use map::FilledMapData;
pub use plan::{PlannedExternalChunk, PlannedRegionFile, RegionSelectionPlan};
pub use selection::{
    load_yefira_selection, normalize_dimension, resolve_world_directory, YefiraSelection,
    YEFIRA_SELECTION_FILENAME,
};
pub use static_entity::decode_static_entity_nbt;
