// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]
//! # mtk-voxel-storage
//!
//! Minecraft section, sparse, and world-level voxel containers, point-cloud interchange,
//! and host-agnostic source abstractions decoupled from meshing, fluids, and texture lookup.

mod biome;
mod fingerprint;
mod point_cloud;
mod section;
mod source;
mod sparse;
mod types;
mod world;

pub use biome::SectionBiomes;
pub use fingerprint::{
    compute_bytes_xxh64, compute_sparse_state_hash, compute_sparse_state_hash_for_point_cloud,
    compute_sparse_state_hash_for_storage, FingerprintHasher, SparseBlockEntry,
};
pub use mtk_model::BlockEntityData;
pub use point_cloud::{PointCloudVoxelSource, VoxelPointCloud};
pub use section::{block_index, padded_index, SectionStorage, SECTION_SIZE};
pub use source::{ingest_from_source, VoxelReader, VoxelSource, VoxelWriter};
pub use sparse::{SparseVoxelColumns, SparseVoxelPayload};
pub use types::{CoordinateSystem, OriginAnchor, VoxelError, VoxelTransform, WeldMode};
pub use world::VoxelStorage;
