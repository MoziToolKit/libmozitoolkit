// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]

extern crate alloc;

// Private internal modules
mod attributes;
pub mod constants;
mod direction;
mod extrude;
mod geometry;
mod map_colors;
mod mesh;
mod path;
mod polygon;
mod profile;
mod progress;
mod random;
mod subdivide;
pub mod threading;
mod uv;

// 1. Mesh Attributes & Schema
pub use attributes::{
    constants as attribute_constants, AttributeData, AttributeDomain, FaceAttributes,
    MeshAttribute, MESH_ATTRIBUTE_SPECS, RETIRED_MESH_ATTRIBUTES,
};

// 2. Topology & Direction
pub use direction::{DirMask, Direction};

// 3. Extrusion & Side UV Repair
pub use extrude::{
    generate_extrude_heights, perlin_noise_3d, process_flat_mesh_extrude_repair,
    repair_extruded_side_uv, ExtrudeMeshOutput, ExtrudeNoiseType, ExtrudeUvMode,
    MeshExtrudeRepairConfig,
};

// 4. Geometry & Math
pub use geometry::{
    derive_quad_face_tangents, mc_rotation_to_z_up, mc_scale_to_z_up, mc_world_to_z_up,
    quantize_normal, z_up_rotation_to_mc, z_up_scale_to_mc, z_up_to_mc_world, Aabb2d,
    CoordinateSystem, Quad, WeldMode, MC_TO_Z_UP_BASIS, Z_UP_TO_MC_BASIS,
};

// 5. Mesh Data & Topology Analysis
pub use map_colors::{
    decode_map_color_rgba, decode_map_colors_to_rgba, MAP_DIMENSION, MAP_PIXEL_COUNT,
    MAP_RGBA8_BYTE_LEN,
};
pub use mesh::{
    analyze_hard_edges, greedy_mesh_2d_mask, greedy_mesh_2d_values, greedy_span_1d, GreedyRect,
    MeshData, UvLayout,
};
pub use path::canonicalize_host_path;
pub use polygon::FlatPolygonMesh;

// 6. Profiling & Diagnostics
pub use profile::{ExecutionProfile, ExecutionProfiler, StageSpan};

// 7. Progress Reporting
pub use progress::{ProgressCallback, ProgressReport, ProgressThrottler};

// 8. Minecraft Coordinate Seed & Random Offset
pub use random::{
    determine_block_offset_type, get_block_offset, mc_coordinate_seed, JavaRandom, OffsetType,
};

/// Serializes a `HashMap` with its entries ordered by key.
///
/// `HashMap` iteration order is randomized for every map instance, so serializing one directly
/// makes two bakes of the same input produce different payloads. Sorting here keeps lookups O(1)
/// in memory, and emitting a map (rather than a sequence of pairs) keeps the wire shape identical
/// to a plain `HashMap`, so already-written packages still deserialize.
#[cfg(feature = "serde")]
pub fn serialize_sorted_map<K, V, H, S>(
    map: &std::collections::HashMap<K, V, H>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    K: Ord + serde::Serialize,
    V: serde::Serialize,
    H: std::hash::BuildHasher,
    S: serde::Serializer,
{
    use serde::ser::SerializeMap;

    let mut entries: Vec<(&K, &V)> = map.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut ser = serializer.serialize_map(Some(entries.len()))?;
    for (key, value) in entries {
        ser.serialize_entry(key, value)?;
    }
    ser.end()
}

// 9. Adaptive Pixel Subdivision & Splitting
pub use subdivide::{
    adaptive_pixel_split_mesh, adaptive_pixel_split_mesh_profiled, calculate_face_target_grid,
    calculate_pixel_grid_cut_factors, slice_face_by_pixel_grid,
};

// 10. UV Geometry & Analysis
pub use uv::{
    calculate_uv_area, get_uv_bounds, get_uv_center, is_uv_collapsed, scale_mesh_uvs_inplace,
    scale_uv,
};

// Re-export glam types for convenience
pub use glam::{IVec3, Vec2, Vec3};
