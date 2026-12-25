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
use crate::format::chunk::ChunkParser;
use crate::format::region::{RawCompressedChunk, RegionFile};

const MAX_CACHED_MCA_FILES: usize = 64;

pub(super) struct RegionHandleCache {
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

    pub(super) fn get_or_open(
        &mut self,
        mca_rx: i32,
        mca_rz: i32,
    ) -> Option<&mut RegionFile<'static, File>> {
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
    pub(super) dimension_key: String,
    pub(super) target_data_version: i32,
    pub(super) bounds: BoxSelectionBounds,
    pub(super) map_world_root: PathBuf,
    pub(super) region_cache: RegionHandleCache,
    pub(super) entity_cache: Option<RegionHandleCache>,
    pub(super) loaded_map_ids: HashSet<i32>,
    pub(super) chunk_raw_hashes: HashMap<(i32, i32), u64>,
    pub(super) filled_maps_dir_fp: Option<u64>,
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
        let dimension_key = super::normalize_dimension(Some(dimension));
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
            dimension_key,
            target_data_version: target_dv,
            bounds,
            map_world_root,
            region_cache: RegionHandleCache::new(region_dir),
            entity_cache: entities_dir.map(RegionHandleCache::new),
            loaded_map_ids: HashSet::new(),
            chunk_raw_hashes: HashMap::new(),
            filled_maps_dir_fp: None,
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
    ///
    /// Groups disk reads by `.mca` region file, then runs decompression and NBT parsing in parallel.
    pub fn load_chunks(&mut self, chunks: &[(i32, i32)]) -> Result<LoadedChunkWindow, SaveError> {
        let mut sorted: Vec<(i32, i32)> = chunks
            .iter()
            .copied()
            .filter(|&(cx, cz)| {
                cx >= self.bounds.min_sec_x
                    && cx <= self.bounds.max_sec_x
                    && cz >= self.bounds.min_sec_z
                    && cz <= self.bounds.max_sec_z
            })
            .collect();
        sorted.sort_unstable_by_key(|&(cx, cz)| (cx >> 5, cz >> 5, cz, cx));
        sorted.dedup();

        let mut raw_chunks: Vec<(Option<RawCompressedChunk>, Option<RawCompressedChunk>)> =
            Vec::with_capacity(sorted.len());
        for (cx, cz) in sorted {
            let mca_rx = cx >> 5;
            let mca_rz = cz >> 5;
            let chunk_raw = if let Some(rf) = self.region_cache.get_or_open(mca_rx, mca_rz) {
                if rf.has_chunk(cx, cz) {
                    rf.read_chunk_raw(cx, cz)?
                } else {
                    None
                }
            } else {
                None
            };
            let entity_raw = if let Some(ref mut ec) = self.entity_cache {
                if let Some(erf) = ec.get_or_open(mca_rx, mca_rz) {
                    if erf.has_chunk(cx, cz) {
                        erf.read_chunk_raw(cx, cz)?
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if chunk_raw.is_some() || entity_raw.is_some() {
                raw_chunks.push((chunk_raw, entity_raw));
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

        let parse_one = |(chunk_opt, ent_opt): &(
            Option<RawCompressedChunk>,
            Option<RawCompressedChunk>,
        )|
         -> Result<
            (
                Vec<(IVec3, SectionStorage)>,
                Vec<mtk_model::StaticEntityData>,
            ),
            SaveError,
        > {
            let chunk_bytes = match chunk_opt.as_ref() {
                Some(raw) => Some(RegionFile::<File>::decompress_raw(raw)?),
                None => None,
            };
            let ent_bytes = match ent_opt.as_ref() {
                Some(raw) => Some(RegionFile::<File>::decompress_raw(raw)?),
                None => None,
            };
            let secs = match chunk_bytes.as_deref() {
                Some(bytes) => parse_and_clip_chunk_sections(bytes, &sel, target_dv)?,
                None => Vec::new(),
            };
            let ent_bytes_opt = ent_bytes.as_deref().or(chunk_bytes.as_deref());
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

    /// Fast block-only chunk decoder with per-chunk fault isolation (skips `entities/*.mca`
    /// and filled maps) for real-time viewport streaming.
    ///
    /// A corrupted or unreadable chunk is skipped individually instead of failing the batch,
    /// and all Zlib/LZ4 decompression and NBT section parsing execute in parallel.
    pub fn load_chunk_sections_only(
        &mut self,
        chunks: &[(i32, i32)],
    ) -> Vec<(IVec3, SectionStorage)> {
        let mut sorted: Vec<(i32, i32)> = chunks
            .iter()
            .copied()
            .filter(|&(cx, cz)| {
                cx >= self.bounds.min_sec_x
                    && cx <= self.bounds.max_sec_x
                    && cz >= self.bounds.min_sec_z
                    && cz <= self.bounds.max_sec_z
            })
            .collect();
        sorted.sort_unstable_by_key(|&(cx, cz)| (cx >> 5, cz >> 5, cz, cx));
        sorted.dedup();

        let mut raw_chunks: Vec<RawCompressedChunk> = Vec::with_capacity(sorted.len());
        for (cx, cz) in sorted {
            let mca_rx = cx >> 5;
            let mca_rz = cz >> 5;
            if let Some(rf) = self.region_cache.get_or_open(mca_rx, mca_rz) {
                if rf.has_chunk(cx, cz) {
                    if let Ok(Some(raw)) = rf.read_chunk_raw(cx, cz) {
                        raw_chunks.push(raw);
                    }
                }
            }
        }

        if raw_chunks.is_empty() {
            return Vec::new();
        }

        let min_sec_y = self.bounds.min_sec_y;
        let max_sec_y = self.bounds.max_sec_y;
        let target_dv = self.target_data_version;

        let decode_one = |raw: &RawCompressedChunk| -> Vec<(IVec3, SectionStorage)> {
            let Ok(bytes) = RegionFile::<File>::decompress_raw(raw) else {
                return Vec::new();
            };
            let Ok(sections) =
                ChunkParser::parse_chunk_to_target(&bytes, min_sec_y, max_sec_y, target_dv)
            else {
                return Vec::new();
            };
            sections.into_iter().map(|s| (s.coord, s)).collect()
        };

        #[cfg(feature = "parallel")]
        let decoded: Vec<Vec<(IVec3, SectionStorage)>> = {
            use rayon::prelude::*;
            mtk_core::threading::install(|| raw_chunks.par_iter().map(decode_one).collect())
        };

        #[cfg(not(feature = "parallel"))]
        let decoded: Vec<Vec<(IVec3, SectionStorage)>> =
            raw_chunks.iter().map(decode_one).collect();

        let total: usize = decoded.iter().map(Vec::len).sum();
        let mut out = Vec::with_capacity(total);
        for secs in decoded {
            out.extend(secs);
        }
        out
    }

    /// Fault-isolated decoder for static entities (`entities/*.mca`, with pre-1.17 fallback to
    /// `region/*.mca`) and newly referenced filled maps (`data/map_<id>.dat`).
    ///
    /// Intended for progressive viewport streaming (e.g. `mtk-gui selector` LOD 0 `Near` upgrades)
    /// where distant LOD tiers skip entity files completely and only nearby chunks load paintings,
    /// item frames, and filled maps.
    pub fn load_chunk_entities_and_maps(
        &mut self,
        chunks: &[(i32, i32)],
    ) -> (
        HashMap<(i32, i32), Vec<mtk_model::StaticEntityData>>,
        HashMap<i32, Vec<u8>>,
    ) {
        let mut sorted: Vec<(i32, i32)> = chunks
            .iter()
            .copied()
            .filter(|&(cx, cz)| {
                cx >= self.bounds.min_sec_x
                    && cx <= self.bounds.max_sec_x
                    && cz >= self.bounds.min_sec_z
                    && cz <= self.bounds.max_sec_z
            })
            .collect();
        sorted.sort_unstable_by_key(|&(cx, cz)| (cx >> 5, cz >> 5, cz, cx));
        sorted.dedup();

        let mut raw_entries: Vec<((i32, i32), RawCompressedChunk)> =
            Vec::with_capacity(sorted.len());
        for (cx, cz) in &sorted {
            let mca_rx = cx >> 5;
            let mca_rz = cz >> 5;
            let ent_raw = if let Some(ref mut ec) = self.entity_cache {
                ec.get_or_open(mca_rx, mca_rz).and_then(|erf| {
                    erf.has_chunk(*cx, *cz)
                        .then(|| erf.read_chunk_raw(*cx, *cz).ok().flatten())
                        .flatten()
                })
            } else {
                // Pre-1.17 worlds store entities inside `region/*.mca`.
                self.region_cache
                    .get_or_open(mca_rx, mca_rz)
                    .and_then(|rf| {
                        rf.has_chunk(*cx, *cz)
                            .then(|| rf.read_chunk_raw(*cx, *cz).ok().flatten())
                            .flatten()
                    })
            };
            if let Some(raw) = ent_raw {
                raw_entries.push(((*cx, *cz), raw));
            }
        }

        let mut by_chunk: HashMap<(i32, i32), Vec<mtk_model::StaticEntityData>> =
            HashMap::with_capacity(sorted.len());
        for coord in sorted {
            by_chunk.insert(coord, Vec::new());
        }

        if raw_entries.is_empty() {
            return (by_chunk, HashMap::new());
        }

        let sel = self.bounds;
        let target_dv = self.target_data_version;
        let decode_one = |((cx, cz), raw): &((i32, i32), RawCompressedChunk)| -> (
            (i32, i32),
            Vec<mtk_model::StaticEntityData>,
        ) {
            let Ok(bytes) = RegionFile::<File>::decompress_raw(raw) else {
                return ((*cx, *cz), Vec::new());
            };
            let ents =
                parse_and_clip_chunk_static_entities(&bytes, &sel, target_dv).unwrap_or_default();
            ((*cx, *cz), ents)
        };

        #[cfg(feature = "parallel")]
        let parsed: Vec<((i32, i32), Vec<mtk_model::StaticEntityData>)> = {
            use rayon::prelude::*;
            mtk_core::threading::install(|| raw_entries.par_iter().map(decode_one).collect())
        };

        #[cfg(not(feature = "parallel"))]
        let parsed: Vec<((i32, i32), Vec<mtk_model::StaticEntityData>)> =
            raw_entries.iter().map(decode_one).collect();

        let mut new_map_ids = Vec::new();
        for (coord, ents) in parsed {
            for ent in &ents {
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
            }
            by_chunk.insert(coord, ents);
        }

        let mut filled_maps = HashMap::new();
        for map_id in new_map_ids {
            if let Ok(map_data) = FilledMapData::read_from_world(&self.map_world_root, map_id) {
                filled_maps.insert(map_id, map_data.decode_rgba8());
            }
        }

        (by_chunk, filled_maps)
    }
}
