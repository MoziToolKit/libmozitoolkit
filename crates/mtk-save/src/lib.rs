// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! # mtk-save
//!
//! Pure-Rust Minecraft Java Edition Anvil world save parser.
//!
//! Reads world metadata (`level.dat`), binary `.mca` region containers, NBT payloads,
//! LZ4 (`CompressionType = 4`) and Zlib/Gzip chunk streams, pre-flattening chunks,
//! block/static entities, and filled maps into [`mtk_voxel_storage::VoxelStorage`] without
//! external runtime dependencies or host-coupled side effects.

mod entities;
mod error;
mod format;
mod legacy;
mod loader;
mod nbt;

pub use entities::{decode_block_entity_nbt, decode_static_entity_nbt, FilledMapData};
pub use error::SaveError;
pub use format::{LevelData, PlayerLocation};
pub use loader::{
    load_yefira_selection, normalize_dimension, resolve_world_directory, LoadedChunkWindow,
    PlannedExternalChunk, PlannedRegionFile, RegionBytes, RegionSelectionPlan, SaveBoxStreamLoader,
    SaveLoader, YefiraSelection, YEFIRA_SELECTION_FILENAME,
};
