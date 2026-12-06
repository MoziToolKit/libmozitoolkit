//! # Auto Extrude, UV Repair & Random Noise Extrude Engine
//!
//! Provides geometric UV reconstruction for newly extruded side faces, collapsed UV detection,
//! Atlas Safe Padding Clamping, 3D Perlin / Cellular noise generators for terrain extrusion,
//! and batch whole-mesh topological analysis and feature edge crease tagging.

mod noise;
mod repair;
mod types;
mod uv;

pub use noise::{generate_extrude_heights, perlin_noise_3d};
pub use repair::process_flat_mesh_extrude_repair;
pub use types::{ExtrudeMeshOutput, ExtrudeNoiseType, ExtrudeUvMode, MeshExtrudeRepairConfig};
pub use uv::repair_extruded_side_uv;

#[cfg(test)]
mod tests {
    use super::noise::cellular_noise_3d;

    #[test]
    fn test_cellular_noise_bounds() {
        for i in 0..10 {
            let cell = cellular_noise_3d(i as f32 * 0.3, i as f32 * 0.5, 0.0, 42);
            assert!((0.0..=1.0).contains(&cell));
        }
    }
}
