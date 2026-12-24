// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]
//! # mtk-voxel
//!
//! Voxel meshing, padded apron extraction, physically-accurate fluid surface meshing,
//! smooth ambient occlusion lighting, biome color blending, world mesh assembly,
//! debug-world generation, and unknown block diagnostics.

mod appearance;
mod biome;
mod debug_world;
mod fluid;
mod mesher;
mod padded;
mod types;
mod unknown;
mod world;

pub use appearance::{
    BiomeAppearanceColors, BlockAppearance, BlockAppearanceKind, BlockAppearanceResolver,
};
pub use biome::{
    compute_mesh_biome_attributes_from_storage, get_point_column_biome, get_smoothed_column_biome,
    SmoothedBiomeColumn,
};
pub use debug_world::{
    create_debug_world_from_dir, create_debug_world_from_model_db,
    create_debug_world_from_pack_stack, create_debug_world_from_states, DEBUG_WORLD_Y,
};
pub use fluid::{
    batch_repair_fluid_uv, get_fluid_side_uvs, get_fluid_side_uvs_vec2, get_fluid_top_uvs,
    get_fluid_top_uvs_vec2, repair_mesh_fluid_uv_inplace, repair_quad_fluid_uv, FluidType,
};
pub use mesher::{sample_column_tint_color, DeltaMesher, ModelSource, SectionMesher};
pub use padded::{build_section_padded_array, get_section_padded_array, PaddedVoxelArray};
pub use types::{MesherConfig, UnknownBlockStrategy};
pub use unknown::{
    scan_unknown_blocks_in_point_cloud, scan_unknown_blocks_in_sections,
    scan_unknown_blocks_in_storage, scan_unknown_blockstates,
};
pub use world::{
    evict_chunk_from_storage, BlockEntityTextureProvider, PendingSkinRequest, RegionChunkEvictor,
    RegionCloudEditReport, RegionStreamControl, RegionStreamItem, RegionStreamTask,
    SkinResolvedCallback, TexturePrepareOutcome, TextureResolveMode, VoxelWorld,
};
