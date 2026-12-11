//! Frustum-aware background streaming `.mca` chunk loader, fast preview mesher,
//! heightmap cache, synchronized eviction, and unknown block collector.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use crossbeam_channel::{unbounded, Receiver, Sender};
use glam::{IVec3, Vec3};
use libmtk::{build_render_scene, RenderBatch};
use mtk_core::constants::voxel::block_index;
use mtk_core::{CoordinateSystem, WeldMode};
use mtk_cull::FaceCuller;
use mtk_material::{BiomeResolver, VanillaColormaps};
use mtk_model::BakedModelDatabase;
use mtk_package::AssetCacheReader;
use mtk_save::SaveBoxStreamLoader;
use mtk_texture::{AtlasAddressMap, RgbaBuffer};
use mtk_voxel::{
    get_section_padded_array, scan_unknown_blocks_in_sections, MesherConfig, SectionMesher,
    UnknownBlockStrategy, VoxelWorld,
};
use mtk_voxel_storage::{SectionStorage, VoxelStorage};

use crate::camera::Frustum;
use crate::state::gizmo::Ray;

/// Each streamed GPU tile covers `TILE_CHUNKS x TILE_CHUNKS` Minecraft chunks (`32 x 32` blocks).
pub const TILE_CHUNKS: i32 = 2;
pub const TILE_BLOCKS: i32 = TILE_CHUNKS * 16;

/// Preloaded asset bundle read once from `.mtkcache` (albedo & overlay atlases only).
pub struct SelectorAssets {
    pub model_db: Option<Arc<BakedModelDatabase>>,
    pub atlas_map: Option<Arc<AtlasAddressMap>>,
    pub biome_resolver: Option<Arc<BiomeResolver>>,
    pub colormaps: Option<Arc<VanillaColormaps>>,
    pub target_data_version: Option<i32>,
    /// Decoded RGBA8 albedo & overlay atlas textures keyed by chunk ID.
    pub atlas_textures: HashMap<String, RgbaBuffer>,
}

impl SelectorAssets {
    /// Loads models, atlas mapping, biome resolver, colormaps, and Albedo/Overlay textures from `.mtkcache`.
    pub fn load_from_cache(cache_path: Option<&Path>) -> Self {
        let Some(path) = cache_path else {
            return Self::empty();
        };
        let Ok(reader) = AssetCacheReader::open(path) else {
            return Self::empty();
        };

        let target_data_version = reader
            .manifest()
            .ok()
            .and_then(|m| m.base_world_version.map(|v| v as i32));
        let model_db = reader.load_models().ok().map(Arc::new);
        let atlas_map = reader.load_atlas_mapping().ok().map(Arc::new);
        let biome_resolver = reader.load_biome_resolver().ok().map(Arc::new);
        let colormaps = reader.load_colormaps().ok().flatten();

        // Only decode albedo & overlay atlas PNGs; skip PBR normal/ORM/aux to minimize startup time & VRAM.
        let mut atlas_textures = HashMap::new();
        for name in reader.texture_names() {
            let is_pbr_aux = name.ends_with("_normal")
                || name.ends_with("_orm")
                || name.ends_with("_aux")
                || name.ends_with("_specular")
                || name.ends_with("_height");
            if is_pbr_aux {
                continue;
            }
            if let Ok(rgba) = reader.read_texture_rgba(&name) {
                atlas_textures.insert(name, rgba);
            }
        }

        Self {
            model_db,
            atlas_map,
            biome_resolver,
            colormaps,
            target_data_version,
            atlas_textures,
        }
    }

    pub fn empty() -> Self {
        Self {
            model_db: None,
            atlas_map: None,
            biome_resolver: None,
            colormaps: None,
            target_data_version: None,
            atlas_textures: HashMap::new(),
        }
    }
}

/// Compact per-column top-block Y heightmap for a `32x32` tile (`i16::MIN` means empty column).
#[derive(Debug, Clone)]
pub struct TileHeightmap {
    pub tx: i32,
    pub tz: i32,
    /// Row-major `[local_z * 32 + local_x]`.
    pub max_y: Vec<i16>,
}

impl TileHeightmap {
    pub fn sample(&self, world_x: i32, world_z: i32) -> Option<i32> {
        let lx = world_x - self.tx * TILE_BLOCKS;
        let lz = world_z - self.tz * TILE_BLOCKS;
        if !(0..TILE_BLOCKS).contains(&lx) || !(0..TILE_BLOCKS).contains(&lz) {
            return None;
        }
        let y = self.max_y[(lz as usize) * (TILE_BLOCKS as usize) + (lx as usize)];
        (y > i16::MIN).then_some(y as i32)
    }
}

/// Completed meshed tile ready for GPU upload.
pub struct StreamedTile {
    pub generation: u64,
    pub tx: i32,
    pub tz: i32,
    pub batches: Vec<RenderBatch>,
    pub heightmap: TileHeightmap,
    pub unknown_states: Vec<String>,
}

/// Commands sent from UI/main thread to the background chunk streamer.
pub enum StreamCommand {
    UpdateView {
        generation: u64,
        dimension: String,
        frustum: Frustum,
        eye_pos: Vec3,
        target_pos: Vec3,
        radius_chunks: i32,
    },
    EvictTiles {
        generation: u64,
        tiles: Vec<(i32, i32)>,
    },
    Shutdown,
}

/// Background chunk streaming handle consumed by the render loop.
pub struct ChunkStreamer {
    cmd_tx: Sender<StreamCommand>,
    tile_rx: Receiver<StreamedTile>,
    generation: u64,
    last_dimension: String,
    last_eye: Option<Vec3>,
    last_target: Option<Vec3>,
    last_yaw_pitch: Option<(f32, f32)>,
    last_radius: i32,
    /// Fast terrain heightmaps for instant raycast picking.
    pub heightmaps: HashMap<(i32, i32), TileHeightmap>,
}

impl ChunkStreamer {
    pub fn spawn(
        world_dir: PathBuf,
        model_db: Option<Arc<BakedModelDatabase>>,
        atlas_map: Option<Arc<AtlasAddressMap>>,
        biome_resolver: Option<Arc<BiomeResolver>>,
        colormaps: Option<Arc<VanillaColormaps>>,
        target_data_version: Option<i32>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<StreamCommand>();
        let (tile_tx, tile_rx) = unbounded::<StreamedTile>();

        let _ = thread::Builder::new()
            .name("mtk-selector-chunks".to_string())
            .spawn(move || {
                worker_loop(
                    world_dir,
                    model_db,
                    atlas_map,
                    biome_resolver,
                    colormaps,
                    target_data_version,
                    cmd_rx,
                    tile_tx,
                );
            });

        Self {
            cmd_tx,
            tile_rx,
            generation: 0,
            last_dimension: String::new(),
            last_eye: None,
            last_target: None,
            last_yaw_pitch: None,
            last_radius: 0,
            heightmaps: HashMap::new(),
        }
    }

    /// Updates streaming frustum/focus whenever dimension changes or camera moves/rotates meaningfully.
    #[allow(clippy::too_many_arguments)]
    pub fn update_view(
        &mut self,
        dimension: &str,
        frustum: Frustum,
        eye_pos: Vec3,
        target_pos: Vec3,
        yaw: f32,
        pitch: f32,
        radius_chunks: i32,
    ) {
        let dim_changed = self.last_dimension != dimension;
        let moved_enough = self
            .last_eye
            .is_none_or(|e| e.distance_squared(eye_pos) > 16.0)
            || self
                .last_target
                .is_none_or(|t| t.distance_squared(target_pos) > 16.0);
        let turned_enough = self
            .last_yaw_pitch
            .is_none_or(|(ly, lp)| (ly - yaw).abs() > 0.03 || (lp - pitch).abs() > 0.03);

        if !dim_changed && !moved_enough && !turned_enough && self.last_radius == radius_chunks {
            return;
        }
        if dim_changed {
            self.generation += 1;
            self.last_dimension = dimension.to_string();
            self.heightmaps.clear();
        }
        self.last_eye = Some(eye_pos);
        self.last_target = Some(target_pos);
        self.last_yaw_pitch = Some((yaw, pitch));
        self.last_radius = radius_chunks;

        let _ = self.cmd_tx.send(StreamCommand::UpdateView {
            generation: self.generation,
            dimension: dimension.to_string(),
            frustum,
            eye_pos,
            target_pos,
            radius_chunks,
        });
    }

    /// Informs the background streamer that the GPU cache evicted these tiles so they can be
    /// re-streamed whenever they re-enter the camera frustum.
    pub fn notify_evicted(&mut self, tiles: &[(i32, i32)]) {
        if tiles.is_empty() {
            return;
        }
        for key in tiles {
            self.heightmaps.remove(key);
        }
        let _ = self.cmd_tx.send(StreamCommand::EvictTiles {
            generation: self.generation,
            tiles: tiles.to_vec(),
        });
    }

    /// Drains ready tiles (capped per frame to keep UI smooth during fast streaming).
    pub fn poll_tiles(&mut self, max_per_frame: usize) -> Vec<StreamedTile> {
        let mut out = Vec::new();
        while out.len() < max_per_frame {
            let Ok(tile) = self.tile_rx.try_recv() else {
                break;
            };
            if tile.generation != self.generation {
                continue;
            }
            self.heightmaps
                .insert((tile.tx, tile.tz), tile.heightmap.clone());
            out.push(tile);
        }
        out
    }

    /// Fast raymarch against loaded tile heightmaps to pick a block surface coordinate.
    pub fn raycast_surface(
        &self,
        ray: Ray,
        max_dist: f32,
        y_clip: Option<i32>,
    ) -> Option<[i32; 3]> {
        if self.heightmaps.is_empty() {
            return None;
        }
        let step = 0.5_f32;
        let mut t = 0.5_f32;
        while t <= max_dist {
            let p: Vec3 = ray.origin + ray.dir * t;
            let bx = p.x.floor() as i32;
            let bz = p.z.floor() as i32;
            let tx = bx.div_euclid(TILE_BLOCKS);
            let tz = bz.div_euclid(TILE_BLOCKS);
            if let Some(hm) = self.heightmaps.get(&(tx, tz)) {
                if let Some(mut top_y) = hm.sample(bx, bz) {
                    if let Some(clip) = y_clip {
                        top_y = top_y.min(clip);
                    }
                    if p.y <= (top_y as f32 + 1.0) {
                        return Some([bx, top_y, bz]);
                    }
                }
            }
            t += step;
        }
        None
    }
}

impl Drop for ChunkStreamer {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(StreamCommand::Shutdown);
    }
}

fn tile_world_aabb(tx: i32, tz: i32) -> (Vec3, Vec3) {
    let x0 = (tx * TILE_BLOCKS) as f32;
    let z0 = (tz * TILE_BLOCKS) as f32;
    (
        Vec3::new(x0, -64.0, z0),
        Vec3::new(x0 + TILE_BLOCKS as f32, 320.0, z0 + TILE_BLOCKS as f32),
    )
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    world_dir: PathBuf,
    model_db: Option<Arc<BakedModelDatabase>>,
    atlas_map: Option<Arc<AtlasAddressMap>>,
    biome_resolver: Option<Arc<BiomeResolver>>,
    colormaps: Option<Arc<VanillaColormaps>>,
    target_data_version: Option<i32>,
    cmd_rx: Receiver<StreamCommand>,
    tile_tx: Sender<StreamedTile>,
) {
    let culler = FaceCuller::default();
    let config = MesherConfig {
        coordinate_system: CoordinateSystem::Minecraft,
        origin_centered: false,
        weld_mode: WeldMode::None,
        selection_bounds: None,
        enable_ao: true,
        exclude_hidden_volume: false,
        mesh_fluids: true,
        ctm_solver: None,
        atlas_address_map: atlas_map.clone(),
        biome_resolver: biome_resolver.clone(),
        colormaps: colormaps.clone(),
        custom_aliases: None,
        painting_variants: None,
        enable_alternate_blocks: false,
        enable_random_offsets: false,
        enable_animated_textures: false,
        unknown_block_strategy: UnknownBlockStrategy::FallbackCube,
        smooth_biome_blend: false,
        enable_greedy_meshing: true,
    };

    let mut active_gen: u64 = 0;
    let mut active_dim = String::new();
    let mut loader: Option<SaveBoxStreamLoader> = None;
    let mut decoded_chunks: HashMap<(i32, i32), Vec<(IVec3, SectionStorage)>> = HashMap::new();
    let mut decoded_order: VecDeque<(i32, i32)> = VecDeque::new();
    let mut built_tiles: HashSet<(i32, i32)> = HashSet::new();
    let mut queue: VecDeque<(i32, i32)> = VecDeque::new();

    const MAX_DECODED_CHUNKS: usize = 1024;

    loop {
        let first_cmd = if queue.is_empty() {
            match cmd_rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        } else {
            cmd_rx.try_recv().ok()
        };

        if let Some(cmd) = first_cmd {
            let mut pending_cmds = vec![cmd];
            while let Ok(next_cmd) = cmd_rx.try_recv() {
                pending_cmds.push(next_cmd);
            }

            let mut latest_view = None;
            for c in pending_cmds {
                match c {
                    StreamCommand::Shutdown => return,
                    StreamCommand::EvictTiles { generation, tiles } => {
                        if generation == active_gen {
                            for key in tiles {
                                built_tiles.remove(&key);
                            }
                        }
                    }
                    StreamCommand::UpdateView { .. } => {
                        latest_view = Some(c);
                    }
                }
            }

            if let Some(StreamCommand::UpdateView {
                generation,
                dimension,
                frustum,
                eye_pos,
                target_pos,
                radius_chunks,
            }) = latest_view
            {
                if generation != active_gen || dimension != active_dim {
                    active_gen = generation;
                    active_dim = dimension.clone();
                    decoded_chunks.clear();
                    decoded_order.clear();
                    built_tiles.clear();
                    loader = SaveBoxStreamLoader::open(
                        &world_dir,
                        &dimension,
                        IVec3::new(-30_000_000, -64, -30_000_000),
                        IVec3::new(30_000_000, 320, 30_000_000),
                        target_data_version,
                    )
                    .ok();
                }

                // Build a frustum-prioritized streaming queue centered on what the user is looking at (`target_pos`).
                queue.clear();
                let rad_chunks = radius_chunks.clamp(4, 28);
                let tile_rad = (rad_chunks + TILE_CHUNKS - 1) / TILE_CHUNKS;
                let max_dist_blocks = (rad_chunks * 16) as f32;
                let max_dist_sq = max_dist_blocks * max_dist_blocks;
                let safety_ring_sq = (TILE_BLOCKS as f32 * 2.2).powi(2);

                let tgt_tx = (target_pos.x.floor() as i32).div_euclid(TILE_BLOCKS);
                let tgt_tz = (target_pos.z.floor() as i32).div_euclid(TILE_BLOCKS);
                let eye_tx = (eye_pos.x.floor() as i32).div_euclid(TILE_BLOCKS);
                let eye_tz = (eye_pos.z.floor() as i32).div_euclid(TILE_BLOCKS);

                let scan_lo_tx = (tgt_tx - tile_rad).min(eye_tx - tile_rad).max(tgt_tx - 24);
                let scan_hi_tx = (tgt_tx + tile_rad).max(eye_tx + tile_rad).min(tgt_tx + 24);
                let scan_lo_tz = (tgt_tz - tile_rad).min(eye_tz - tile_rad).max(tgt_tz - 24);
                let scan_hi_tz = (tgt_tz + tile_rad).max(eye_tz + tile_rad).min(tgt_tz + 24);

                let mut visible_candidates: Vec<(f32, (i32, i32))> = Vec::new();
                let mut ring_candidates: Vec<(f32, (i32, i32))> = Vec::new();

                for tz in scan_lo_tz..=scan_hi_tz {
                    for tx in scan_lo_tx..=scan_hi_tx {
                        let key = (tx, tz);
                        if built_tiles.contains(&key) {
                            continue;
                        }
                        let cx = (tx * TILE_BLOCKS) as f32 + TILE_BLOCKS as f32 * 0.5;
                        let cz = (tz * TILE_BLOCKS) as f32 + TILE_BLOCKS as f32 * 0.5;
                        let dist_eye_sq = (cx - eye_pos.x).powi(2) + (cz - eye_pos.z).powi(2);
                        let dist_tgt_sq = (cx - target_pos.x).powi(2) + (cz - target_pos.z).powi(2);
                        let min_d_sq = dist_tgt_sq.min(dist_eye_sq);

                        if min_d_sq > max_dist_sq {
                            continue;
                        }

                        let (mn, mx) = tile_world_aabb(tx, tz);
                        if frustum.intersects_aabb(mn, mx) {
                            // Prioritize visible tiles closest to the user's focal target first.
                            visible_candidates.push((dist_tgt_sq, key));
                        } else if dist_tgt_sq <= safety_ring_sq {
                            // Small safety ring around orbit pivot streams after visible tiles.
                            ring_candidates.push((dist_tgt_sq, key));
                        }
                    }
                }

                visible_candidates
                    .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                ring_candidates
                    .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

                for (_, key) in visible_candidates {
                    queue.push_back(key);
                }
                for (_, key) in ring_candidates {
                    queue.push_back(key);
                }
            }
        }

        let Some((tx, tz)) = queue.pop_front() else {
            continue;
        };
        if built_tiles.contains(&(tx, tz)) {
            continue;
        }
        let Some(ref mut stream_loader) = loader else {
            continue;
        };

        // Ensure the 4x4 chunk neighborhood (inner 2x2 tile + 1-chunk neighbor apron) is decoded.
        let base_cx = tx * TILE_CHUNKS;
        let base_cz = tz * TILE_CHUNKS;
        let mut missing = Vec::new();
        for cz in (base_cz - 1)..=(base_cz + TILE_CHUNKS) {
            for cx in (base_cx - 1)..=(base_cx + TILE_CHUNKS) {
                if !decoded_chunks.contains_key(&(cx, cz)) {
                    missing.push((cx, cz));
                }
            }
        }

        if !missing.is_empty() {
            if let Ok(window) = stream_loader.load_chunks(&missing) {
                let mut grouped: HashMap<(i32, i32), Vec<(IVec3, SectionStorage)>> = HashMap::new();
                for &(cx, cz) in &missing {
                    grouped.insert((cx, cz), Vec::new());
                }
                for (coord, sec) in window.sections {
                    grouped
                        .entry((coord.x, coord.z))
                        .or_default()
                        .push((coord, sec));
                }
                for (key, secs) in grouped {
                    decoded_chunks.insert(key, secs);
                    decoded_order.push_back(key);
                }
                while decoded_order.len() > MAX_DECODED_CHUNKS {
                    if let Some(evict) = decoded_order.pop_front() {
                        decoded_chunks.remove(&evict);
                    }
                }
            }
        }

        // Assemble temporary neighborhood VoxelStorage for seamless padded section extraction.
        let mut tmp_storage = VoxelStorage::new();
        let mut target_coords = Vec::new();
        let mut target_sections_for_scan: Vec<&SectionStorage> = Vec::new();
        let mut heightmap = vec![i16::MIN; (TILE_BLOCKS * TILE_BLOCKS) as usize];

        for cz in (base_cz - 1)..=(base_cz + TILE_CHUNKS) {
            for cx in (base_cx - 1)..=(base_cx + TILE_CHUNKS) {
                let is_inner = cx >= base_cx
                    && cx < base_cx + TILE_CHUNKS
                    && cz >= base_cz
                    && cz < base_cz + TILE_CHUNKS;
                if let Some(secs) = decoded_chunks.get(&(cx, cz)) {
                    for (coord, sec) in secs {
                        tmp_storage.sections.insert(*coord, sec.clone());
                        if is_inner {
                            target_coords.push(*coord);
                            target_sections_for_scan.push(sec);
                            update_tile_heightmap(&mut heightmap, tx, tz, *coord, sec);
                        }
                    }
                }
            }
        }

        let unknown_states = if let (Some(mdb), Some(amap)) =
            (model_db.as_deref(), atlas_map.as_deref())
        {
            scan_unknown_blocks_in_sections(target_sections_for_scan, Some(mdb), Some(amap), None)
        } else {
            Vec::new()
        };

        let batches = if target_coords.is_empty() {
            Vec::new()
        } else {
            let padded: Vec<_> = target_coords
                .iter()
                .map(|&coord| get_section_padded_array(&tmp_storage, coord))
                .collect();

            let meshed = SectionMesher::mesh_sections_parallel_with_source_and_progress(
                &padded,
                &culler,
                |state| VoxelWorld::model_source_for_state(model_db.as_deref(), state),
                &config,
                None,
                None,
            )
            .unwrap_or_default();

            let mut merged_mesh = mtk_core::MeshData::new();
            for (_, sec_mesh) in meshed {
                if !sec_mesh.is_empty() {
                    merged_mesh.append_mesh(&sec_mesh);
                }
            }

            if merged_mesh.is_empty() {
                Vec::new()
            } else {
                build_render_scene(&merged_mesh, atlas_map.as_deref(), WeldMode::None).batches
            }
        };

        built_tiles.insert((tx, tz));
        let tile = StreamedTile {
            generation: active_gen,
            tx,
            tz,
            batches,
            heightmap: TileHeightmap {
                tx,
                tz,
                max_y: heightmap,
            },
            unknown_states,
        };
        if tile_tx.send(tile).is_err() {
            break;
        }
    }
}

fn update_tile_heightmap(
    heightmap: &mut [i16],
    tx: i32,
    tz: i32,
    sec_coord: IVec3,
    sec: &SectionStorage,
) {
    if sec.non_air_count == 0 {
        return;
    }
    let origin_x = sec_coord.x * 16 - tx * TILE_BLOCKS;
    let origin_z = sec_coord.z * 16 - tz * TILE_BLOCKS;
    let base_y = sec_coord.y * 16;

    for ly in (0..16).rev() {
        let wy = (base_y + ly) as i16;
        for lz in 0..16 {
            let tz_idx = (origin_z + lz) as usize;
            let row = tz_idx * (TILE_BLOCKS as usize);
            for lx in 0..16 {
                let idx = row + (origin_x + lx) as usize;
                if wy <= heightmap[idx] {
                    continue;
                }
                let pal = sec.voxels[block_index(lx as usize, ly as usize, lz as usize)];
                if pal != 0 {
                    heightmap[idx] = wy;
                }
            }
        }
    }
}
