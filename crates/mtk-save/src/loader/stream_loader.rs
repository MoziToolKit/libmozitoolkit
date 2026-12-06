use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};

use glam::IVec3;
use mtk_voxel_storage::SectionStorage;

use super::plan::BoxSelectionBounds;
use super::region_io::{parse_and_clip_chunk_sections, parse_and_clip_chunk_static_entities};
use super::SaveLoader;
use crate::entities::map::FilledMapData;
use crate::error::SaveError;
use crate::format::region::RegionFile;

const MAX_CACHED_MCA_FILES: usize = 16;

struct RegionHandleCache {
    dir: PathBuf,
    files: HashMap<(i32, i32), Option<RegionFile<'static, File>>>,
    order: VecDeque<(i32, i32)>,
}

impl RegionHandleCache {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            files: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get_or_open(&mut self, mca_rx: i32, mca_rz: i32) -> Option<&mut RegionFile<'static, File>> {
        let key = (mca_rx, mca_rz);
        if !self.files.contains_key(&key) {
            if self.order.len() >= MAX_CACHED_MCA_FILES {
                if let Some(evict_key) = self.order.pop_front() {
                    self.files.remove(&evict_key);
                }
            }
            let path = self.dir.join(format!("r.{mca_rx}.{mca_rz}.mca"));
            let handle = if path.is_file() {
                RegionFile::open(&path).ok()
            } else {
                None
            };
            self.files.insert(key, handle);
            self.order.push_back(key);
        }
        self.files.get_mut(&key).and_then(|opt| opt.as_mut())
    }
}

/// Decoded sections, static entities, and referenced filled maps for one rolling chunk window.
pub struct LoadedChunkWindow {
    pub sections: Vec<(IVec3, SectionStorage)>,
    pub static_entities: Vec<mtk_model::StaticEntityData>,
    pub filled_maps: HashMap<i32, Vec<u8>>,
}

/// On-demand chunk-windowed Minecraft Anvil loader for rolling region streaming.
///
/// Opens `.mca` files lazily with a bounded handle cache and decompresses/parses only the
/// requested chunk columns `(cx, cz)` intersecting the selection bounding box.
pub struct SaveBoxStreamLoader {
    target_data_version: i32,
    bounds: BoxSelectionBounds,
    map_world_root: PathBuf,
    region_cache: RegionHandleCache,
    entity_cache: Option<RegionHandleCache>,
    loaded_map_ids: HashSet<i32>,
}

impl SaveBoxStreamLoader {
    /// Initializes a windowed Anvil loader for `[min_block, max_block]` in `dimension`.
    pub fn open(
        save_dir: &Path,
        dimension: &str,
        min_block: IVec3,
        max_block: IVec3,
        target_data_version: Option<i32>,
    ) -> Result<Self, SaveError> {
        let target_dv = target_data_version.unwrap_or(i32::MAX);
        let region_dir = SaveLoader::resolve_dimension_region_dir(save_dir, dimension)
            .ok_or_else(|| SaveError::RegionDirNotFound(save_dir.to_path_buf()))?;
        let entities_dir = region_dir
            .parent()
            .map(|p| p.join("entities"))
            .filter(|p| p.is_dir());
        let map_world_root = SaveLoader::find_level_dat(save_dir)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| save_dir.to_path_buf());
        let bounds = BoxSelectionBounds::from_corners(min_block, max_block);

        Ok(Self {
            target_data_version: target_dv,
            bounds,
            map_world_root,
            region_cache: RegionHandleCache::new(region_dir),
            entity_cache: entities_dir.map(RegionHandleCache::new),
            loaded_map_ids: HashSet::new(),
        })
    }

    /// Inclusive block bounds `(min_x, min_y, min_z, size_x, size_y, size_z)` of the selection.
    #[inline]
    pub fn selection_bounds(&self) -> (i32, i32, i32, i32, i32, i32) {
        let size_x = (self.bounds.true_max.x - self.bounds.true_min.x + 1).max(1);
        let size_y = (self.bounds.true_max.y - self.bounds.true_min.y + 1).max(1);
        let size_z = (self.bounds.true_max.z - self.bounds.true_min.z + 1).max(1);
        (
            self.bounds.true_min.x,
            self.bounds.true_min.y,
            self.bounds.true_min.z,
            size_x,
            size_y,
            size_z,
        )
    }

    /// Inclusive chunk coordinate rectangle `(min_cx, max_cx, min_cz, max_cz)`.
    #[inline]
    pub fn chunk_range(&self) -> (i32, i32, i32, i32) {
        (
            self.bounds.min_sec_x,
            self.bounds.max_sec_x,
            self.bounds.min_sec_z,
            self.bounds.max_sec_z,
        )
    }

    /// Inclusive `(rx, rz)` macro-region coordinate rectangle for `region_chunks`.
    #[inline]
    pub fn region_range(&self, region_chunks: i32) -> (i32, i32, i32, i32) {
        (
            self.bounds.min_sec_x.div_euclid(region_chunks),
            self.bounds.max_sec_x.div_euclid(region_chunks),
            self.bounds.min_sec_z.div_euclid(region_chunks),
            self.bounds.max_sec_z.div_euclid(region_chunks),
        )
    }

    /// Decodes only the requested chunk columns `(cx, cz)` falling inside the selection bounds.
    pub fn load_chunks(&mut self, chunks: &[(i32, i32)]) -> Result<LoadedChunkWindow, SaveError> {
        let mut raw_chunks: Vec<(Option<Vec<u8>>, Option<Vec<u8>>)> = Vec::new();
        for &(cx, cz) in chunks {
            if cx < self.bounds.min_sec_x
                || cx > self.bounds.max_sec_x
                || cz < self.bounds.min_sec_z
                || cz > self.bounds.max_sec_z
            {
                continue;
            }
            let mca_rx = cx >> 5;
            let mca_rz = cz >> 5;
            let chunk_bytes = if let Some(rf) = self.region_cache.get_or_open(mca_rx, mca_rz) {
                if rf.has_chunk(cx, cz) {
                    rf.read_chunk_decompressed(cx, cz)?
                } else {
                    None
                }
            } else {
                None
            };
            let entity_bytes = if let Some(ref mut ec) = self.entity_cache {
                if let Some(erf) = ec.get_or_open(mca_rx, mca_rz) {
                    if erf.has_chunk(cx, cz) {
                        erf.read_chunk_decompressed(cx, cz)?
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if chunk_bytes.is_some() || entity_bytes.is_some() {
                raw_chunks.push((chunk_bytes, entity_bytes));
            }
        }

        if raw_chunks.is_empty() {
            return Ok(LoadedChunkWindow {
                sections: Vec::new(),
                static_entities: Vec::new(),
                filled_maps: HashMap::new(),
            });
        }

        let sel = self.bounds;
        let target_dv = self.target_data_version;

        let parse_one = |(chunk_opt, ent_opt): &(Option<Vec<u8>>, Option<Vec<u8>>)| -> Result<
            (
                Vec<(IVec3, SectionStorage)>,
                Vec<mtk_model::StaticEntityData>,
            ),
            SaveError,
        > {
            let secs = match chunk_opt.as_deref() {
                Some(bytes) => parse_and_clip_chunk_sections(bytes, &sel, target_dv)?,
                None => Vec::new(),
            };
            let ent_bytes_opt = ent_opt.as_deref().or(chunk_opt.as_deref());
            let ents = match ent_bytes_opt {
                Some(bytes) => parse_and_clip_chunk_static_entities(bytes, &sel, target_dv)?,
                None => Vec::new(),
            };
            Ok((secs, ents))
        };

        #[cfg(feature = "parallel")]
        let parsed: Vec<(
            Vec<(IVec3, SectionStorage)>,
            Vec<mtk_model::StaticEntityData>,
        )> = {
            use rayon::prelude::*;
            mtk_core::threading::install(|| {
                raw_chunks
                    .par_iter()
                    .map(parse_one)
                    .collect::<Result<Vec<_>, _>>()
            })?
        };

        #[cfg(not(feature = "parallel"))]
        let parsed: Vec<(
            Vec<(IVec3, SectionStorage)>,
            Vec<mtk_model::StaticEntityData>,
        )> = raw_chunks
            .iter()
            .map(parse_one)
            .collect::<Result<Vec<_>, _>>()?;

        let mut sections = Vec::new();
        let mut static_entities = Vec::new();
        let mut new_map_ids = Vec::new();

        for (secs, ents) in parsed {
            sections.extend(secs);
            for ent in ents {
                if let mtk_model::StaticEntityKind::ItemFrame {
                    item: Some(ref framed),
                    ..
                } = ent.kind
                {
                    if let Some(map_id) = framed.map_id {
                        if self.loaded_map_ids.insert(map_id) {
                            new_map_ids.push(map_id);
                        }
                    }
                }
                static_entities.push(ent);
            }
        }

        let mut filled_maps = HashMap::new();
        for map_id in new_map_ids {
            if let Ok(map_data) = FilledMapData::read_from_world(&self.map_world_root, map_id) {
                filled_maps.insert(map_id, map_data.decode_rgba8());
            }
        }

        Ok(LoadedChunkWindow {
            sections,
            static_entities,
            filled_maps,
        })
    }
}
