//! # Region-Partitioned Assembly and Localized Point Cloud Synchronization
//!
//! Groups 16x16x16 sections into `(rx, rz)` macro-chunk regions (`region_chunks` x `region_chunks`
//! Minecraft chunks across the full vertical column) so hosts can stream geometry, perform
//! localized Live Sync rebuilds, and accept per-region point cloud edits with automatic
//! cross-boundary dirty propagation.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use glam::IVec3;
use mtk_core::MeshData;

use crate::mesher::{DeltaMesher, SectionMesher};
use crate::padded::PaddedVoxelArray;
use mtk_voxel_storage::VoxelError;
use mtk_voxel_storage::{block_index, SectionBiomes, SectionStorage, VoxelPointCloud};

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
pub(crate) fn validate_region_chunks(region_chunks: i32) -> Result<i32, VoxelError> {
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

/// Groups section coordinates by `(rx, rz)` in a single `O(S)` pass and sorts each bucket.
pub(crate) fn bucket_sections_by_region(
    coords: &[IVec3],
    region_chunks: i32,
) -> HashMap<(i32, i32), Vec<IVec3>> {
    let mut buckets: HashMap<(i32, i32), Vec<IVec3>> = HashMap::new();
    for &coord in coords {
        buckets
            .entry(region_coord_for_section(coord, region_chunks))
            .or_default()
            .push(coord);
    }
    for list in buckets.values_mut() {
        list.sort_unstable_by_key(|c| (c.x, c.y, c.z));
    }
    buckets
}

/// Orders region coordinates deterministically, or outward from `center_chunk` when supplied.
pub(crate) fn order_region_coords(
    regions: impl IntoIterator<Item = (i32, i32)>,
    region_chunks: i32,
    center_chunk: Option<(i32, i32)>,
) -> Vec<(i32, i32)> {
    let unique: BTreeSet<(i32, i32)> = regions.into_iter().collect();
    let mut list: Vec<(i32, i32)> = unique.into_iter().collect();
    if let Some((cx, cz)) = center_chunk {
        let center_rx = cx.div_euclid(region_chunks) as i64;
        let center_rz = cz.div_euclid(region_chunks) as i64;
        list.sort_unstable_by_key(|&(rx, rz)| {
            let dx = rx as i64 - center_rx;
            let dz = rz as i64 - center_rz;
            (dx * dx + dz * dz, rx, rz)
        });
    }
    list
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
        let regions = self
            .storage
            .get_all_non_empty_sections()
            .into_iter()
            .map(|coord| region_coord_for_section(coord, rc));
        Ok(order_region_coords(regions, rc, center_chunk))
    }

    /// Assembles and seam-welds a single `(rx, rz)` region from `section_mesh_cache`, or
    /// meshes that single region's sections on demand when the cache was omitted (rolling mode).
    ///
    /// Returns `Ok(None)` when the region currently has no visible geometry.
    pub fn assemble_region(
        &self,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> Result<Option<MeshData>, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        if !self.section_mesh_cache.is_empty() {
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

            return Ok(assemble_section_meshes(&meshes, &self.config));
        }

        // Rolling cache-free fallback: mesh just this single region's sections on demand.
        let mut region_secs: Vec<IVec3> = self
            .storage
            .sections
            .iter()
            .filter(|(&coord, sec)| {
                !sec.is_empty() && region_coord_for_section(coord, rc) == (rx, rz)
            })
            .map(|(&coord, _)| coord)
            .collect();
        if region_secs.is_empty() {
            return Ok(None);
        }
        region_secs.sort_unstable_by_key(|c| (c.x, c.y, c.z));
        let padded: Vec<PaddedVoxelArray> = region_secs
            .iter()
            .map(|&c| crate::padded::get_section_padded_array(&self.storage, c))
            .collect();
        let db_opt = self.model_db.as_deref();
        let model_lookup = |state: &str| Self::model_source_for_state(db_opt, state);
        let section_meshes = SectionMesher::mesh_sections_parallel_with_source_and_progress(
            &padded,
            &self.culler,
            model_lookup,
            &self.config,
            self.num_threads,
            None,
        )?;
        let refs: Vec<&MeshData> = section_meshes
            .iter()
            .filter(|(_, m)| !m.is_empty())
            .map(|(_, m)| m)
            .collect();
        Ok(assemble_section_meshes(&refs, &self.config))
    }

    /// Incrementally rebuilds only dirty sections and re-assembles only the affected `(rx, rz)`
    /// regions without assembling a monolithic world mesh.
    ///
    /// Works identically both when `section_mesh_cache` is populated and when a rolling baseline
    /// omitted `section_mesh_cache`. Regions whose sections all became empty return
    /// `((rx, rz), None)` so the host can remove the corresponding scene object.
    pub fn rebuild_dirty_regions(
        &mut self,
        region_chunks: i32,
    ) -> Result<Vec<((i32, i32), Option<MeshData>)>, VoxelError> {
        let rc = validate_region_chunks(region_chunks)?;
        if self.storage.dirty_sections.is_empty() {
            return Ok(Vec::new());
        }

        let mut profiler = mtk_core::ExecutionProfiler::start();
        let rolling_cache_free = self.section_mesh_cache.is_empty();

        // Collect affected regions from currently-dirty sections that actually exist in the
        // section mesh cache, known non-empty sections, or storage (avoids returning phantom
        // `None` entries for empty out-of-bounds neighbor regions touched by 26-neighbor
        // invalidation).
        let mut affected_regions: BTreeSet<(i32, i32)> = self
            .storage
            .dirty_sections
            .iter()
            .copied()
            .filter(|coord| {
                self.section_mesh_cache.contains_key(coord)
                    || self.known_non_empty_sections.contains(coord)
                    || self.storage.sections.contains_key(coord)
            })
            .map(|coord| region_coord_for_section(coord, rc))
            .collect();

        // Also include any previously cached/known region if `sync_selection_bounds()` shifts the
        // origin and invalidates the entire cache.
        let known_regions_before: Vec<(i32, i32)> = if !rolling_cache_free {
            self.section_mesh_cache
                .keys()
                .map(|&coord| region_coord_for_section(coord, rc))
                .collect()
        } else {
            self.known_non_empty_sections
                .iter()
                .map(|&coord| region_coord_for_section(coord, rc))
                .collect()
        };

        profiler.measure("prep", "mesh", |_| {
            let prev_anchor = self.config.resolved_anchor();
            self.sync_selection_bounds();
            if self.config.resolved_anchor() != prev_anchor {
                affected_regions.extend(known_regions_before);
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
                DeltaMesher::rebuild_dirty_sections_adaptive(
                    &mut self.storage,
                    &self.culler,
                    model_lookup,
                    &self.config,
                    self.num_threads,
                )
            })?;

        let region_count = affected_regions.len();
        let mut results = Vec::with_capacity(region_count);

        if rolling_cache_free {
            // Rolling cache-free mode: update `known_non_empty_sections`, mesh any remaining
            // non-dirty sections in `affected_regions` on demand, and assemble without leaving
            // `section_mesh_cache` populated.
            let mut local_meshes: HashMap<IVec3, MeshData> = HashMap::new();
            let mut rebuilt_coords: HashSet<IVec3> = HashSet::with_capacity(rebuilt.len());
            for (coord, mesh) in rebuilt {
                rebuilt_coords.insert(coord);
                if mesh.is_empty() {
                    self.known_non_empty_sections.remove(&coord);
                } else {
                    self.known_non_empty_sections.insert(coord);
                    if affected_regions.contains(&region_coord_for_section(coord, rc)) {
                        local_meshes.insert(coord, mesh);
                    }
                }
            }

            let missing_coords: Vec<IVec3> = self
                .storage
                .sections
                .iter()
                .filter(|(&coord, sec)| {
                    !sec.is_empty()
                        && affected_regions.contains(&region_coord_for_section(coord, rc))
                        && !rebuilt_coords.contains(&coord)
                })
                .map(|(&coord, _)| coord)
                .collect();

            if !missing_coords.is_empty() {
                let padded: Vec<PaddedVoxelArray> = missing_coords
                    .iter()
                    .map(|&coord| crate::padded::get_section_padded_array(&self.storage, coord))
                    .collect();
                let extra = SectionMesher::mesh_sections_parallel_with_source_and_progress(
                    &padded,
                    &self.culler,
                    model_lookup,
                    &self.config,
                    self.num_threads,
                    None,
                )?;
                for (coord, mesh) in extra {
                    if !mesh.is_empty() {
                        self.known_non_empty_sections.insert(coord);
                        local_meshes.insert(coord, mesh);
                    }
                }
            }

            profiler.measure_with_count("assemble_regions", "mesh", region_count, |_| {
                let mut by_region: HashMap<(i32, i32), Vec<(IVec3, &MeshData)>> = HashMap::new();
                for (coord, mesh) in &local_meshes {
                    by_region
                        .entry(region_coord_for_section(*coord, rc))
                        .or_default()
                        .push((*coord, mesh));
                }
                for (rx, rz) in affected_regions {
                    let mesh = by_region.get_mut(&(rx, rz)).and_then(|entries| {
                        entries.sort_unstable_by_key(|(c, _)| (c.x, c.y, c.z));
                        let refs: Vec<&MeshData> = entries.iter().map(|(_, m)| *m).collect();
                        assemble_section_meshes(&refs, &self.config)
                    });
                    results.push(((rx, rz), mesh));
                }
            });
        } else {
            profiler.measure("cache_insertion", "mesh", |_| {
                for (coord, mesh) in rebuilt {
                    if mesh.is_empty() {
                        self.known_non_empty_sections.remove(&coord);
                        self.section_mesh_cache.remove(&coord);
                    } else {
                        self.known_non_empty_sections.insert(coord);
                        self.section_mesh_cache.insert(coord, Arc::new(mesh));
                    }
                }
            });

            profiler.measure_with_count("assemble_regions", "mesh", region_count, |_| {
                // Pre-bucket only entries belonging to `affected_regions` in a single pass.
                let mut by_region: HashMap<(i32, i32), Vec<(IVec3, &MeshData)>> = HashMap::new();
                for (&coord, mesh) in &self.section_mesh_cache {
                    let r_coord = region_coord_for_section(coord, rc);
                    if affected_regions.contains(&r_coord) {
                        by_region
                            .entry(r_coord)
                            .or_default()
                            .push((coord, mesh.as_ref()));
                    }
                }
                for (rx, rz) in affected_regions {
                    let mesh = by_region.get_mut(&(rx, rz)).and_then(|entries| {
                        entries.sort_unstable_by_key(|(c, _)| (c.x, c.y, c.z));
                        let refs: Vec<&MeshData> = entries.iter().map(|(_, m)| *m).collect();
                        assemble_section_meshes(&refs, &self.config)
                    });
                    results.push(((rx, rz), mesh));
                }
            });
        }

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
            &self.config.to_transform(),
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
