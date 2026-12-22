mod fingerprint;
mod plan;
mod region_io;
mod selection;
mod stream_loader;

pub use plan::{PlannedExternalChunk, PlannedRegionFile, RegionSelectionPlan};
pub use selection::{
    load_yefira_selection, normalize_dimension, resolve_world_directory, YefiraSelection,
    YEFIRA_SELECTION_FILENAME,
};
pub use stream_loader::{LoadedChunkWindow, SaveBoxStreamLoader};

use glam::IVec3;
use mtk_core::{ProgressCallback, ProgressReport, ProgressThrottler};
use mtk_voxel_storage::{SectionStorage, VoxelStorage, VoxelWriter};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::entities::map::FilledMapData;
use crate::error::SaveError;
use crate::format::level::LevelData;
use crate::format::region::RegionFile;
use plan::{discover_dimensions_from_paths, plan_dimension_region_files, BoxSelectionBounds};
use region_io::{
    decode_region_file, decode_region_reader, load_static_entities_in_box, RegionPlan,
};

/// Raw in-memory bytes for a single Anvil `.mca` region file at `(rx, rz)`.
#[derive(Debug, Clone, Copy)]
pub struct RegionBytes<'a> {
    pub rx: i32,
    pub rz: i32,
    pub data: &'a [u8],
}

/// High-level loader providing automatic Minecraft world directory discovery,
/// metadata extraction, and on-demand spatial bounding box slicing.
pub struct SaveLoader;

impl SaveLoader {
    /// Attempts to locate `level.dat` given a root directory or child path.
    pub(crate) fn find_level_dat(path: &Path) -> Option<PathBuf> {
        if path.is_file() {
            if path.file_name().is_some_and(|f| f == "level.dat") {
                return Some(path.to_path_buf());
            }
            if let Some(parent) = path.parent() {
                return Self::find_level_dat(parent);
            }
            return None;
        }

        // Direct candidate and up to 4 parent levels (handles `DIM-1`, `DIM1`, and
        // `dimensions/<ns>/<dim>` dimension directories).
        let mut cur = Some(path);
        for _ in 0..=4 {
            let Some(dir) = cur else {
                break;
            };
            let candidate = dir.join("level.dat");
            if candidate.exists() {
                return Some(candidate);
            }
            cur = dir.parent();
        }

        None
    }

    /// Reads `level.dat` metadata from a save directory or file path.
    pub fn read_level_data(path: &Path) -> Result<LevelData, SaveError> {
        let level_dat = Self::find_level_dat(path)
            .ok_or_else(|| SaveError::LevelDatNotFound(path.to_path_buf()))?;
        LevelData::read_from_file(&level_dat)
    }

    /// Reads last known player locations ordered by priority:
    /// 1. Singleplayer `Data.Player` embedded inside `level.dat` (classic) or
    ///    `players/data/<singleplayer_uuid>.dat` (MC 26.x);
    /// 2. `players/data/<uuid>.dat` (MC 26.x) and `playerdata/<uuid>.dat` (classic)
    ///    entries sorted by descending file modification time.
    pub fn read_player_locations(path: &Path) -> Vec<crate::format::PlayerLocation> {
        let mut results = Vec::new();
        let Some(level_dat) = Self::find_level_dat(path) else {
            return results;
        };
        if let Ok(level) = LevelData::read_from_file(&level_dat) {
            if let Some(player) = level.player {
                results.push(player);
            }
        }
        let Some(world_root) = level_dat.parent() else {
            return results;
        };

        let sp_uuid = crate::format::level::read_singleplayer_uuid(&level_dat);
        let player_dirs = [
            world_root.join("players/data"),
            world_root.join("playerdata"),
        ];
        let mut candidates: Vec<(bool, std::time::SystemTime, PathBuf, String)> = Vec::new();
        let mut seen_stems = std::collections::HashSet::new();

        for dir in &player_dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|ext| ext == "dat") && p.is_file() {
                    let stem = p
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if !stem.is_empty() && !seen_stems.insert(stem.to_ascii_lowercase()) {
                        continue;
                    }
                    let is_sp = sp_uuid
                        .as_deref()
                        .is_some_and(|u| stem.eq_ignore_ascii_case(u));
                    let mtime = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    candidates.push((is_sp, mtime, p, stem));
                }
            }
        }

        // Singleplayer UUID first, then most recently modified `.dat` files.
        candidates.sort_by_key(|a| (std::cmp::Reverse(a.0), std::cmp::Reverse(a.1)));
        for (_, _, dat_path, stem) in candidates {
            if let Some(loc) = crate::format::level::read_player_dat_file(
                &dat_path,
                if stem.is_empty() { None } else { Some(stem) },
            ) {
                // Skip exact position duplicate of embedded singleplayer entry.
                let is_dup = results.first().is_some_and(|first| {
                    first.dimension == loc.dimension
                        && (first.position[0] - loc.position[0]).abs() < 1e-3
                        && (first.position[1] - loc.position[1]).abs() < 1e-3
                        && (first.position[2] - loc.position[2]).abs() < 1e-3
                });
                if !is_dup {
                    results.push(loc);
                }
            }
        }
        results
    }

    /// Discovers all available dimensions in the specified world folder.
    pub fn discover_dimensions(save_dir: &Path) -> Vec<String> {
        let mut dims = Vec::new();

        // 1. Overworld check
        if save_dir.join("region").exists()
            || save_dir
                .join("dimensions/minecraft/overworld/region")
                .exists()
        {
            dims.push("overworld".to_string());
        }

        // 2. The Nether check (1.18+/26.x dimension folder layout and classic DIM-1 layout)
        if save_dir
            .join("dimensions/minecraft/the_nether/region")
            .exists()
            || save_dir.join("DIM-1/region").exists()
        {
            dims.push("the_nether".to_string());
        }

        // 3. The End check (1.18+/26.x dimension folder layout and classic DIM1 layout)
        if save_dir
            .join("dimensions/minecraft/the_end/region")
            .exists()
            || save_dir.join("DIM1/region").exists()
        {
            dims.push("the_end".to_string());
        }

        // 4. Custom dimensions under dimensions/*/*/region
        let dimensions_dir = save_dir.join("dimensions");
        if dimensions_dir.is_dir() {
            if let Ok(namespaces) = std::fs::read_dir(&dimensions_dir) {
                for ns_entry in namespaces.flatten() {
                    let ns_path = ns_entry.path();
                    if ns_path.is_dir() {
                        let ns_name = ns_entry.file_name().to_string_lossy().into_owned();
                        if let Ok(dim_entries) = std::fs::read_dir(&ns_path) {
                            for d_entry in dim_entries.flatten() {
                                let d_path = d_entry.path();
                                if d_path.join("region").exists() {
                                    let d_name = d_entry.file_name().to_string_lossy().into_owned();
                                    let full_key = if ns_name == "minecraft" {
                                        d_name
                                    } else {
                                        format!("{}:{}", ns_name, d_name)
                                    };
                                    if !dims.contains(&full_key) {
                                        dims.push(full_key);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if dims.is_empty() {
            dims.push("overworld".to_string());
        }

        dims
    }

    /// Discovers all available dimensions from normalized relative save paths (browser / VFS use).
    pub fn discover_dimensions_from_paths<'a, I>(rel_paths: I) -> Vec<String>
    where
        I: IntoIterator<Item = &'a str>,
    {
        discover_dimensions_from_paths(rel_paths)
    }

    /// Resolves which `.mca` (and matching `.mcc`) relative paths inside a dimension intersect `[min_block, max_block]`.
    pub fn plan_dimension_region_files<'a, I>(
        dimension: &str,
        min_block: IVec3,
        max_block: IVec3,
        rel_paths: I,
    ) -> RegionSelectionPlan
    where
        I: IntoIterator<Item = &'a str>,
    {
        plan_dimension_region_files(dimension, min_block, max_block, rel_paths)
    }

    /// Resolves the region directory for a given dimension name.
    pub fn resolve_dimension_region_dir(save_dir: &Path, dimension: &str) -> Option<PathBuf> {
        let dim_clean = dimension.trim().to_lowercase();

        // If the path itself is already a region folder
        if save_dir.is_dir() && save_dir.file_name().is_some_and(|f| f == "region") {
            return Some(save_dir.to_path_buf());
        }

        match dim_clean.as_str() {
            "overworld" | "minecraft:overworld" => {
                let p1 = save_dir.join("region");
                if p1.is_dir() {
                    return Some(p1);
                }
                let p2 = save_dir.join("dimensions/minecraft/overworld/region");
                if p2.is_dir() {
                    return Some(p2);
                }
            }
            "nether" | "the_nether" | "minecraft:the_nether" | "dim-1" => {
                let modern = save_dir.join("dimensions/minecraft/the_nether/region");
                if modern.is_dir() {
                    return Some(modern);
                }
                let classic = save_dir.join("DIM-1/region");
                if classic.is_dir() {
                    return Some(classic);
                }
            }
            "end" | "the_end" | "minecraft:the_end" | "dim1" => {
                let modern = save_dir.join("dimensions/minecraft/the_end/region");
                if modern.is_dir() {
                    return Some(modern);
                }
                let classic = save_dir.join("DIM1/region");
                if classic.is_dir() {
                    return Some(classic);
                }
            }
            custom => {
                let parts: Vec<&str> = custom.split(':').collect();
                if parts.len() == 2 {
                    let p = save_dir.join(format!("dimensions/{}/{}/region", parts[0], parts[1]));
                    if p.is_dir() {
                        return Some(p);
                    }
                } else {
                    let p = save_dir.join(format!("dimensions/minecraft/{}/region", custom));
                    if p.is_dir() {
                        return Some(p);
                    }
                }
            }
        }

        // Fallback: check direct region folder
        let direct_region = save_dir.join("region");
        if direct_region.is_dir() {
            Some(direct_region)
        } else {
            None
        }
    }

    /// Loads only the required chunk sections within `[min_block, max_block]` into a target `VoxelStorage`.
    ///
    /// Performs direct-seek MCA reads, uncompressing only intersecting chunks and Y sections.
    /// Returns the number of loaded chunk sections.
    pub fn load_box_into_storage(
        save_dir: &Path,
        dimension: &str,
        min_block: IVec3,
        max_block: IVec3,
        storage: &mut VoxelStorage,
    ) -> Result<usize, SaveError> {
        Self::load_box_into_storage_with_progress(
            save_dir, dimension, min_block, max_block, storage, None, None,
        )
    }

    /// Loads only the required chunk sections within `[min_block, max_block]` into a target
    /// `VoxelStorage` with optional `target_data_version` (from the active base pack's
    /// `version.json` `world_version`) and progress reporting.
    pub fn load_box_into_storage_with_progress(
        save_dir: &Path,
        dimension: &str,
        min_block: IVec3,
        max_block: IVec3,
        storage: &mut VoxelStorage,
        target_data_version: Option<i32>,
        progress: Option<ProgressCallback>,
    ) -> Result<usize, SaveError> {
        let target_dv = target_data_version.unwrap_or(i32::MAX);
        let region_dir = Self::resolve_dimension_region_dir(save_dir, dimension)
            .ok_or_else(|| SaveError::RegionDirNotFound(save_dir.to_path_buf()))?;

        let sel = BoxSelectionBounds::from_corners(min_block, max_block);
        let throttler = ProgressThrottler::new("load_chunks", sel.total_chunks, progress)
            .with_prefix("Loading chunk");

        let mut plans: Vec<RegionPlan> = Vec::new();
        for rx in sel.min_reg_x..=sel.max_reg_x {
            for rz in sel.min_reg_z..=sel.max_reg_z {
                let mca_path = region_dir.join(format!("r.{}.{}.mca", rx, rz));
                if !mca_path.exists() {
                    continue;
                }
                plans.push(RegionPlan {
                    path: mca_path,
                    xs: sel.region_chunk_range_x(rx),
                    zs: sel.region_chunk_range_z(rz),
                });
            }
        }

        #[cfg(feature = "parallel")]
        let decoded: Result<Vec<Vec<(IVec3, SectionStorage)>>, SaveError> = {
            use rayon::prelude::*;
            mtk_core::threading::install(|| {
                plans
                    .par_iter()
                    .map(|plan| decode_region_file(plan, &sel, target_dv))
                    .collect()
            })
        };

        #[cfg(not(feature = "parallel"))]
        let decoded: Result<Vec<Vec<(IVec3, SectionStorage)>>, SaveError> = plans
            .iter()
            .map(|plan| decode_region_file(plan, &sel, target_dv))
            .collect();

        let loaded_sections =
            finalize_loaded_sections(storage, decoded?, &sel, &throttler, progress);

        // Load static entities (paintings, item frames) with per-chunk fallback:
        // prefer 1.17+ `entities/r.X.Z.mca`, falling back per-chunk to pre-1.17 `Level.Entities`
        // inside `region/r.X.Z.mca` so partially-upgraded worlds never lose unvisited chunks.
        let entities_dir = region_dir
            .parent()
            .map(|p| p.join("entities"))
            .filter(|p| p.is_dir());
        let static_entities =
            load_static_entities_in_box(entities_dir.as_deref(), &region_dir, &sel, target_dv)?;
        let mut referenced_map_ids = std::collections::HashSet::new();
        for entity in static_entities {
            if let mtk_model::StaticEntityKind::ItemFrame {
                item: Some(ref framed),
                ..
            } = entity.kind
            {
                if let Some(map_id) = framed.map_id {
                    referenced_map_ids.insert(map_id);
                }
            }
            storage.add_static_entity(entity);
        }

        // Load referenced filled maps from the world root `data/` directory (even when `save_dir`
        // points to a nested dimension directory like `DIM-1` or `dimensions/minecraft/the_nether`).
        let map_world_root = Self::find_level_dat(save_dir)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| save_dir.to_path_buf());
        for map_id in referenced_map_ids {
            if let Ok(map_data) = FilledMapData::read_from_world(&map_world_root, map_id) {
                storage.set_filled_map(map_id, map_data.decode_rgba8());
            }
        }

        Ok(loaded_sections)
    }

    /// Loads chunk sections within `[min_block, max_block]` from caller-supplied in-memory `.mca` buffers.
    pub fn load_box_from_regions_into_storage(
        regions: &[RegionBytes<'_>],
        external_chunks: &HashMap<(i32, i32), Vec<u8>>,
        min_block: IVec3,
        max_block: IVec3,
        storage: &mut VoxelStorage,
        progress: Option<ProgressCallback>,
    ) -> Result<usize, SaveError> {
        let sel = BoxSelectionBounds::from_corners(min_block, max_block);
        let throttler = ProgressThrottler::new("load_chunks", sel.total_chunks, progress)
            .with_prefix("Loading chunk");

        let decode_one =
            |region: &RegionBytes<'_>| -> Result<Vec<(IVec3, SectionStorage)>, SaveError> {
                if region.data.is_empty() {
                    return Ok(Vec::new());
                }
                let label = format!("r.{}.{}.mca", region.rx, region.rz);
                let mut region_file = RegionFile::from_bytes(region.data, &label, external_chunks)?;
                decode_region_reader(
                    &mut region_file,
                    sel.region_chunk_range_x(region.rx),
                    sel.region_chunk_range_z(region.rz),
                    &sel,
                    i32::MAX,
                )
            };

        #[cfg(feature = "parallel")]
        let decoded: Result<Vec<Vec<(IVec3, SectionStorage)>>, SaveError> = {
            use rayon::prelude::*;
            mtk_core::threading::install(|| regions.par_iter().map(decode_one).collect())
        };

        #[cfg(not(feature = "parallel"))]
        let decoded: Result<Vec<Vec<(IVec3, SectionStorage)>>, SaveError> =
            regions.iter().map(decode_one).collect();

        Ok(finalize_loaded_sections(
            storage, decoded?, &sel, &throttler, progress,
        ))
    }
}

fn finalize_loaded_sections(
    storage: &mut VoxelStorage,
    decoded: Vec<Vec<(IVec3, SectionStorage)>>,
    sel: &BoxSelectionBounds,
    throttler: &ProgressThrottler,
    progress: Option<ProgressCallback>,
) -> usize {
    let mut loaded_sections = 0usize;
    for sections in decoded {
        for (coord, section) in sections {
            storage.set_section(coord.x, coord.y, coord.z, section);
            loaded_sections += 1;
        }
    }

    throttler.inc_by(sel.total_chunks);

    let size_x = (sel.true_max.x - sel.true_min.x + 1).max(1);
    let size_y = (sel.true_max.y - sel.true_min.y + 1).max(1);
    let size_z = (sel.true_max.z - sel.true_min.z + 1).max(1);
    storage.set_bounds(
        sel.true_min.x,
        sel.true_min.y,
        sel.true_min.z,
        size_x,
        size_y,
        size_z,
    );
    storage.finalize_biome_metadata();

    if let Some(cb) = progress {
        cb(ProgressReport::new(
            "load_chunks",
            sel.total_chunks,
            sel.total_chunks,
            format!(
                "Loaded {loaded_sections} chunk sections from {} chunks",
                sel.total_chunks
            ),
        ));
    }

    loaded_sections
}

#[cfg(test)]
mod tests;
