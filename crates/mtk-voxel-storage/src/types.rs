use glam::Vec3;
pub use mtk_core::{CoordinateSystem, WeldMode};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Authoritative world-space origin anchor controlling where local `(0, 0, 0)` maps in
/// Minecraft world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum OriginAnchor {
    /// Dynamically anchor local `(0, 0, 0)` to the bottom-center of the active selection bounds:
    /// `[min_x + size_x / 2.0, min_y, min_z + size_z / 2.0]`.
    #[default]
    BoundsBottomCenter,
    /// Lock local `(0, 0, 0)` to a fixed Minecraft world coordinate `[x, y, z]`.
    /// `FixedWorld([0.0, 0.0, 0.0])` corresponds to the Minecraft world origin.
    FixedWorld([f32; 3]),
}

impl OriginAnchor {
    /// Fixed anchor at the Minecraft world origin `[0.0, 0.0, 0.0]`.
    pub const WORLD_ORIGIN: Self = Self::FixedWorld([0.0, 0.0, 0.0]);

    /// Computes the canonical bottom-center Minecraft world coordinate for selection bounds
    /// `(min_pos, size)`: `[min_x + size_x / 2.0, min_y, min_z + size_z / 2.0]`.
    #[inline]
    pub fn bounds_bottom_center(min: [i32; 3], size: [i32; 3]) -> [f32; 3] {
        [
            min[0] as f32 + size[0] as f32 / 2.0,
            min[1] as f32,
            min[2] as f32 + size[2] as f32 / 2.0,
        ]
    }

    /// Resolves this anchor into a concrete Minecraft world coordinate `[x, y, z]`.
    #[inline]
    pub fn resolve(self, selection_bounds: Option<([i32; 3], [i32; 3])>) -> [f32; 3] {
        match self {
            Self::FixedWorld(pos) => pos,
            Self::BoundsBottomCenter => selection_bounds
                .map(|(min, size)| Self::bounds_bottom_center(min, size))
                .unwrap_or([0.0, 0.0, 0.0]),
        }
    }

    /// Returns the fixed world coordinate if this anchor is `FixedWorld`, or `None` for
    /// `BoundsBottomCenter`.
    #[inline]
    pub fn fixed_world(self) -> Option<[f32; 3]> {
        match self {
            Self::FixedWorld(pos) => Some(pos),
            Self::BoundsBottomCenter => None,
        }
    }

    /// Returns `true` when this anchor is locked to a fixed Minecraft world coordinate.
    #[inline]
    pub fn is_fixed(self) -> bool {
        matches!(self, Self::FixedWorld(_))
    }

    /// Constructs an `OriginAnchor` from an optional fixed world coordinate (`None` ->
    /// `BoundsBottomCenter`, `Some(pos)` -> `FixedWorld(pos)`).
    #[inline]
    pub fn from_fixed_option(anchor: Option<[f32; 3]>) -> Self {
        match anchor {
            Some(pos) => Self::FixedWorld(pos),
            None => Self::BoundsBottomCenter,
        }
    }
}

/// Coordinate system and origin-anchor transform applied when projecting voxels to points or meshes.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct VoxelTransform {
    /// Target coordinate system transformation.
    pub coordinate_system: CoordinateSystem,
    /// Origin anchor defining what Minecraft world position maps to local `(0, 0, 0)`.
    pub origin_anchor: OriginAnchor,
    /// Optional selection bounds `(min_pos, size)`: `([min_x, min_y, min_z], [size_x, size_y, size_z])`.
    pub selection_bounds: Option<([i32; 3], [i32; 3])>,
}

impl Default for VoxelTransform {
    fn default() -> Self {
        Self {
            coordinate_system: CoordinateSystem::Minecraft,
            origin_anchor: OriginAnchor::BoundsBottomCenter,
            selection_bounds: None,
        }
    }
}

impl VoxelTransform {
    /// Resolves the active origin anchor in Minecraft world coordinates `[x, y, z]`.
    #[inline]
    pub fn resolved_anchor(&self) -> [f32; 3] {
        self.origin_anchor.resolve(self.selection_bounds)
    }

    /// Converts a 3D position in Minecraft world coordinates `(x, y, z)`
    /// to the configured target coordinate system relative to the resolved origin anchor.
    #[inline]
    pub fn transform_position(&self, pos: Vec3) -> Vec3 {
        let anchor = self.resolved_anchor();
        let shifted = Vec3::new(pos.x - anchor[0], pos.y - anchor[1], pos.z - anchor[2]);

        match self.coordinate_system {
            CoordinateSystem::Minecraft | CoordinateSystem::YUpRightHanded => shifted,
            CoordinateSystem::ZUpRightHanded => {
                mtk_core::mc_world_to_z_up(shifted.x, shifted.y, shifted.z)
            }
        }
    }

    /// Converts a 3D local position in the configured target coordinate system back to
    /// Minecraft world coordinates `(x, y, z)`.
    #[inline]
    pub fn inverse_transform_position(&self, local_pos: Vec3) -> Vec3 {
        let mc_shifted = match self.coordinate_system {
            CoordinateSystem::Minecraft | CoordinateSystem::YUpRightHanded => local_pos,
            CoordinateSystem::ZUpRightHanded => {
                mtk_core::z_up_to_mc_world(local_pos.x, local_pos.y, local_pos.z)
            }
        };
        let anchor = self.resolved_anchor();
        Vec3::new(
            mc_shifted.x + anchor[0],
            mc_shifted.y + anchor[1],
            mc_shifted.z + anchor[2],
        )
    }

    /// Converts a direction vector (normal) from Minecraft coordinates to the configured
    /// target coordinate system. Direction vectors are rotated/axis-swapped, never translated.
    #[inline]
    pub fn transform_direction(&self, dir: Vec3) -> Vec3 {
        match self.coordinate_system {
            CoordinateSystem::Minecraft | CoordinateSystem::YUpRightHanded => dir,
            CoordinateSystem::ZUpRightHanded => mtk_core::mc_world_to_z_up(dir.x, dir.y, dir.z),
        }
    }

    /// Converts a direction vector from the configured target coordinate system back to
    /// Minecraft coordinates.
    #[inline]
    pub fn inverse_transform_direction(&self, dir: Vec3) -> Vec3 {
        match self.coordinate_system {
            CoordinateSystem::Minecraft | CoordinateSystem::YUpRightHanded => dir,
            CoordinateSystem::ZUpRightHanded => mtk_core::z_up_to_mc_world(dir.x, dir.y, dir.z),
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
