use glam::Vec3;
pub use mtk_core::{CoordinateSystem, WeldMode};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Coordinate system and origin-centering transform applied when projecting voxels to points or meshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct VoxelTransform {
    /// Target coordinate system transformation.
    pub coordinate_system: CoordinateSystem,
    /// Whether to center coordinates relative to active selection origin (bottom center).
    pub origin_centered: bool,
    /// Optional selection bounds `(min_pos, size)`: `([min_x, min_y, min_z], [size_x, size_y, size_z])`.
    pub selection_bounds: Option<([i32; 3], [i32; 3])>,
}

impl Default for VoxelTransform {
    fn default() -> Self {
        Self {
            coordinate_system: CoordinateSystem::Minecraft,
            origin_centered: true,
            selection_bounds: None,
        }
    }
}

impl VoxelTransform {
    /// Converts a 3D vertex position in Minecraft coordinates `(x, y, z)`
    /// to the configured target coordinate system, taking into account origin centering.
    #[inline]
    pub fn transform_position(&self, pos: Vec3) -> Vec3 {
        let centered = if self.origin_centered {
            if let Some((min, size)) = self.selection_bounds {
                let cx = min[0] as f32 + size[0] as f32 / 2.0;
                let by = min[1] as f32;
                let cz = min[2] as f32 + size[2] as f32 / 2.0;
                Vec3::new(pos.x - cx, pos.y - by, pos.z - cz)
            } else {
                pos
            }
        } else {
            pos
        };

        match self.coordinate_system {
            CoordinateSystem::Minecraft => centered,
            CoordinateSystem::ZUpRightHanded => {
                mtk_core::mc_world_to_z_up(centered.x, centered.y, centered.z)
            }
            CoordinateSystem::YUpRightHanded => centered,
        }
    }

    /// Converts a direction vector (normal) to the configured target coordinate system.
    /// Direction vectors are rotated/axis-swapped, but never translated by origin.
    #[inline]
    pub fn transform_direction(&self, dir: Vec3) -> Vec3 {
        match self.coordinate_system {
            CoordinateSystem::Minecraft => dir,
            CoordinateSystem::ZUpRightHanded => mtk_core::mc_world_to_z_up(dir.x, dir.y, dir.z),
            CoordinateSystem::YUpRightHanded => dir,
        }
    }
}

/// Errors that can occur during voxel storage or meshing operations.
#[derive(Debug, Error)]
pub enum VoxelError {
    #[error("Thread pool error: {0}")]
    ThreadPoolError(String),
    #[error("Coordinate out of bounds: ({0}, {1}, {2})")]
    OutOfBounds(i32, i32, i32),
    #[error("Malformed snapshot data: {0}")]
    MalformedSnapshot(String),
    #[error("Invalid point cloud data: {0}")]
    InvalidPointCloud(String),
    #[error("Missing vanilla base pack: {0}")]
    MissingVanillaBasePack(String),
    #[error("Missing assets: {0}")]
    MissingAssets(String),
    #[error("Invalid region_chunks size: {0} (must be >= 1)")]
    InvalidRegionSize(i32),
}
