//! # Region-Partitioned Assembly and Localized Point Cloud Synchronization
//!
//! Groups 16x16x16 sections into `(rx, rz)` macro-chunk regions (`region_chunks` x `region_chunks`
//! Minecraft chunks across the full vertical column) so hosts can stream geometry, perform
//! localized Live Sync rebuilds, and accept per-region point cloud edits with automatic
//! cross-boundary dirty propagation.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use glam::IVec3;
use mtk_core::MeshData;

use crate::mesher::DeltaMesher;
use crate::storage::{block_index, SectionBiomes, SectionStorage, VoxelPointCloud};
use crate::types::VoxelError;

use super::assembly::assemble_section_meshes;
use super::sync::NEIGHBOUR_OFFSETS_26;
use super::VoxelWorld;

/// Outcome of replacing a region's voxels from an edited `VoxelPointCloud`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionCloudEditReport {
    /// Total number of dirty sections queued for meshing.
    pub dirty_sections: usize,
    /// Region coordinates whose companion point clouds must be re-extracted to stay in sync
    /// (populated whenever edited points crossed a region boundary).
    pub rebalance_cloud_regions: Vec<(i32, i32)>,
}

#[inline]
fn validate_region_chunks(region_chunks: i32) -> Result<i32, VoxelError> {
    if region_chunks < 1 {
        return Err(VoxelError::InvalidRegionSize(region_chunks));
    }
    Ok(region_chunks)
}

/// Maps a 16x16x16 section coordinate `(sx, sy, sz)` to its `(rx, rz)` macro-region coordinate.
#[inline]
pub(crate) fn region_coord_for_section(coord: IVec3, region_chunks: i32) -> (i32, i32) {
    (
        coord.x.div_euclid(region_chunks),
        coord.z.div_euclid(region_chunks),
    )
}

impl VoxelWorld {
    /// Lists all active `(rx, rz)` region coordinates containing non-empty voxel sections.
    ///
    /// When `center_chunk` is provided as `(cx, cz)` (in 16-block chunk coordinates), regions are
    /// ordered outward from the region containing `center_chunk` for center-first streaming.
    /// Otherwise regions are ordered deterministically by `(rx, rz)`.
    pub fn active_regions(
        &self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
    ) -> Result<Vec<(i32, i32)>, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        let mut regions: BTreeSet<(i32, i32)> = BTreeSet::new();

        for coord in self.storage.get_all_non_empty_sections() {
            regions.insert(region_coord_for_section(coord, rc));
        }

        let mut list: Vec<(i32, i32)> = regions.into_iter().collect();
        if let Some((cx, cz)) = center_chunk {
            let center_rx = cx.div_euclid(rc) as i64;
            let center_rz = cz.div_euclid(rc) as i64;
            list.sort_unstable_by_key(|&(rx, rz)| {
                let dx = rx as i64 - center_rx;
                let dz = rz as i64 - center_rz;
                (dx * dx + dz * dz, rx, rz)
            });
        }
        Ok(list)
    }

    /// Assembles and seam-welds a single `(rx, rz)` region from the current `section_mesh_cache`.
    ///
    /// Returns `Ok(None)` when the region currently has no cached section meshes (e.g. completely
    /// empty or occluded). Internal 16-block section seams within the region are welded identically
    /// to `assemble_world_mesh()`.
    pub fn assemble_region(
        &self,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> Result<Option<MeshData>, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        let mut entries: Vec<(&IVec3, &MeshData)> = self
            .section_mesh_cache
            .iter()
            .filter(|(coord, _)| region_coord_for_section(**coord, rc) == (rx, rz))
            .map(|(coord, mesh)| (coord, mesh.as_ref()))
            .collect();

        if entries.is_empty() {
            return Ok(None);
        }

        entries.sort_unstable_by_key(|(c, _)| (c.x, c.y, c.z));
        let meshes: Vec<&MeshData> = entries.into_iter().map(|(_, m)| m).collect();

        Ok(assemble_section_meshes(&meshes, &self.config))
    }

    /// Incrementally rebuilds only dirty sections and re-assembles only the affected `(rx, rz)`
    /// regions without assembling a monolithic world mesh.
    ///
    /// Regions whose sections all became empty return `((rx, rz), None)` so the host can remove
    /// the corresponding scene object.
    pub fn rebuild_dirty_regions(
        &mut self,
        region_chunks: i32,
    ) -> Result<Vec<((i32, i32), Option<MeshData>)>, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        if self.storage.dirty_sections.is_empty() {
            return Ok(Vec::new());
        }

        let mut profiler = mtk_core::ExecutionProfiler::start();

        // Collect affected regions from currently-dirty sections that actually exist in the
        // section mesh cache or storage (avoids returning phantom `None` entries for empty
        // out-of-bounds neighbor regions touched by 26-neighbor invalidation).
        let mut affected_regions: BTreeSet<(i32, i32)> = self
            .storage
            .dirty_sections
            .iter()
            .copied()
            .filter(|coord| {
                self.section_mesh_cache.contains_key(coord)
                    || self.storage.sections.contains_key(coord)
            })
            .map(|coord| region_coord_for_section(coord, rc))
            .collect();

        // Also include any previously cached region if `sync_selection_bounds()` shifts the origin
        // and invalidates the entire cache.
        let cached_regions_before: Vec<(i32, i32)> = self
            .section_mesh_cache
            .keys()
            .map(|&coord| region_coord_for_section(coord, rc))
            .collect();

        profiler.measure("prep", "mesh", |_| {
            let prev_bounds = self.config.selection_bounds;
            self.sync_selection_bounds();
            if self.config.selection_bounds != prev_bounds {
                affected_regions.extend(cached_regions_before);
                affected_regions.extend(
                    self.storage
                        .dirty_sections
                        .iter()
                        .map(|&coord| region_coord_for_section(coord, rc)),
                );
            }
            let dirty: Vec<IVec3> = self.storage.dirty_sections.iter().copied().collect();
            self.ensure_dynamic_entities_resolved_for_sections(&dirty);
        });

        let db_opt = self.model_db.as_deref();
        let model_lookup = |state: &str| Self::model_source_for_state(db_opt, state);

        let dirty_count = self.storage.dirty_sections.len();
        let rebuilt =
            profiler.measure_with_count("rebuild_dirty_sections", "mesh", dirty_count, |_| {
                DeltaMesher::rebuild_dirty_sections_with_source(
                    &mut self.storage,
                    &self.culler,
                    model_lookup,
                    &self.config,
                )
            });

        profiler.measure("cache_insertion", "mesh", |_| {
            for (coord, mesh) in rebuilt {
                if mesh.is_empty() {
                    self.section_mesh_cache.remove(&coord);
                } else {
                    self.section_mesh_cache.insert(coord, Arc::new(mesh));
                }
            }
        });

        let region_count = affected_regions.len();
        let mut results = Vec::with_capacity(region_count);
        profiler.measure_with_count("assemble_regions", "mesh", region_count, |_| {
            for (rx, rz) in affected_regions {
                let mesh = self.assemble_region(rx, rz, rc).ok().flatten();
                results.push(((rx, rz), mesh));
            }
        });

        // Unified world_mesh is no longer in sync with section_mesh_cache.
        self.world_mesh = None;
        self.last_profile = Some(profiler.finish());
        Ok(results)
    }

    /// Extracts the unculled companion `VoxelPointCloud` for a single `(rx, rz)` region.
    ///
    /// Preserves the full world's bounding box and origin centering transform so regional point
    /// clouds align pixel-for-pixel with regional meshes and unified worlds.
    pub fn extract_region_point_cloud(
        &self,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> Result<VoxelPointCloud, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        let section_coords: Vec<IVec3> = self
            .storage
            .get_all_non_empty_sections()
            .into_iter()
            .filter(|&coord| region_coord_for_section(coord, rc) == (rx, rz))
            .collect();
        Ok(VoxelPointCloud::extract_sections_from_storage(
            &self.storage,
            &self.config,
            &section_coords,
        ))
    }

    /// Replaces the voxel contents of region `(rx, rz)` from an edited `VoxelPointCloud` and
    /// marks modified sections (plus their 26-connected neighbors) as dirty.
    ///
    /// - Sections inside `(rx, rz)` are authoritatively replaced so deleted points remove blocks.
    /// - Any points that were moved outside `(rx, rz)` across a region boundary are merged into
    ///   their destination sections without wiping existing neighbor voxels, and both regions are
    ///   marked dirty automatically.
    ///
    /// Returns the dirty section count plus any region coordinates whose companion point clouds
    /// need re-extraction due to cross-boundary edits.
    pub fn replace_region_from_point_cloud(
        &mut self,
        rx: i32,
        rz: i32,
        region_chunks: i32,
        cloud: &VoxelPointCloud,
    ) -> Result<RegionCloudEditReport, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        let reconstructed = cloud.reconstruct_storage();
        let mut dirty: HashSet<IVec3> = HashSet::new();
        let mut rebalance_regions: BTreeSet<(i32, i32)> = BTreeSet::new();

        let mark_dirty_with_neighbors = |coord: IVec3, set: &mut HashSet<IVec3>| {
            set.insert(coord);
            for offset in NEIGHBOUR_OFFSETS_26 {
                set.insert(coord + offset);
            }
        };

        // 1. Existing sections inside (rx, rz) that were removed or modified.
        let existing_in_region: Vec<IVec3> = self
            .storage
            .sections
            .keys()
            .copied()
            .filter(|&coord| region_coord_for_section(coord, rc) == (rx, rz))
            .collect();

        for coord in existing_in_region {
            match reconstructed.sections.get(&coord) {
                None => {
                    self.storage.sections.remove(&coord);
                    mark_dirty_with_neighbors(coord, &mut dirty);
                }
                Some(new_sec) => {
                    if self.storage.sections.get(&coord) != Some(new_sec) {
                        self.storage.sections.insert(coord, new_sec.clone());
                        mark_dirty_with_neighbors(coord, &mut dirty);
                    }
                }
            }
        }

        // 2. Newly created sections inside (rx, rz) and cross-boundary points outside (rx, rz).
        for (&coord, new_sec) in &reconstructed.sections {
            if region_coord_for_section(coord, rc) == (rx, rz) {
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    self.storage.sections.entry(coord)
                {
                    entry.insert(new_sec.clone());
                    mark_dirty_with_neighbors(coord, &mut dirty);
                }
            } else {
                // Cross-boundary edit: overlay non-air blocks/entities into destination section
                // without wiping the neighbor region's existing blocks.
                let dest_region = region_coord_for_section(coord, rc);
                let target_sec = self
                    .storage
                    .sections
                    .entry(coord)
                    .or_insert_with(|| SectionStorage::new(coord));
                if merge_section_overlay(target_sec, new_sec) {
                    mark_dirty_with_neighbors(coord, &mut dirty);
                    rebalance_regions.insert((rx, rz));
                    rebalance_regions.insert(dest_region);
                }
            }
        }

        self.storage.dirty_sections.extend(dirty);
        Ok(RegionCloudEditReport {
            dirty_sections: self.storage.dirty_sections.len(),
            rebalance_cloud_regions: rebalance_regions.into_iter().collect(),
        })
    }
}

/// Overlays non-air blocks, block entities, static entities, and sampled biomes from `src` into
/// `dst`. Returns `true` if `dst` was modified.
fn merge_section_overlay(dst: &mut SectionStorage, src: &SectionStorage) -> bool {
    let mut changed = false;
    for lx in 0..16 {
        for ly in 0..16 {
            for lz in 0..16 {
                let state = src.get_local_state(lx, ly, lz);
                if state.is_empty() || state == "minecraft:air" {
                    continue;
                }
                if dst.get_local_state(lx, ly, lz) != state {
                    dst.set_local(lx, ly, lz, state);
                    changed = true;
                }
                let local_idx = block_index(lx, ly, lz) as u16;
                if let Some(ent) = src.block_entities.get(&local_idx) {
                    dst.set_block_entity(local_idx, Some(ent.clone()));
                    changed = true;
                }
                if let Some(src_biomes) = src.biomes.as_ref() {
                    if let Some(biome) = src_biomes.get_biome(lx, ly, lz) {
                        if !biome.is_empty() {
                            let dst_biomes = dst.biomes.get_or_insert_with(|| {
                                SectionBiomes::blank(vec![biome.to_string()])
                            });
                            dst_biomes.set_sampled_quart_biome(
                                (lx >> 2) & 3,
                                (ly >> 2) & 3,
                                (lz >> 2) & 3,
                                biome,
                            );
                        }
                    }
                }
            }
        }
    }
    for se in &src.static_entities {
        if !dst.static_entities.contains(se) {
            dst.static_entities.push(se.clone());
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::VoxelStorage;

    #[test]
    fn region_coord_handles_negative_sections_with_euclidean_division() {
        assert_eq!(region_coord_for_section(IVec3::new(0, 0, 0), 4), (0, 0));
        assert_eq!(region_coord_for_section(IVec3::new(3, 5, 3), 4), (0, 0));
        assert_eq!(region_coord_for_section(IVec3::new(4, -2, 0), 4), (1, 0));
        assert_eq!(region_coord_for_section(IVec3::new(-1, 0, -1), 4), (-1, -1));
        assert_eq!(region_coord_for_section(IVec3::new(-4, 0, -4), 4), (-1, -1));
        assert_eq!(region_coord_for_section(IVec3::new(-5, 0, -5), 4), (-2, -2));
    }

    #[test]
    fn invalid_region_size_returns_error() {
        let mut world = VoxelWorld::new(None, None, None);
        assert!(matches!(
            world.active_regions(0, None),
            Err(VoxelError::InvalidRegionSize(0))
        ));
        assert!(matches!(
            world.assemble_region(0, 0, -2),
            Err(VoxelError::InvalidRegionSize(-2))
        ));
        assert!(matches!(
            world.rebuild_dirty_regions(0),
            Err(VoxelError::InvalidRegionSize(0))
        ));
        assert!(matches!(
            world.extract_region_point_cloud(0, 0, 0),
            Err(VoxelError::InvalidRegionSize(0))
        ));
    }

    #[test]
    fn active_regions_and_center_outward_ordering() {
        let mut storage = VoxelStorage::new();
        storage.set_block(0, 0, 0, "minecraft:stone", None); // chunk (0, 0) -> region (0, 0)
        storage.set_block(64, 0, 0, "minecraft:stone", None); // chunk (4, 0) -> region (1, 0)
        storage.set_block(128, 0, 0, "minecraft:stone", None); // chunk (8, 0) -> region (2, 0)
        let world = VoxelWorld::from_storage(storage, None, None, None);

        assert_eq!(
            world.active_regions(4, None).unwrap(),
            vec![(0, 0), (1, 0), (2, 0)]
        );
        // Center at chunk (8, 0) -> region (2, 0) comes first, then (1, 0), then (0, 0)
        assert_eq!(
            world.active_regions(4, Some((8, 0))).unwrap(),
            vec![(2, 0), (1, 0), (0, 0)]
        );
    }

    #[test]
    fn rebuild_sections_only_and_assemble_region_partitions_geometry() {
        let mut storage = VoxelStorage::new();
        storage.set_block(0, 0, 0, "minecraft:stone", None); // region (0, 0)
        storage.set_block(64, 0, 0, "minecraft:dirt", None); // region (1, 0)
        let mut world = VoxelWorld::from_storage(storage, None, None, None);

        let sections = world.rebuild_sections_only(None).unwrap();
        assert_eq!(sections, 2);
        assert!(world.get_world_mesh().is_none());

        let r0 = world
            .assemble_region(0, 0, 4)
            .unwrap()
            .expect("region (0, 0) mesh");
        let r1 = world
            .assemble_region(1, 0, 4)
            .unwrap()
            .expect("region (1, 0) mesh");
        let r_empty = world.assemble_region(9, 9, 4).unwrap();
        assert!(r_empty.is_none());
        assert_eq!(r0.face_count(), 6);
        assert_eq!(r1.face_count(), 6);
    }

    #[test]
    fn rebuild_dirty_regions_only_rebuilds_affected_and_handles_emptied_region() {
        let mut storage = VoxelStorage::new();
        storage.set_block(0, 0, 0, "minecraft:stone", None); // region (0, 0)
        storage.set_block(64, 0, 0, "minecraft:stone", None); // region (1, 0)
        let cfg = crate::types::MesherConfig {
            origin_centered: false,
            ..Default::default()
        };
        let mut world = VoxelWorld::from_storage(storage, Some(cfg), None, None);
        world.rebuild_sections_only(None).unwrap();

        // Remove the single block in region (1, 0)
        world.storage.set_block(64, 0, 0, "minecraft:air", None);
        let updated = world.rebuild_dirty_regions(4).unwrap();

        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].0, (1, 0));
        assert!(
            updated[0].1.is_none(),
            "emptied region should return None so host deletes its mesh object"
        );
    }

    #[test]
    fn replace_region_from_point_cloud_handles_deletion_and_cross_boundary_drag() {
        let mut storage = VoxelStorage::new();
        storage.set_block(15, 0, 0, "minecraft:stone", None); // chunk (0, 0) -> region (0, 0) at border
        storage.set_block(16, 0, 0, "minecraft:dirt", None); // chunk (1, 0) -> region (1, 0) with rc=1
        storage.set_block(17, 0, 0, "minecraft:oak_planks", None); // chunk (1, 0) -> region (1, 0)
        let mut world = VoxelWorld::from_storage(storage, None, None, None);
        world.rebuild_sections_only(None).unwrap();

        // Extract region (0, 0) point cloud (1 block at x=15)
        let cloud_r0 = world.extract_region_point_cloud(0, 0, 1).unwrap();
        assert_eq!(cloud_r0.len(), 1);
        assert_eq!(cloud_r0.block_x, vec![15]);

        // Simulate user deleting x=15 and dragging a new block across the boundary to x=18 (region 1, 0)
        let mut edited = VoxelPointCloud::new();
        edited.push(
            [18.5, 0.5, 0.5],
            [18, 0, 0],
            "minecraft:gold_block".to_string(),
            "minecraft:plains".to_string(),
            0,
        );

        let report = world
            .replace_region_from_point_cloud(0, 0, 1, &edited)
            .unwrap();
        assert!(report.dirty_sections > 0);
        assert_eq!(report.rebalance_cloud_regions, vec![(0, 0), (1, 0)]);

        // Region (0, 0) should now be empty; region (1, 0) should preserve x=16, x=17 AND gain x=18!
        assert_eq!(world.storage.get_block(15, 0, 0), "minecraft:air");
        assert_eq!(world.storage.get_block(16, 0, 0), "minecraft:dirt");
        assert_eq!(world.storage.get_block(17, 0, 0), "minecraft:oak_planks");
        assert_eq!(world.storage.get_block(18, 0, 0), "minecraft:gold_block");

        let updated = world.rebuild_dirty_regions(1).unwrap();
        let updated_coords: Vec<(i32, i32)> = updated.iter().map(|(c, _)| *c).collect();
        assert!(updated_coords.contains(&(0, 0)));
        assert!(updated_coords.contains(&(1, 0)));
    }

    #[test]
    fn matches_meshing_config_detects_flag_changes() {
        let cfg = crate::types::MesherConfig::default();
        let world = VoxelWorld::new(Some(cfg.clone()), None, None);
        assert!(world.matches_meshing_config(&cfg, None));
        assert!(world.matches_meshing_config(&cfg, Some(false)));
        assert!(!world.matches_meshing_config(&cfg, Some(true)));

        let mut modified = cfg.clone();
        modified.enable_greedy_meshing = !cfg.enable_greedy_meshing;
        assert!(!world.matches_meshing_config(&modified, None));

        let mut ao_changed = cfg;
        ao_changed.enable_ao = !ao_changed.enable_ao;
        assert!(!world.matches_meshing_config(&ao_changed, None));
    }
}
