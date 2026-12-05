use glam::Vec3;
pub use mtk_core::{CoordinateSystem, WeldMode};
use mtk_resource::CtmSolver;
use mtk_texture::AtlasAddressMap;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use thiserror::Error;

/// Strategy for handling unknown blocks (blocks without models or textures in model_db/atlas).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum UnknownBlockStrategy {
    /// Emit a 6-faced unit cube with the mozi:fallback checkerboard texture (default).
    #[default]
    FallbackCube,
    /// Completely skip geometry for unknown blocks (treat as air).
    IgnoreAsAir,
}

/// Configuration options for the voxel section and world mesher.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct MesherConfig {
    /// Target coordinate system transformation.
    pub coordinate_system: CoordinateSystem,
    /// Whether to center local geometry relative to active selection origin (bottom center).
    pub origin_centered: bool,
    /// Vertex welding strategy applied during section meshing and world assembly.
    pub weld_mode: WeldMode,
    /// Optional selection bounds `(min_pos, size)`: `([min_x, min_y, min_z], [size_x, size_y, size_z])`.
    pub selection_bounds: Option<([i32; 3], [i32; 3])>,
    /// Whether to calculate 4-corner ambient occlusion on faces.
    pub enable_ao: bool,
    /// Whether internal overlapping faces of complex non-cube models are clipped.
    pub exclude_hidden_volume: bool,
    /// Whether to calculate fluid top and side surfaces.
    pub mesh_fluids: bool,
    /// Optional CTM rule solver for connected textures.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub ctm_solver: Option<Arc<CtmSolver>>,
    /// Optional Atlas address map for UV remapping and material slotting.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub atlas_address_map: Option<Arc<AtlasAddressMap>>,
    /// Optional BiomeResolver for foliage, grass, and water tinting.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub biome_resolver: Option<Arc<mtk_material::BiomeResolver>>,
    /// Optional resident vanilla colormaps for foliage, grass, and dry foliage sampling.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub colormaps: Option<Arc<mtk_material::VanillaColormaps>>,
    /// Optional custom material/texture alias map.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub custom_aliases: Option<Arc<std::collections::HashMap<String, Vec<String>>>>,
    /// Optional painting variant definitions (`variant_id -> (width, height, asset_id)`) loaded from `.mtkcache`.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub painting_variants: Option<Arc<std::collections::HashMap<String, (u8, u8, String)>>>,
    /// Whether to enable vanilla alternate block models (deterministic random rotation for dirt, stone, sand, etc.).
    pub enable_alternate_blocks: bool,
    /// Whether to enable deterministic position offsets for plants (flowers, tall grass, roots, etc.).
    pub enable_random_offsets: bool,
    /// Whether to route animated textures (water, lava, fire, etc.) to dedicated animated atlas chunks.
    pub enable_animated_textures: bool,
    /// Strategy for handling unknown blocks lacking both models and textures.
    pub unknown_block_strategy: UnknownBlockStrategy,
    /// Whether to enable smooth biome blending across quad face corners.
    pub smooth_biome_blend: bool,
    /// Whether to merge adjacent coplanar cubic and flat fluid faces with identical shading, tint, and AO attributes.
    pub enable_greedy_meshing: bool,
}

impl Default for MesherConfig {
    fn default() -> Self {
        Self {
            coordinate_system: CoordinateSystem::Minecraft,
            origin_centered: true,
            weld_mode: WeldMode::Manifold,
            selection_bounds: None,
            enable_ao: true,
            exclude_hidden_volume: true,
            mesh_fluids: true,
            ctm_solver: None,
            atlas_address_map: None,
            biome_resolver: None,
            colormaps: None,
            custom_aliases: None,
            painting_variants: None,
            enable_alternate_blocks: true,
            enable_random_offsets: true,
            enable_animated_textures: true,
            unknown_block_strategy: UnknownBlockStrategy::FallbackCube,
            smooth_biome_blend: true,
            enable_greedy_meshing: true,
        }
    }
}

impl MesherConfig {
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

    /// Returns `true` when all geometry- and shading-affecting meshing options match `other`.
    ///
    /// Ignores runtime `selection_bounds` and heavy asset-table pointers, serving as the SSOT
    /// predicate for whether cached section meshes can be reused by incremental region rebuilds.
    pub fn meshing_options_equal(&self, other: &Self) -> bool {
        self.coordinate_system == other.coordinate_system
            && self.origin_centered == other.origin_centered
            && self.weld_mode == other.weld_mode
            && self.enable_ao == other.enable_ao
            && self.exclude_hidden_volume == other.exclude_hidden_volume
            && self.mesh_fluids == other.mesh_fluids
            && self.enable_alternate_blocks == other.enable_alternate_blocks
            && self.enable_random_offsets == other.enable_random_offsets
            && self.enable_animated_textures == other.enable_animated_textures
            && self.unknown_block_strategy == other.unknown_block_strategy
            && self.smooth_biome_blend == other.smooth_biome_blend
            && self.enable_greedy_meshing == other.enable_greedy_meshing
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(system: CoordinateSystem) -> MesherConfig {
        MesherConfig {
            coordinate_system: system,
            origin_centered: false,
            ..Default::default()
        }
    }

    #[test]
    fn test_y_up_is_identity() {
        let c = cfg(CoordinateSystem::YUpRightHanded);
        let p = c.transform_position(Vec3::new(2.0, 3.0, 4.0));
        assert_eq!(p, Vec3::new(2.0, 3.0, 4.0));
        let d = c.transform_direction(Vec3::new(0.0, 0.0, 1.0));
        assert_eq!(d, Vec3::new(0.0, 0.0, 1.0));
    }

    #[test]
    fn test_z_up_maps_mc_to_east_north_up() {
        let c = cfg(CoordinateSystem::ZUpRightHanded);
        // MC +Z (South) becomes -Y (North); MC +Y (Up) becomes +Z (Up).
        assert_eq!(
            c.transform_position(Vec3::new(1.0, 2.0, 3.0)),
            Vec3::new(1.0, -3.0, 2.0)
        );
    }

    /// Every supported output basis must remain right-handed (determinant +1) so that
    /// face winding and normals are never mirrored.
    #[test]
    fn test_all_coordinate_systems_preserve_handedness() {
        for system in [
            CoordinateSystem::Minecraft,
            CoordinateSystem::ZUpRightHanded,
            CoordinateSystem::YUpRightHanded,
        ] {
            let c = cfg(system);
            let ex = c.transform_direction(Vec3::X);
            let ey = c.transform_direction(Vec3::Y);
            let ez = c.transform_direction(Vec3::Z);
            // In a right-handed basis, X × Y == Z.
            let cross = ex.cross(ey);
            assert!(
                cross.abs_diff_eq(ez, 1e-6),
                "Coordinate system {:?} is not right-handed: X×Y={:?}, Z={:?}",
                system,
                cross,
                ez
            );
        }
    }

    #[test]
    fn test_origin_centered_uses_selection_bounds() {
        let mut c = cfg(CoordinateSystem::Minecraft);
        c.origin_centered = true;
        c.selection_bounds = Some(([0, 64, 0], [16, 16, 16]));
        // Block center offset: (x - 8, y - 64, z - 8).
        assert_eq!(
            c.transform_position(Vec3::new(8.0, 70.0, 8.0)),
            Vec3::new(0.0, 6.0, 0.0)
        );
    }
}
