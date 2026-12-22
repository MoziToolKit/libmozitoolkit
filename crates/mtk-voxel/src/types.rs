use glam::Vec3;
use mtk_core::{CoordinateSystem, WeldMode};
use mtk_ctm::CtmSolver;
use mtk_texture::AtlasAddressMap;
use mtk_voxel_storage::{FingerprintHasher, OriginAnchor, VoxelTransform};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use std::sync::Arc;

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
    /// Origin anchor defining what Minecraft world position maps to local `(0, 0, 0)`.
    pub origin_anchor: OriginAnchor,
    /// Vertex welding strategy applied during section meshing and world assembly.
    pub weld_mode: WeldMode,
    /// Optional selection bounds `(min_pos, size)`: `([min_x, min_y, min_z], [size_x, size_y, size_z])`.
    pub selection_bounds: Option<([i32; 3], [i32; 3])>,
    /// Whether to calculate 4-corner ambient occlusion on faces.
    pub enable_ao: bool,
    /// Whether DCC-style coplanar face deduplication (zero-thickness planar back-face collapse,
    /// dual-texture micro-nudge, interior contact face removal, OBJ card dedup) is applied at
    /// meshing time. Enable (`true`) for double-sided DCC hosts such as Blender; disable (`false`)
    /// for hardware backface-culled realtime renderers (Web/Three.js, wgpu/WGSL).
    pub deduplicate_coplanar_faces: bool,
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
            origin_anchor: OriginAnchor::BoundsBottomCenter,
            weld_mode: WeldMode::Manifold,
            selection_bounds: None,
            enable_ao: true,
            deduplicate_coplanar_faces: true,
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
    /// Extracts the coordinate-system and origin-anchor transform used by storage/point-cloud conversion.
    #[inline]
    pub fn to_transform(&self) -> VoxelTransform {
        VoxelTransform {
            coordinate_system: self.coordinate_system,
            origin_anchor: self.origin_anchor,
            selection_bounds: self.selection_bounds,
        }
    }

    /// Resolves the active origin anchor in Minecraft world coordinates `[x, y, z]`.
    #[inline]
    pub fn resolved_anchor(&self) -> [f32; 3] {
        self.to_transform().resolved_anchor()
    }

    /// Converts a 3D vertex position in Minecraft coordinates `(x, y, z)`
    /// to the configured target coordinate system, relative to the resolved origin anchor.
    #[inline]
    pub fn transform_position(&self, pos: Vec3) -> Vec3 {
        self.to_transform().transform_position(pos)
    }

    /// Converts a 3D local position in the configured target coordinate system back to
    /// Minecraft world coordinates `(x, y, z)`.
    #[inline]
    pub fn inverse_transform_position(&self, local_pos: Vec3) -> Vec3 {
        self.to_transform().inverse_transform_position(local_pos)
    }

    /// Converts a direction vector (normal) to the configured target coordinate system.
    /// Direction vectors are rotated/axis-swapped, but never translated by origin.
    #[inline]
    pub fn transform_direction(&self, dir: Vec3) -> Vec3 {
        self.to_transform().transform_direction(dir)
    }

    /// Converts a direction vector from the configured target coordinate system back to
    /// Minecraft coordinates.
    #[inline]
    pub fn inverse_transform_direction(&self, dir: Vec3) -> Vec3 {
        self.to_transform().inverse_transform_direction(dir)
    }

    /// Returns `true` when all geometry- and shading-affecting meshing options match `other`.
    ///
    /// Ignores runtime `selection_bounds` and heavy asset-table pointers, serving as the SSOT
    /// predicate for whether cached section meshes can be reused by incremental region rebuilds.
    pub fn meshing_options_equal(&self, other: &Self) -> bool {
        self.coordinate_system == other.coordinate_system
            && self.origin_anchor == other.origin_anchor
            && self.weld_mode == other.weld_mode
            && self.enable_ao == other.enable_ao
            && self.deduplicate_coplanar_faces == other.deduplicate_coplanar_faces
            && self.mesh_fluids == other.mesh_fluids
            && self.enable_alternate_blocks == other.enable_alternate_blocks
            && self.enable_random_offsets == other.enable_random_offsets
            && self.enable_animated_textures == other.enable_animated_textures
            && self.unknown_block_strategy == other.unknown_block_strategy
            && self.smooth_biome_blend == other.smooth_biome_blend
            && self.enable_greedy_meshing == other.enable_greedy_meshing
    }

    /// Computes a deterministic 64-bit fingerprint covering every geometry-, shading-,
    /// partitioning-, and asset-affecting meshing parameter.
    ///
    /// Shared across Save Refresh, Live Sync, and future incremental voxel sources to decide
    /// whether previously meshed region geometry can be reused without re-meshing.
    pub fn meshing_fingerprint(
        &self,
        asset_manifest_fingerprint: Option<&str>,
        region_chunks: i32,
    ) -> u64 {
        const MESHING_FP_VERSION: u8 = 1;
        let mut h = FingerprintHasher::new();
        h.write_u8(MESHING_FP_VERSION);
        h.write_u8(match self.coordinate_system {
            CoordinateSystem::Minecraft => 0,
            CoordinateSystem::YUpRightHanded => 1,
            CoordinateSystem::ZUpRightHanded => 2,
        });
        let anchor = self.resolved_anchor();
        h.write_f32_canonical(anchor[0]);
        h.write_f32_canonical(anchor[1]);
        h.write_f32_canonical(anchor[2]);
        h.write_u8(match self.weld_mode {
            WeldMode::None => 0,
            WeldMode::PerVertex => 1,
            WeldMode::Manifold => 2,
        });
        h.write_bool(self.enable_ao);
        h.write_bool(self.deduplicate_coplanar_faces);
        h.write_bool(self.mesh_fluids);
        h.write_bool(self.ctm_solver.is_some());
        h.write_bool(self.enable_alternate_blocks);
        h.write_bool(self.enable_random_offsets);
        h.write_bool(self.enable_animated_textures);
        h.write_u8(match self.unknown_block_strategy {
            UnknownBlockStrategy::FallbackCube => 0,
            UnknownBlockStrategy::IgnoreAsAir => 1,
        });
        h.write_bool(self.smooth_biome_blend);
        h.write_bool(self.enable_greedy_meshing);
        h.write_i32(region_chunks.max(0));
        h.write_opt_str(asset_manifest_fingerprint);
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(system: CoordinateSystem) -> MesherConfig {
        MesherConfig {
            coordinate_system: system,
            origin_anchor: OriginAnchor::WORLD_ORIGIN,
            ..Default::default()
        }
    }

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
        assert_eq!(
            c.transform_position(Vec3::new(1.0, 2.0, 3.0)),
            Vec3::new(1.0, -3.0, 2.0)
        );
    }

    #[test]
    fn test_bounds_bottom_center_uses_selection_bounds() {
        let mut c = cfg(CoordinateSystem::Minecraft);
        c.origin_anchor = OriginAnchor::BoundsBottomCenter;
        c.selection_bounds = Some(([0, 64, 0], [16, 16, 16]));
        assert_eq!(c.resolved_anchor(), [8.0, 64.0, 8.0]);
        assert_eq!(
            c.transform_position(Vec3::new(8.0, 70.0, 8.0)),
            Vec3::new(0.0, 6.0, 0.0)
        );
        assert_eq!(
            c.inverse_transform_position(Vec3::new(0.0, 6.0, 0.0)),
            Vec3::new(8.0, 70.0, 8.0)
        );
    }

    #[test]
    fn test_fixed_world_anchor_roundtrip_z_up() {
        let mut c = cfg(CoordinateSystem::ZUpRightHanded);
        c.origin_anchor = OriginAnchor::FixedWorld([100.5, 64.0, -20.0]);
        c.selection_bounds = Some(([0, 0, 0], [16, 16, 16]));
        assert_eq!(c.resolved_anchor(), [100.5, 64.0, -20.0]);

        let mc_pos = Vec3::new(105.5, 70.0, -16.0);
        let local = c.transform_position(mc_pos);
        // dx=+5, dy=+6, dz=+4 -> Z-up (dx, -dz, dy) = (5, -4, 6)
        assert_eq!(local, Vec3::new(5.0, -4.0, 6.0));
        assert!(c
            .inverse_transform_position(local)
            .abs_diff_eq(mc_pos, 1e-5));
    }

    #[test]
    fn test_meshing_fingerprint_tracks_all_geometry_and_partitioning_inputs() {
        let base = MesherConfig {
            coordinate_system: CoordinateSystem::ZUpRightHanded,
            origin_anchor: OriginAnchor::FixedWorld([10.0, 64.0, -5.0]),
            ..Default::default()
        };
        let fp_base = base.meshing_fingerprint(Some("asset-v1"), 4);

        // Selection bounds alone must not alter the meshing fingerprint when anchor is FixedWorld.
        let mut with_bounds = base.clone();
        with_bounds.selection_bounds = Some(([0, 0, 0], [128, 64, 128]));
        assert_eq!(
            with_bounds.meshing_fingerprint(Some("asset-v1"), 4),
            fp_base
        );

        // Changing any geometry/shading/partitioning/asset input must alter the fingerprint.
        let mut diff_anchor = base.clone();
        diff_anchor.origin_anchor = OriginAnchor::FixedWorld([11.0, 64.0, -5.0]);
        assert_ne!(
            diff_anchor.meshing_fingerprint(Some("asset-v1"), 4),
            fp_base
        );

        let mut diff_ao = base.clone();
        diff_ao.enable_ao = !base.enable_ao;
        assert_ne!(diff_ao.meshing_fingerprint(Some("asset-v1"), 4), fp_base);

        let mut diff_greedy = base.clone();
        diff_greedy.enable_greedy_meshing = !base.enable_greedy_meshing;
        assert_ne!(
            diff_greedy.meshing_fingerprint(Some("asset-v1"), 4),
            fp_base
        );

        assert_ne!(base.meshing_fingerprint(Some("asset-v1"), 8), fp_base);
        assert_ne!(base.meshing_fingerprint(Some("asset-v1"), 0), fp_base);
        assert_ne!(base.meshing_fingerprint(Some("asset-v2"), 4), fp_base);
        assert_ne!(base.meshing_fingerprint(None, 4), fp_base);
    }
}
