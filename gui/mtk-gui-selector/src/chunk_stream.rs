//! Strict frustum-driven multi-LOD background `.mca` chunk streamer.
//!
//! Architecture inspired by Distant Horizons and Horizon-Rust:
//! - Only streams tiles that intersect the active camera frustum (never wastes work loading
//!   hidden rings behind the camera).
//! - Batches disk reads by `.mca` region file and runs Zlib/LZ4 decompression, NBT parsing,
//!   and tile meshing in parallel via Rayon with per-chunk fault isolation (one bad chunk never
//!   causes empty holes in neighboring chunks).
//! - Progressive LOD: rapidly fills the visible horizon with lightweight `.mtkcache`
//!   `average_color` 6-face cubes (LOD 1 / LOD 2), then seamlessly upgrades nearby tiles to
//!   full `BakedModelDatabase` + atlas-textured meshes (LOD 0) in-place.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use crossbeam_channel::{unbounded, Receiver, Sender};
use glam::{IVec3, Vec3};
use libmtk::{build_render_scene, RenderBatch};
use mtk_block_entity_textures::BlockEntityTextures;
use mtk_core::constants::voxel::block_index;
use mtk_core::{CoordinateSystem, WeldMode};
use mtk_ctm::CtmSolver;
use mtk_cull::FaceCuller;
use mtk_gui_core::{AssetFileKey, SharedAssetHub};
use mtk_material::{BiomeResolver, VanillaColormaps};
use mtk_model::{BakedModelDatabase, StaticEntityData};
use mtk_package::AssetCacheReader;
use mtk_save::{SaveBoxStreamLoader, SaveLoader};
use mtk_texture::{
    dynamic_chunk_texture_id, AtlasAddressMap, BannerBaker, RgbaBuffer, DYNAMIC_ATLAS_HEIGHT,
    DYNAMIC_ATLAS_WIDTH,
};
use mtk_voxel::{
    get_section_padded_array, scan_unknown_blocks_in_sections, BlockAppearanceResolver,
    BlockEntityTextureProvider, MesherConfig, SectionMesher, TextureResolveMode,
    UnknownBlockStrategy, VoxelWorld,
};
use mtk_voxel_storage::{SectionStorage, VoxelStorage};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use xxhash_rust::xxh64::xxh64;

use crate::camera::Frustum;
use crate::lod_mesher::{mesh_tile_clip_cap, mesh_tile_lod, LodLevel, LodMeshData};
use crate::state::gizmo::Ray;

/// Each streamed GPU tile covers `TILE_CHUNKS x TILE_CHUNKS` Minecraft chunks (`32 x 32` blocks).
pub const TILE_CHUNKS: i32 = 2;
pub const TILE_BLOCKS: i32 = TILE_CHUNKS * 16;

/// Automatic near-detail (LOD 0 full model + atlas) radius in chunks around the camera eye.
pub const DETAIL_RADIUS_CHUNKS: i32 = 16;
/// Automatic near-detail (LOD 0) radius in world blocks (`16 * 16 = 256` blocks).
pub const DETAIL_RADIUS_BLOCKS: f32 = (DETAIL_RADIUS_CHUNKS * 16) as f32;
/// Automatic LOD 1 (`Mid`, 1x1x1 flat cubes) outer radius in world blocks (`32` chunks).
const MID_RADIUS_BLOCKS: f32 = 32.0 * 16.0;
/// Automatic LOD 2 (`Far`, 2x2x2 macro-voxels) outer radius in world blocks (`64` chunks).
const FAR_RADIUS_BLOCKS: f32 = 64.0 * 16.0;

/// Staged progress report emitted while loading `.mtkcache` assets on a background thread.
#[derive(Debug, Clone)]
pub struct AssetLoadProgress {
    pub fraction: f32,
    pub stage_key: &'static str,
    pub stage_fallback: &'static str,
    pub detail: String,
}

/// Process-shareable asset bundle read once from `.mtkcache` (models, atlas map, CTM,
/// colormaps, banners, paintings, and deferred albedo/overlay RGBA buffers for GPU upload).
pub struct SharedSelectorAssets {
    pub cache_path: Option<PathBuf>,
    pub asset_key: Option<AssetFileKey>,
    pub model_db: Option<Arc<BakedModelDatabase>>,
    pub atlas_map: Option<Arc<AtlasAddressMap>>,
    pub biome_resolver: Option<Arc<BiomeResolver>>,
    pub colormaps: Option<Arc<VanillaColormaps>>,
    pub ctm_solver: Option<Arc<CtmSolver>>,
    pub painting_variants: Option<Arc<HashMap<String, (u8, u8, String)>>>,
    pub banner_baker: Option<Arc<BannerBaker>>,
    pub target_data_version: Option<i32>,
    /// Decoded RGBA8 albedo & overlay atlas textures consumed once on GPU upload.
    initial_atlas_rgba: Mutex<Option<HashMap<String, (u32, u32, Vec<u8>)>>>,
}

fn is_albedo_or_overlay_texture(name: &str) -> bool {
    let stem = name.strip_suffix(".png").unwrap_or(name);
    !(stem.ends_with("_normal")
        || stem.ends_with("_orm")
        || stem.ends_with("_aux")
        || stem.ends_with("_specular")
        || stem.ends_with("_height"))
}

fn decode_albedo_overlay_rgba_with_progress(
    reader: &AssetCacheReader,
    on_progress: &(impl Fn(AssetLoadProgress) + Sync),
) -> HashMap<String, (u32, u32, Vec<u8>)> {
    // Only decode albedo & overlay atlas PNGs; skip PBR normal/ORM/aux to minimize startup time & VRAM.
    let raw_pngs: Vec<(String, Vec<u8>)> = reader
        .texture_names()
        .into_iter()
        .filter(|name| is_albedo_or_overlay_texture(name))
        .filter_map(|name| reader.read_texture_png(&name).ok().map(|png| (name, png)))
        .collect();
    let total = raw_pngs.len();
    if total == 0 {
        return HashMap::new();
    }
    on_progress(AssetLoadProgress {
        fraction: 0.52,
        stage_key: "loading.assets_textures",
        stage_fallback: "Decoding texture atlases…",
        detail: format!("0 / {total}"),
    });
    let done = AtomicUsize::new(0);
    let decoded: Vec<(String, (u32, u32, Vec<u8>))> = mtk_core::threading::install(|| {
        raw_pngs
            .into_par_iter()
            .filter_map(|(name, png_bytes)| {
                let img = image::load_from_memory_with_format(&png_bytes, image::ImageFormat::Png)
                    .ok()?
                    .into_rgba8();
                let (w, h) = img.dimensions();
                let count = done.fetch_add(1, Ordering::Relaxed) + 1;
                let frac = 0.52 + 0.32 * (count as f32 / total as f32);
                on_progress(AssetLoadProgress {
                    fraction: frac,
                    stage_key: "loading.assets_textures",
                    stage_fallback: "Decoding texture atlases…",
                    detail: format!("{count} / {total}"),
                });
                Some((name, (w, h, img.into_raw())))
            })
            .collect()
    });
    decoded.into_iter().collect()
}

impl SharedSelectorAssets {
    /// Reuses a live shared asset bundle matching `cache_path`'s `(canonical_path, len, mtime_ns)`,
    /// or loads `.mtkcache` once and registers it in `hub` while reporting staged progress.
    pub fn load_or_reuse_with_progress(
        cache_path: Option<&Path>,
        hub: &SharedAssetHub,
        on_progress: impl Fn(AssetLoadProgress) + Sync,
    ) -> Arc<Self> {
        let asset_key = cache_path.and_then(AssetFileKey::from_path);
        if let Some(ref k) = asset_key {
            if let Some(existing) = hub.get_cpu::<Self>(k) {
                on_progress(AssetLoadProgress {
                    fraction: 0.85,
                    stage_key: "loading.assets_textures",
                    stage_fallback: "Decoding texture atlases…",
                    detail: String::new(),
                });
                return existing;
            }
        }
        hub.get_or_load_cpu(asset_key.as_ref(), || {
            let Some(path) = cache_path else {
                return Self::empty_inner();
            };
            on_progress(AssetLoadProgress {
                fraction: 0.20,
                stage_key: "loading.assets_models",
                stage_fallback: "Loading block models & atlases…",
                detail: String::new(),
            });
            let Ok(reader) = AssetCacheReader::open(path) else {
                return Self::empty_inner();
            };

            let target_data_version = reader
                .manifest()
                .ok()
                .and_then(|m| m.base_world_version.map(|v| v as i32));
            let model_db = reader.load_models().ok().map(Arc::new);
            let atlas_map = reader.load_atlas_mapping().ok().map(Arc::new);

            on_progress(AssetLoadProgress {
                fraction: 0.42,
                stage_key: "loading.assets_rules",
                stage_fallback: "Loading biomes & CTM rules…",
                detail: String::new(),
            });
            let biome_resolver = reader.load_biome_resolver().ok().map(Arc::new);
            let colormaps = reader.load_colormaps().ok().flatten();
            let ctm_solver = reader.load_ctm_solver().ok().flatten().map(Arc::new);
            let painting_variants = reader.load_painting_variants().ok().flatten().map(Arc::new);
            let banner_baker = reader.load_banner_baker().ok().map(Arc::new);
            let initial_atlas_rgba =
                decode_albedo_overlay_rgba_with_progress(&reader, &on_progress);

            Self {
                cache_path: Some(path.to_path_buf()),
                asset_key: asset_key.clone(),
                model_db,
                atlas_map,
                biome_resolver,
                colormaps,
                ctm_solver,
                painting_variants,
                banner_baker,
                target_data_version,
                initial_atlas_rgba: Mutex::new(Some(initial_atlas_rgba)),
            }
        })
    }

    fn empty_inner() -> Self {
        Self {
            cache_path: None,
            asset_key: None,
            model_db: None,
            atlas_map: None,
            biome_resolver: None,
            colormaps: None,
            ctm_solver: None,
            painting_variants: None,
            banner_baker: None,
            target_data_version: None,
            initial_atlas_rgba: Mutex::new(None),
        }
    }

    /// Consumes cached CPU RGBA atlas buffers once for GPU upload, freeing CPU RAM immediately.
    /// Re-decodes albedo/overlay PNGs from disk only if a GPU cache miss happens after consumption.
    pub fn take_or_decode_atlas_rgba(&self) -> HashMap<String, (u32, u32, Vec<u8>)> {
        if let Ok(mut guard) = self.initial_atlas_rgba.lock() {
            if let Some(rgba) = guard.take() {
                return rgba;
            }
        }
        let Some(ref path) = self.cache_path else {
            return HashMap::new();
        };
        let Ok(reader) = AssetCacheReader::open(path) else {
            return HashMap::new();
        };
        decode_albedo_overlay_rgba_with_progress(&reader, &|_| {})
    }

    /// Builds lightweight `Arc`-cloned asset handles for a window's background chunk streamer.
    pub fn to_streamer_assets(
        &self,
        skin_cache_dir: Option<PathBuf>,
        preview_flags: PreviewRemeshFlags,
    ) -> StreamerAssets {
        StreamerAssets {
            model_db: self.model_db.clone(),
            atlas_map: self.atlas_map.clone(),
            biome_resolver: self.biome_resolver.clone(),
            colormaps: self.colormaps.clone(),
            ctm_solver: self.ctm_solver.clone(),
            painting_variants: self.painting_variants.clone(),
            banner_baker: self.banner_baker.as_deref().cloned(),
            skin_cache_dir,
            target_data_version: self.target_data_version,
            preview_flags,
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

/// Payload carried by a completed streamed tile.
pub enum StreamedTilePayload {
    /// LOD 0: full textured models (`RenderBatch`es).
    Near(Vec<RenderBatch>),
    /// LOD 1 / LOD 2 / LOD 3: flat `average_color` greedy-meshed 6-face cubes.
    Lod { level: LodLevel, mesh: LodMeshData },
    /// Single-slice `+Y` cross-section cap sealing cut-open underground blocks at `clip_y`.
    ClipCap { clip_y: i32, mesh: LodMeshData },
}

/// Completed meshed tile ready for GPU upload.
pub struct StreamedTile {
    pub generation: u64,
    pub tx: i32,
    pub tz: i32,
    pub payload: StreamedTilePayload,
    pub heightmap: Option<TileHeightmap>,
    pub unknown_states: Option<Vec<String>>,
    /// Newly baked or updated runtime dynamic atlas chunks (`dynamic/chunk_<id>.png`) to upload
    /// before binding this tile's Near batches.
    pub dynamic_atlases: Vec<(String, RgbaBuffer)>,
}

/// Visualizable meshing flags that trigger an incremental in-memory Near-tile (LOD 0) rebuild.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewRemeshFlags {
    pub mesh_fluids: bool,
    pub enable_ctm: bool,
    pub enable_animated_textures: bool,
    pub smooth_biome_blend: bool,
}

impl PreviewRemeshFlags {
    #[inline]
    pub fn from_options(opts: &crate::protocol::MeshingOptions) -> Self {
        Self {
            mesh_fluids: opts.mesh_fluids,
            enable_ctm: opts.enable_ctm,
            enable_animated_textures: opts.enable_animated_textures,
            smooth_biome_blend: opts.smooth_biome_blend,
        }
    }
}

/// View snapshot driving strict viewport-footprint streaming & camera-eye LOD tier selection.
#[derive(Debug, Clone)]
pub struct StreamViewParams {
    pub dimension: String,
    pub frustum: Frustum,
    /// Horizontal world-space XZ footprint `(min_x, max_x, min_z, max_z)` visible in the window.
    pub viewport_xz: (f32, f32, f32, f32),
    pub eye_pos: Vec3,
    pub target_pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub top_down_ortho: bool,
    pub ortho_half_height: f32,
    /// Active Y-clip ceiling cut (`Some(y)` triggers solid cross-section cap streaming at `y`).
    pub y_clip: Option<i32>,
    /// Visualizable Near-tile meshing toggles (CTM, fluids, animated textures, smooth biome blend).
    pub preview_flags: PreviewRemeshFlags,
}

/// Commands sent from UI/main thread to the background chunk streamer.
enum StreamCommand {
    UpdateView {
        generation: u64,
        params: StreamViewParams,
    },
    EvictTiles {
        generation: u64,
        full_evicts: Vec<(i32, i32)>,
        near_evicts: Vec<(i32, i32)>,
    },
    ReloadAssets {
        generation: u64,
        assets: StreamerAssets,
    },
    Shutdown,
}

/// Computes the 3D distance from the camera `eye_pos` to the nearest point on tile `(tx, tz)`
/// at the terrain elevation band `[-64, ref_y]`.
///
/// Using camera-eye distance (rather than orbit-pivot distance) guarantees that in 3D mode the
/// blocks closest to the camera lens ALWAYS receive LOD 0 detail first, while zooming far out
/// naturally shifts distant terrain into LOD 1/2/3.
#[inline]
pub fn tile_distance_to_eye(tx: i32, tz: i32, eye_pos: Vec3, ref_y: f32) -> f32 {
    let x0 = (tx * TILE_BLOCKS) as f32;
    let z0 = (tz * TILE_BLOCKS) as f32;
    let nx = eye_pos.x.clamp(x0, x0 + TILE_BLOCKS as f32);
    let nz = eye_pos.z.clamp(z0, z0 + TILE_BLOCKS as f32);
    let top_y = ref_y.clamp(-64.0, 256.0);
    let ny = eye_pos.y.clamp(-64.0, top_y);
    Vec3::new(nx - eye_pos.x, ny - eye_pos.y, nz - eye_pos.z).length()
}

/// Computes the target LOD tier for a tile based on camera-eye 3D distance (in 3D mode) or
/// screen-space projection density `ortho_half_height` (in Top-Down Ortho mode).
#[inline]
pub fn desired_tile_lod(
    dist_eye_blocks: f32,
    detail_radius_blocks: f32,
    mid_radius_blocks: f32,
    far_radius_blocks: f32,
    top_down_ortho: bool,
    ortho_half_height: f32,
) -> LodLevel {
    if top_down_ortho {
        if ortho_half_height > 520.0 {
            return LodLevel::UltraFar;
        }
        if ortho_half_height > 240.0 {
            return LodLevel::Far;
        }
        if ortho_half_height > 112.0 {
            return LodLevel::Mid;
        }
        return LodLevel::Near;
    }
    if dist_eye_blocks <= detail_radius_blocks {
        LodLevel::Near
    } else if dist_eye_blocks <= mid_radius_blocks {
        LodLevel::Mid
    } else if dist_eye_blocks <= far_radius_blocks {
        LodLevel::Far
    } else {
        LodLevel::UltraFar
    }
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
    last_ortho_state: (bool, i32),
    last_viewport_xz: Option<(f32, f32, f32, f32)>,
    last_y_clip: Option<i32>,
    last_preview_flags: PreviewRemeshFlags,
    /// Fast terrain heightmaps for instant raycast picking.
    pub heightmaps: HashMap<(i32, i32), TileHeightmap>,
}

/// Asset handles transferred to the background streaming worker.
pub struct StreamerAssets {
    pub model_db: Option<Arc<BakedModelDatabase>>,
    pub atlas_map: Option<Arc<AtlasAddressMap>>,
    pub biome_resolver: Option<Arc<BiomeResolver>>,
    pub colormaps: Option<Arc<VanillaColormaps>>,
    pub ctm_solver: Option<Arc<CtmSolver>>,
    pub painting_variants: Option<Arc<HashMap<String, (u8, u8, String)>>>,
    pub banner_baker: Option<BannerBaker>,
    pub skin_cache_dir: Option<PathBuf>,
    pub target_data_version: Option<i32>,
    pub preview_flags: PreviewRemeshFlags,
}

impl ChunkStreamer {
    pub fn spawn(world_dir: PathBuf, assets: StreamerAssets) -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<StreamCommand>();
        let (tile_tx, tile_rx) = unbounded::<StreamedTile>();
        let initial_flags = assets.preview_flags;

        let _ = thread::Builder::new()
            .name("mtk-gui-selector-chunks".to_string())
            .spawn(move || {
                worker_loop(world_dir, assets, cmd_rx, tile_tx);
            });

        Self {
            cmd_tx,
            tile_rx,
            generation: 0,
            last_dimension: String::new(),
            last_eye: None,
            last_target: None,
            last_yaw_pitch: None,
            last_ortho_state: (false, 0),
            last_viewport_xz: None,
            last_y_clip: None,
            last_preview_flags: initial_flags,
            heightmaps: HashMap::new(),
        }
    }

    /// Updates streaming frustum/focus whenever dimension changes or camera moves/rotates/zooms.
    pub fn update_view(&mut self, params: StreamViewParams) {
        let dim_changed = self.last_dimension != params.dimension;
        let moved_enough = self
            .last_eye
            .is_none_or(|e| e.distance_squared(params.eye_pos) > 16.0)
            || self
                .last_target
                .is_none_or(|t| t.distance_squared(params.target_pos) > 16.0);
        let turned_enough = self.last_yaw_pitch.is_none_or(|(ly, lp)| {
            (ly - params.yaw).abs() > 0.03 || (lp - params.pitch).abs() > 0.03
        });
        let ortho_bucket = (params.ortho_half_height / 24.0) as i32;
        let ortho_changed = self.last_ortho_state != (params.top_down_ortho, ortho_bucket);
        let vp = params.viewport_xz;
        let viewport_changed = self.last_viewport_xz.is_none_or(|p| {
            (p.0 - vp.0).abs() > 24.0
                || (p.1 - vp.1).abs() > 24.0
                || (p.2 - vp.2).abs() > 24.0
                || (p.3 - vp.3).abs() > 24.0
        });

        let y_clip_changed = self.last_y_clip != params.y_clip;
        let preview_changed = self.last_preview_flags != params.preview_flags;

        if !dim_changed
            && !moved_enough
            && !turned_enough
            && !ortho_changed
            && !viewport_changed
            && !y_clip_changed
            && !preview_changed
        {
            return;
        }
        if dim_changed {
            self.generation += 1;
            self.last_dimension = params.dimension.clone();
            self.heightmaps.clear();
        }
        self.last_eye = Some(params.eye_pos);
        self.last_target = Some(params.target_pos);
        self.last_yaw_pitch = Some((params.yaw, params.pitch));
        self.last_ortho_state = (params.top_down_ortho, ortho_bucket);
        self.last_viewport_xz = Some(vp);
        self.last_y_clip = params.y_clip;
        self.last_preview_flags = params.preview_flags;

        let _ = self.cmd_tx.send(StreamCommand::UpdateView {
            generation: self.generation,
            params,
        });
    }

    /// Hot-swaps the worker's asset bundle (models, atlas map, CTM, colormaps, banners) in-place,
    /// forcing the next `update_view` to re-stream visible tiles against the new assets.
    pub fn reload_assets(&mut self, assets: StreamerAssets) {
        self.generation += 1;
        self.heightmaps.clear();
        self.last_eye = None;
        self.last_target = None;
        self.last_yaw_pitch = None;
        self.last_viewport_xz = None;
        self.last_preview_flags = assets.preview_flags;
        let _ = self.cmd_tx.send(StreamCommand::ReloadAssets {
            generation: self.generation,
            assets,
        });
    }

    /// Synchronizes GPU evictions (full evictions and LOD 0 downgrades) back to the worker.
    pub fn notify_evicted(&mut self, full_evicts: &[(i32, i32)], near_evicts: &[(i32, i32)]) {
        if full_evicts.is_empty() && near_evicts.is_empty() {
            return;
        }
        for key in full_evicts {
            self.heightmaps.remove(key);
        }
        let _ = self.cmd_tx.send(StreamCommand::EvictTiles {
            generation: self.generation,
            full_evicts: full_evicts.to_vec(),
            near_evicts: near_evicts.to_vec(),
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
            if let Some(ref hm) = tile.heightmap {
                self.heightmaps.insert((tile.tx, tile.tz), hm.clone());
            }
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

#[inline]
fn tile_world_aabb(tx: i32, tz: i32) -> (Vec3, Vec3) {
    let x0 = (tx * TILE_BLOCKS) as f32;
    let z0 = (tz * TILE_BLOCKS) as f32;
    (
        Vec3::new(x0, -64.0, z0),
        Vec3::new(x0 + TILE_BLOCKS as f32, 320.0, z0 + TILE_BLOCKS as f32),
    )
}

#[derive(Debug, Clone, Copy, Default)]
struct TileBuildState {
    /// Coarse LOD currently built on GPU (`Mid`, `Far`, or `UltraFar`).
    lod: Option<LodLevel>,
    /// Whether detailed LOD 0 (`Near`) is currently built on GPU.
    has_near: bool,
    /// Height `clip_y` of the currently built cross-section cap on GPU (if any).
    cap_y: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Lod(LodLevel),
    ClipCap(i32),
}

#[derive(Debug, Clone, Copy)]
struct TileJob {
    tx: i32,
    tz: i32,
    kind: JobKind,
}

fn worker_loop(
    world_dir: PathBuf,
    assets: StreamerAssets,
    cmd_rx: Receiver<StreamCommand>,
    tile_tx: Sender<StreamedTile>,
) {
    let StreamerAssets {
        mut model_db,
        atlas_map,
        biome_resolver,
        colormaps,
        ctm_solver,
        painting_variants,
        banner_baker,
        skin_cache_dir,
        mut target_data_version,
        preview_flags: initial_flags,
    } = assets;

    let culler = FaceCuller::default();
    let mut lod_resolver = Arc::new(BlockAppearanceResolver::new(
        model_db.clone(),
        atlas_map.clone(),
        biome_resolver.clone(),
        colormaps.clone(),
    ));

    // Offline-only Core block-entity texture provider (banners baked locally, inline base64 PNG
    // skins decoded locally, local skin_cache_dir hits loaded, zero outbound network requests).
    let mut block_textures = BlockEntityTextures::default();
    block_textures.set_allow_network(false);
    if let Some(dir) = skin_cache_dir {
        block_textures.set_skin_cache_dir(Some(dir));
    }
    if let Some(baker) = banner_baker {
        block_textures.set_banner_baker(baker);
    }

    let mut live_atlas_map: Option<AtlasAddressMap> = atlas_map.as_deref().cloned();
    let mut current_atlas_arc: Option<Arc<AtlasAddressMap>> = atlas_map;
    let mut uploaded_dynamic_hashes: FxHashMap<u16, u64> = FxHashMap::default();
    let mut base_ctm_solver = ctm_solver;

    let mut mesher_config = MesherConfig {
        coordinate_system: CoordinateSystem::Minecraft,
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        weld_mode: WeldMode::None,
        selection_bounds: None,
        // Always bake vertex AO into Near tiles so the GPU shader toggles AO in 0ms without remeshing.
        enable_ao: true,
        deduplicate_coplanar_faces: false,
        mesh_fluids: initial_flags.mesh_fluids,
        ctm_solver: initial_flags
            .enable_ctm
            .then(|| base_ctm_solver.clone())
            .flatten(),
        atlas_address_map: current_atlas_arc.clone(),
        biome_resolver,
        colormaps,
        custom_aliases: None,
        painting_variants,
        enable_alternate_blocks: true,
        enable_random_offsets: true,
        enable_animated_textures: initial_flags.enable_animated_textures,
        unknown_block_strategy: UnknownBlockStrategy::FallbackCube,
        smooth_biome_blend: initial_flags.smooth_biome_blend,
        // Always keep greedy meshing enabled for viewport performance (visually identical).
        enable_greedy_meshing: true,
    };

    let mut active_gen: u64 = 0;
    let mut active_dim = String::new();
    let mut active_flags = initial_flags;
    let mut loader: Option<SaveBoxStreamLoader> = None;
    let mut existing_regions: Option<FxHashSet<(i32, i32)>> = None;

    // Zero-copy shared decoded chunk sections (`(cx, cz)` -> `Arc<Vec<Arc<SectionStorage>>>`).
    let mut decoded_chunks: FxHashMap<(i32, i32), Arc<Vec<Arc<SectionStorage>>>> =
        FxHashMap::default();
    // Lazily decoded Near-only static entities (`entities/*.mca`: paintings, item frames).
    let mut decoded_entities: FxHashMap<(i32, i32), Arc<Vec<StaticEntityData>>> =
        FxHashMap::default();
    // Cached decoded 128×128 filled maps referenced by Near item frames.
    let mut loaded_maps: FxHashMap<i32, Vec<u8>> = FxHashMap::default();
    let mut decoded_order: VecDeque<(i32, i32)> = VecDeque::new();
    let mut tile_states: FxHashMap<(i32, i32), TileBuildState> = FxHashMap::default();
    let mut queue: VecDeque<TileJob> = VecDeque::new();

    const MAX_DECODED_CHUNKS: usize = 16384;
    const CAP_BATCH_SIZE: usize = 64;
    const LOD_BATCH_SIZE: usize = 32;
    const NEAR_BATCH_SIZE: usize = 4;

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

            let mut latest_view: Option<(u64, StreamViewParams)> = None;
            for c in pending_cmds {
                match c {
                    StreamCommand::Shutdown => return,
                    StreamCommand::EvictTiles {
                        generation,
                        full_evicts,
                        near_evicts,
                    } => {
                        if generation == active_gen {
                            for key in full_evicts {
                                tile_states.remove(&key);
                            }
                            for key in near_evicts {
                                if let Some(st) = tile_states.get_mut(&key) {
                                    st.has_near = false;
                                }
                            }
                        }
                    }
                    StreamCommand::ReloadAssets { generation, assets } => {
                        let StreamerAssets {
                            model_db: new_model_db,
                            atlas_map: new_atlas_map,
                            biome_resolver: new_biome_resolver,
                            colormaps: new_colormaps,
                            ctm_solver: new_ctm_solver,
                            painting_variants: new_painting_variants,
                            banner_baker: new_banner_baker,
                            skin_cache_dir: new_skin_cache_dir,
                            target_data_version: new_data_version,
                            preview_flags: new_flags,
                        } = assets;
                        let version_changed = new_data_version != target_data_version;
                        target_data_version = new_data_version;
                        model_db = new_model_db;
                        live_atlas_map = new_atlas_map.as_deref().cloned();
                        current_atlas_arc = new_atlas_map;
                        base_ctm_solver = new_ctm_solver;
                        active_flags = new_flags;
                        lod_resolver = Arc::new(BlockAppearanceResolver::new(
                            model_db.clone(),
                            current_atlas_arc.clone(),
                            new_biome_resolver.clone(),
                            new_colormaps.clone(),
                        ));

                        block_textures = BlockEntityTextures::default();
                        block_textures.set_allow_network(false);
                        if let Some(dir) = new_skin_cache_dir {
                            block_textures.set_skin_cache_dir(Some(dir));
                        }
                        if let Some(baker) = new_banner_baker {
                            block_textures.set_banner_baker(baker);
                        }

                        mesher_config.mesh_fluids = active_flags.mesh_fluids;
                        mesher_config.ctm_solver = active_flags
                            .enable_ctm
                            .then(|| base_ctm_solver.clone())
                            .flatten();
                        mesher_config.atlas_address_map = current_atlas_arc.clone();
                        mesher_config.biome_resolver = new_biome_resolver;
                        mesher_config.colormaps = new_colormaps;
                        mesher_config.painting_variants = new_painting_variants;
                        mesher_config.enable_animated_textures =
                            active_flags.enable_animated_textures;
                        mesher_config.smooth_biome_blend = active_flags.smooth_biome_blend;

                        uploaded_dynamic_hashes.clear();
                        tile_states.clear();
                        queue.clear();
                        active_gen = generation;
                        if version_changed {
                            decoded_chunks.clear();
                            decoded_entities.clear();
                            decoded_order.clear();
                            if !active_dim.is_empty() {
                                loader = SaveBoxStreamLoader::open(
                                    &world_dir,
                                    &active_dim,
                                    IVec3::new(-30_000_000, -64, -30_000_000),
                                    IVec3::new(30_000_000, 320, 30_000_000),
                                    target_data_version,
                                )
                                .ok();
                            }
                        }
                    }
                    StreamCommand::UpdateView { generation, params } => {
                        latest_view = Some((generation, params));
                    }
                }
            }

            if let Some((generation, params)) = latest_view {
                if params.dimension != active_dim {
                    active_gen = generation;
                    active_dim = params.dimension.clone();
                    decoded_chunks.clear();
                    decoded_entities.clear();
                    decoded_order.clear();
                    tile_states.clear();
                    existing_regions = discover_existing_mca_regions(&world_dir, &params.dimension);
                    loader = SaveBoxStreamLoader::open(
                        &world_dir,
                        &params.dimension,
                        IVec3::new(-30_000_000, -64, -30_000_000),
                        IVec3::new(30_000_000, 320, 30_000_000),
                        target_data_version,
                    )
                    .ok();
                } else if generation != active_gen {
                    active_gen = generation;
                }

                if params.preview_flags != active_flags {
                    active_flags = params.preview_flags;
                    mesher_config.mesh_fluids = active_flags.mesh_fluids;
                    mesher_config.ctm_solver = active_flags
                        .enable_ctm
                        .then(|| base_ctm_solver.clone())
                        .flatten();
                    mesher_config.enable_animated_textures = active_flags.enable_animated_textures;
                    mesher_config.smooth_biome_blend = active_flags.smooth_biome_blend;
                    for st in tile_states.values_mut() {
                        st.has_near = false;
                    }
                }

                rebuild_strict_frustum_queue(
                    &params,
                    existing_regions.as_ref(),
                    &tile_states,
                    &mut queue,
                );
            }
        }

        let Some(first_job) = queue.pop_front() else {
            continue;
        };
        let Some(ref mut stream_loader) = loader else {
            continue;
        };

        // Coalesce homogeneous jobs (ClipCap / fast LOD / Near detail) for parallel Rayon execution.
        let batch_tag = |k: JobKind| match k {
            JobKind::ClipCap(_) => 0u8,
            JobKind::Lod(LodLevel::Near) => 2u8,
            JobKind::Lod(_) => 1u8,
        };
        let first_tag = batch_tag(first_job.kind);
        let max_batch = match first_tag {
            0 => CAP_BATCH_SIZE,
            1 => LOD_BATCH_SIZE,
            _ => NEAR_BATCH_SIZE,
        };
        let mut batch: Vec<TileJob> = Vec::with_capacity(max_batch);
        if job_still_needed(&first_job, &tile_states) {
            batch.push(first_job);
        }
        while batch.len() < max_batch {
            let Some(&next) = queue.front() else {
                break;
            };
            if batch_tag(next.kind) != first_tag {
                break;
            }
            let Some(job) = queue.pop_front() else {
                break;
            };
            if job_still_needed(&job, &tile_states) {
                batch.push(job);
            }
        }
        if batch.is_empty() {
            continue;
        }

        // Fast path for single-slice Y-Clip cross-section caps (no neighbor apron needed!).
        if first_tag == 0 {
            let mut missing_set: FxHashSet<(i32, i32)> = FxHashSet::default();
            for job in &batch {
                let base_cx = job.tx * TILE_CHUNKS;
                let base_cz = job.tz * TILE_CHUNKS;
                for cz in base_cz..(base_cz + TILE_CHUNKS) {
                    for cx in base_cx..(base_cx + TILE_CHUNKS) {
                        if !decoded_chunks.contains_key(&(cx, cz)) {
                            missing_set.insert((cx, cz));
                        }
                    }
                }
            }
            if !missing_set.is_empty() {
                let missing_vec: Vec<(i32, i32)> = missing_set.iter().copied().collect();
                let loaded_sections = stream_loader.load_chunk_sections_only(&missing_vec);
                let mut grouped: FxHashMap<(i32, i32), Vec<Arc<SectionStorage>>> =
                    FxHashMap::default();
                for &coord in &missing_vec {
                    grouped.insert(coord, Vec::new());
                }
                for (_coord, sec) in loaded_sections {
                    let key = (sec.coord.x, sec.coord.z);
                    grouped.entry(key).or_default().push(Arc::new(sec));
                }
                for (key, secs) in grouped {
                    decoded_chunks.insert(key, Arc::new(secs));
                    decoded_order.push_back(key);
                }
                while decoded_order.len() > MAX_DECODED_CHUNKS {
                    if let Some(evict) = decoded_order.pop_front() {
                        decoded_chunks.remove(&evict);
                        decoded_entities.remove(&evict);
                    }
                }
            }

            let cap_inputs: Vec<_> = batch
                .iter()
                .filter_map(|&job| {
                    let JobKind::ClipCap(clip_y) = job.kind else {
                        return None;
                    };
                    let base_cx = job.tx * TILE_CHUNKS;
                    let base_cz = job.tz * TILE_CHUNKS;
                    let chunks: [Option<Arc<Vec<Arc<SectionStorage>>>>; 4] = [
                        decoded_chunks.get(&(base_cx, base_cz)).cloned(),
                        decoded_chunks.get(&(base_cx + 1, base_cz)).cloned(),
                        decoded_chunks.get(&(base_cx, base_cz + 1)).cloned(),
                        decoded_chunks.get(&(base_cx + 1, base_cz + 1)).cloned(),
                    ];
                    Some((job.tx, job.tz, clip_y, chunks))
                })
                .collect();

            let built_caps: Vec<StreamedTile> = mtk_core::threading::install(|| {
                cap_inputs
                    .into_par_iter()
                    .map(|(tx, tz, clip_y, chunks)| {
                        let mesh = mesh_tile_clip_cap(tx, tz, clip_y, &chunks, &lod_resolver);
                        StreamedTile {
                            generation: active_gen,
                            tx,
                            tz,
                            payload: StreamedTilePayload::ClipCap { clip_y, mesh },
                            heightmap: None,
                            unknown_states: None,
                            dynamic_atlases: Vec::new(),
                        }
                    })
                    .collect()
            });

            for tile in built_caps {
                if let StreamedTilePayload::ClipCap { clip_y, .. } = &tile.payload {
                    tile_states.entry((tile.tx, tile.tz)).or_default().cap_y = Some(*clip_y);
                }
                if tile_tx.send(tile).is_err() {
                    return;
                }
            }
            continue;
        }

        // Gather all missing chunks across the whole batch (inner tiles + 1-chunk neighbor apron).
        let mut missing_set: FxHashSet<(i32, i32)> = FxHashSet::default();
        for job in &batch {
            let base_cx = job.tx * TILE_CHUNKS;
            let base_cz = job.tz * TILE_CHUNKS;
            for cz in (base_cz - 1)..=(base_cz + TILE_CHUNKS) {
                for cx in (base_cx - 1)..=(base_cx + TILE_CHUNKS) {
                    if !decoded_chunks.contains_key(&(cx, cz)) {
                        missing_set.insert((cx, cz));
                    }
                }
            }
        }

        if !missing_set.is_empty() {
            let missing_vec: Vec<(i32, i32)> = missing_set.iter().copied().collect();
            let loaded_sections = stream_loader.load_chunk_sections_only(&missing_vec);

            let mut grouped: FxHashMap<(i32, i32), Vec<Arc<SectionStorage>>> = FxHashMap::default();
            for &coord in &missing_vec {
                grouped.insert(coord, Vec::new());
            }
            for (_coord, sec) in loaded_sections {
                let key = (sec.coord.x, sec.coord.z);
                grouped.entry(key).or_default().push(Arc::new(sec));
            }
            for (key, secs) in grouped {
                decoded_chunks.insert(key, Arc::new(secs));
                decoded_order.push_back(key);
            }
            while decoded_order.len() > MAX_DECODED_CHUNKS {
                if let Some(evict) = decoded_order.pop_front() {
                    decoded_chunks.remove(&evict);
                    decoded_entities.remove(&evict);
                }
            }
        }

        // For LOD 0 (`Near`) batches only: lazily decode static entities (`entities/*.mca`) and
        // filled maps (`data/map_*.dat`), then run Core `BlockEntityTextures::prepare` once so
        // banners, inline base64 PNG / locally cached player heads, and maps use the exact same
        // dynamic atlas pipeline as Blender/WASM without touching distant LOD 1/2/3 throughput.
        let mut pending_dynamic_atlases: Vec<(String, RgbaBuffer)> = Vec::new();
        if first_tag == 2 {
            let mut missing_ent_chunks: Vec<(i32, i32)> = Vec::new();
            let mut ent_seen: FxHashSet<(i32, i32)> = FxHashSet::default();
            for job in &batch {
                let base_cx = job.tx * TILE_CHUNKS;
                let base_cz = job.tz * TILE_CHUNKS;
                for cz in base_cz..(base_cz + TILE_CHUNKS) {
                    for cx in base_cx..(base_cx + TILE_CHUNKS) {
                        if !decoded_entities.contains_key(&(cx, cz)) && ent_seen.insert((cx, cz)) {
                            missing_ent_chunks.push((cx, cz));
                        }
                    }
                }
            }
            if !missing_ent_chunks.is_empty() {
                let (ent_by_chunk, new_maps) =
                    stream_loader.load_chunk_entities_and_maps(&missing_ent_chunks);
                for (coord, ents) in ent_by_chunk {
                    decoded_entities.insert(coord, Arc::new(ents));
                }
                for (map_id, rgba8) in new_maps {
                    loaded_maps.insert(map_id, rgba8);
                }
            }

            if let Some(ref mut atlas_mut) = live_atlas_map {
                let mut prep_storage = VoxelStorage::new();
                let mut prep_coords: Vec<IVec3> = Vec::new();
                let mut referenced_maps: FxHashSet<i32> = FxHashSet::default();
                for job in &batch {
                    let base_cx = job.tx * TILE_CHUNKS;
                    let base_cz = job.tz * TILE_CHUNKS;
                    for cz in base_cz..(base_cz + TILE_CHUNKS) {
                        for cx in base_cx..(base_cx + TILE_CHUNKS) {
                            if let Some(secs) = decoded_chunks.get(&(cx, cz)) {
                                for sec in secs.iter() {
                                    if !sec.block_entities.is_empty() {
                                        prep_coords.push(sec.coord);
                                        prep_storage.sections.insert(sec.coord, (**sec).clone());
                                    }
                                }
                            }
                            if let Some(ents) = decoded_entities.get(&(cx, cz)) {
                                for se in ents.iter() {
                                    if let mtk_model::StaticEntityKind::ItemFrame {
                                        item: Some(ref framed),
                                        ..
                                    } = se.kind
                                    {
                                        if let Some(mid) = framed.map_id {
                                            referenced_maps.insert(mid);
                                        }
                                    }
                                    let sec_coord = IVec3::new(
                                        se.block_pos[0].div_euclid(16),
                                        se.block_pos[1].div_euclid(16),
                                        se.block_pos[2].div_euclid(16),
                                    );
                                    if !prep_storage.sections.contains_key(&sec_coord) {
                                        prep_coords.push(sec_coord);
                                    }
                                    prep_storage.add_static_entity(se.clone());
                                }
                            }
                        }
                    }
                }
                for map_id in referenced_maps {
                    if let Some(rgba8) = loaded_maps.get(&map_id) {
                        prep_storage.set_filled_map(map_id, rgba8.clone());
                    }
                }

                let outcome = block_textures.prepare(
                    &mut prep_storage,
                    atlas_mut,
                    Some(&prep_coords),
                    TextureResolveMode::Cached,
                    None,
                );
                if outcome.atlas_changed {
                    let next_arc = Arc::new(atlas_mut.clone());
                    mesher_config.atlas_address_map = Some(Arc::clone(&next_arc));
                    current_atlas_arc = Some(next_arc);
                }
                for (cid, rgba) in block_textures.atlases() {
                    let hash = xxh64(rgba, 0);
                    if uploaded_dynamic_hashes.get(&cid) != Some(&hash) {
                        uploaded_dynamic_hashes.insert(cid, hash);
                        pending_dynamic_atlases.push((
                            dynamic_chunk_texture_id(cid),
                            RgbaBuffer {
                                width: DYNAMIC_ATLAS_WIDTH,
                                height: DYNAMIC_ATLAS_HEIGHT,
                                pixels: rgba.to_vec(),
                            },
                        ));
                    }
                }
            }
        }

        // Build per-tile Arc-shared section neighborhoods (zero voxel-array copies!).
        let job_inputs: Vec<_> = batch
            .iter()
            .map(|&job| {
                let base_cx = job.tx * TILE_CHUNKS;
                let base_cz = job.tz * TILE_CHUNKS;
                let mut neighborhood: FxHashMap<IVec3, Arc<SectionStorage>> = FxHashMap::default();
                let mut target_coords: Vec<IVec3> = Vec::new();
                let mut tile_entities: Vec<StaticEntityData> = Vec::new();
                let need_heightmap = !tile_states.contains_key(&(job.tx, job.tz));

                for cz in (base_cz - 1)..=(base_cz + TILE_CHUNKS) {
                    for cx in (base_cx - 1)..=(base_cx + TILE_CHUNKS) {
                        let is_inner = cx >= base_cx
                            && cx < base_cx + TILE_CHUNKS
                            && cz >= base_cz
                            && cz < base_cz + TILE_CHUNKS;
                        if let Some(secs) = decoded_chunks.get(&(cx, cz)) {
                            for sec in secs.iter() {
                                neighborhood.insert(sec.coord, Arc::clone(sec));
                                if is_inner {
                                    target_coords.push(sec.coord);
                                }
                            }
                        }
                        if is_inner && job.kind == JobKind::Lod(LodLevel::Near) {
                            if let Some(ents) = decoded_entities.get(&(cx, cz)) {
                                tile_entities.extend(ents.iter().cloned());
                            }
                        }
                    }
                }
                (
                    job,
                    target_coords,
                    neighborhood,
                    tile_entities,
                    need_heightmap,
                )
            })
            .collect();

        let atlas_ref = current_atlas_arc.as_deref();
        let mut built_results: Vec<StreamedTile> = mtk_core::threading::install(|| {
            job_inputs
                .into_par_iter()
                .map(
                    |(job, target_coords, neighborhood, tile_entities, need_heightmap)| {
                        let heightmap = if need_heightmap {
                            let mut hm = vec![i16::MIN; (TILE_BLOCKS * TILE_BLOCKS) as usize];
                            for &coord in &target_coords {
                                if let Some(sec) = neighborhood.get(&coord) {
                                    update_tile_heightmap(&mut hm, job.tx, job.tz, coord, sec);
                                }
                            }
                            Some(TileHeightmap {
                                tx: job.tx,
                                tz: job.tz,
                                max_y: hm,
                            })
                        } else {
                            None
                        };

                        let unknown_states = if need_heightmap {
                            if let (Some(mdb), Some(amap)) = (model_db.as_deref(), atlas_ref) {
                                let secs: Vec<&SectionStorage> = target_coords
                                    .iter()
                                    .filter_map(|c| neighborhood.get(c).map(Arc::as_ref))
                                    .collect();
                                Some(scan_unknown_blocks_in_sections(
                                    secs,
                                    Some(mdb),
                                    Some(amap),
                                    None,
                                ))
                            } else {
                                Some(Vec::new())
                            }
                        } else {
                            None
                        };

                        let payload = match job.kind {
                            JobKind::Lod(LodLevel::Near) => {
                                let batches = build_near_batches(
                                    &target_coords,
                                    &neighborhood,
                                    &tile_entities,
                                    &culler,
                                    model_db.as_deref(),
                                    atlas_ref,
                                    &mesher_config,
                                );
                                StreamedTilePayload::Near(batches)
                            }
                            JobKind::Lod(lod) => {
                                let mesh = mesh_tile_lod(
                                    &target_coords,
                                    &neighborhood,
                                    &lod_resolver,
                                    lod,
                                );
                                StreamedTilePayload::Lod { level: lod, mesh }
                            }
                            JobKind::ClipCap(clip_y) => StreamedTilePayload::ClipCap {
                                clip_y,
                                mesh: LodMeshData::default(),
                            },
                        };

                        StreamedTile {
                            generation: active_gen,
                            tx: job.tx,
                            tz: job.tz,
                            payload,
                            heightmap,
                            unknown_states,
                            dynamic_atlases: Vec::new(),
                        }
                    },
                )
                .collect()
        });

        if !pending_dynamic_atlases.is_empty() {
            if let Some(first) = built_results.first_mut() {
                first.dynamic_atlases = pending_dynamic_atlases;
            }
        }

        for tile in built_results {
            let entry = tile_states.entry((tile.tx, tile.tz)).or_default();
            match &tile.payload {
                StreamedTilePayload::Near(_) => {
                    entry.has_near = true;
                }
                StreamedTilePayload::Lod { level, .. } => {
                    entry.lod = Some(*level);
                }
                StreamedTilePayload::ClipCap { clip_y, .. } => {
                    entry.cap_y = Some(*clip_y);
                }
            }
            if tile_tx.send(tile).is_err() {
                return;
            }
        }
    }
}

/// Scans existing `r.<rx>.<rz>.mca` filenames once per dimension so ungenerated void tiles
/// outside the save are skipped in O(1) without touching disk or consuming GPU slots.
fn discover_existing_mca_regions(
    world_dir: &Path,
    dimension: &str,
) -> Option<FxHashSet<(i32, i32)>> {
    let region_dir = SaveLoader::resolve_dimension_region_dir(world_dir, dimension)?;
    let entries = std::fs::read_dir(&region_dir).ok()?;
    let mut regions = FxHashSet::default();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else {
            continue;
        };
        let Some(stem) = s.strip_prefix("r.").and_then(|v| v.strip_suffix(".mca")) else {
            continue;
        };
        if let Some((rx_s, rz_s)) = stem.split_once('.') {
            if let (Ok(rx), Ok(rz)) = (rx_s.parse::<i32>(), rz_s.parse::<i32>()) {
                regions.insert((rx, rz));
            }
        }
    }
    (!regions.is_empty()).then_some(regions)
}

/// Builds a viewport-footprint frustum-filtered, progressive 4-tier LOD queue:
/// 1. Visible tiles in the window viewport with NO mesh yet (instant LOD `Mid`/`Far`/`UltraFar`).
/// 2. Visible tiles closest to the camera eye needing an upgrade to `Near` (LOD 0 full models + textures).
/// 3. Visible tiles whose coarse LOD needs refinement (e.g. `UltraFar -> Far -> Mid` on zoom-in).
fn rebuild_strict_frustum_queue(
    params: &StreamViewParams,
    existing_regions: Option<&FxHashSet<(i32, i32)>>,
    tile_states: &FxHashMap<(i32, i32), TileBuildState>,
    queue: &mut VecDeque<TileJob>,
) {
    queue.clear();

    let (vx_min, vx_max, vz_min, vz_max) = params.viewport_xz;
    let scan_lo_tx = (vx_min.floor() as i32).div_euclid(TILE_BLOCKS) - 1;
    let scan_hi_tx = (vx_max.ceil() as i32).div_euclid(TILE_BLOCKS) + 1;
    let scan_lo_tz = (vz_min.floor() as i32).div_euclid(TILE_BLOCKS) - 1;
    let scan_hi_tz = (vz_max.ceil() as i32).div_euclid(TILE_BLOCKS) + 1;

    // 260 tiles * 32 blocks = 8320 blocks, covering the full 8192-block camera far plane.
    const MAX_SCAN_HALF: i32 = 260;
    let anchor = if params.top_down_ortho {
        params.target_pos
    } else {
        params.eye_pos.lerp(params.target_pos, 0.5)
    };
    let anc_tx = (anchor.x.floor() as i32).div_euclid(TILE_BLOCKS);
    let anc_tz = (anchor.z.floor() as i32).div_euclid(TILE_BLOCKS);
    let lo_tx = scan_lo_tx.max(anc_tx - MAX_SCAN_HALF);
    let hi_tx = scan_hi_tx.min(anc_tx + MAX_SCAN_HALF);
    let lo_tz = scan_lo_tz.max(anc_tz - MAX_SCAN_HALF);
    let hi_tz = scan_hi_tz.min(anc_tz + MAX_SCAN_HALF);

    let mut stage0_caps: Vec<(f32, TileJob)> = Vec::new();
    let mut stage1_fill: Vec<(f32, TileJob)> = Vec::new();
    let mut stage1_new_caps: Vec<(f32, TileJob)> = Vec::new();
    let mut stage2_near: Vec<(f32, TileJob)> = Vec::new();
    let mut stage3_refine: Vec<(f32, TileJob)> = Vec::new();

    for tz in lo_tz..=hi_tz {
        let mca_rz = tz.div_euclid(16);
        let mut tx = lo_tx;
        while tx <= hi_tx {
            if let Some(regions) = existing_regions {
                let mca_rx = tx.div_euclid(16);
                if !regions.contains(&(mca_rx, mca_rz)) {
                    // Jump directly past the remaining tiles in this non-existent 16-tile .mca region.
                    tx += 16 - tx.rem_euclid(16);
                    continue;
                }
            }

            // STRICT frustum filter: never load chunks outside the camera view frustum.
            let (mn, mx) = tile_world_aabb(tx, tz);
            if !params.frustum.intersects_aabb(mn, mx) {
                tx += 1;
                continue;
            }

            let dist_eye = tile_distance_to_eye(tx, tz, params.eye_pos, params.target_pos.y);
            let desired = desired_tile_lod(
                dist_eye,
                DETAIL_RADIUS_BLOCKS,
                MID_RADIUS_BLOCKS,
                FAR_RADIUS_BLOCKS,
                params.top_down_ortho,
                params.ortho_half_height,
            );

            let priority = if params.top_down_ortho {
                let cx = (tx * TILE_BLOCKS) as f32 + TILE_BLOCKS as f32 * 0.5;
                let cz = (tz * TILE_BLOCKS) as f32 + TILE_BLOCKS as f32 * 0.5;
                (cx - params.target_pos.x).powi(2) + (cz - params.target_pos.z).powi(2)
            } else {
                dist_eye * dist_eye
            };

            let st = tile_states.get(&(tx, tz)).copied().unwrap_or_default();

            if st.lod.is_none() && !st.has_near {
                let initial_lod = match desired {
                    LodLevel::Near => LodLevel::Mid,
                    other => other,
                };
                stage1_fill.push((
                    priority,
                    TileJob {
                        tx,
                        tz,
                        kind: JobKind::Lod(initial_lod),
                    },
                ));
                if let Some(clip_y) = params.y_clip {
                    stage1_new_caps.push((
                        priority,
                        TileJob {
                            tx,
                            tz,
                            kind: JobKind::ClipCap(clip_y),
                        },
                    ));
                }
                if desired == LodLevel::Near {
                    stage2_near.push((
                        priority,
                        TileJob {
                            tx,
                            tz,
                            kind: JobKind::Lod(LodLevel::Near),
                        },
                    ));
                }
            } else {
                // Already-loaded tile: update its Y-clip solid cross-section cap FIRST for instant slider response!
                if let Some(clip_y) = params.y_clip {
                    if st.cap_y != Some(clip_y) {
                        stage0_caps.push((
                            priority,
                            TileJob {
                                tx,
                                tz,
                                kind: JobKind::ClipCap(clip_y),
                            },
                        ));
                    }
                }
                if desired == LodLevel::Near && !st.has_near {
                    stage2_near.push((
                        priority,
                        TileJob {
                            tx,
                            tz,
                            kind: JobKind::Lod(LodLevel::Near),
                        },
                    ));
                } else if desired != LodLevel::Near && st.lod != Some(desired) {
                    stage3_refine.push((
                        priority,
                        TileJob {
                            tx,
                            tz,
                            kind: JobKind::Lod(desired),
                        },
                    ));
                }
            }
            tx += 1;
        }
    }

    let cmp = |a: &(f32, TileJob), b: &(f32, TileJob)| {
        a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
    };
    stage0_caps.sort_by(cmp);
    stage1_fill.sort_by(cmp);
    stage1_new_caps.sort_by(cmp);
    stage2_near.sort_by(cmp);
    stage3_refine.sort_by(cmp);

    for (_, j) in stage0_caps {
        queue.push_back(j);
    }
    for (_, j) in stage1_fill {
        queue.push_back(j);
    }
    for (_, j) in stage1_new_caps {
        queue.push_back(j);
    }
    for (_, j) in stage2_near {
        queue.push_back(j);
    }
    for (_, j) in stage3_refine {
        queue.push_back(j);
    }
}

#[inline]
fn job_still_needed(job: &TileJob, tile_states: &FxHashMap<(i32, i32), TileBuildState>) -> bool {
    let st = tile_states
        .get(&(job.tx, job.tz))
        .copied()
        .unwrap_or_default();
    match job.kind {
        JobKind::Lod(LodLevel::Near) => !st.has_near,
        JobKind::Lod(other) => st.lod != Some(other),
        JobKind::ClipCap(clip_y) => st.cap_y != Some(clip_y),
    }
}

fn build_near_batches(
    target_coords: &[IVec3],
    neighborhood: &FxHashMap<IVec3, Arc<SectionStorage>>,
    tile_entities: &[StaticEntityData],
    culler: &FaceCuller,
    model_db: Option<&BakedModelDatabase>,
    atlas_map: Option<&AtlasAddressMap>,
    config: &MesherConfig,
) -> Vec<RenderBatch> {
    if target_coords.is_empty() && tile_entities.is_empty() {
        return Vec::new();
    }
    let mut tmp_storage = VoxelStorage::new();
    for (&coord, sec) in neighborhood {
        tmp_storage.sections.insert(coord, (**sec).clone());
    }
    let mut extra_coords: Vec<IVec3> = Vec::new();
    for se in tile_entities {
        let sec_coord = IVec3::new(
            se.block_pos[0].div_euclid(16),
            se.block_pos[1].div_euclid(16),
            se.block_pos[2].div_euclid(16),
        );
        if !target_coords.contains(&sec_coord) && !extra_coords.contains(&sec_coord) {
            extra_coords.push(sec_coord);
        }
        tmp_storage.add_static_entity(se.clone());
    }

    let padded: Vec<_> = target_coords
        .iter()
        .chain(extra_coords.iter())
        .map(|&coord| get_section_padded_array(&tmp_storage, coord))
        .collect();

    let meshed = SectionMesher::mesh_sections_parallel_with_source_and_progress(
        &padded,
        culler,
        |state| VoxelWorld::model_source_for_state(model_db, state),
        config,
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
        build_render_scene(&merged_mesh, atlas_map, WeldMode::None).batches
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desired_lod_switches_cleanly_for_distance_and_ortho_zoom() {
        assert_eq!(
            desired_tile_lod(40.0, 96.0, 320.0, 768.0, false, 50.0),
            LodLevel::Near
        );
        assert_eq!(
            desired_tile_lod(150.0, 96.0, 320.0, 768.0, false, 50.0),
            LodLevel::Mid
        );
        assert_eq!(
            desired_tile_lod(400.0, 96.0, 320.0, 768.0, false, 50.0),
            LodLevel::Far
        );
        assert_eq!(
            desired_tile_lod(900.0, 96.0, 320.0, 768.0, false, 50.0),
            LodLevel::UltraFar
        );
        // Zoomed-out Top-Down Ortho automatically forces LOD Mid/Far/UltraFar uniformly!
        assert_eq!(
            desired_tile_lod(10.0, 256.0, 512.0, 1024.0, true, 160.0),
            LodLevel::Mid
        );
        assert_eq!(
            desired_tile_lod(10.0, 256.0, 512.0, 1024.0, true, 300.0),
            LodLevel::Far
        );
        assert_eq!(
            desired_tile_lod(10.0, 256.0, 512.0, 1024.0, true, 600.0),
            LodLevel::UltraFar
        );
    }

    #[test]
    fn strict_frustum_queue_never_enqueues_tiles_behind_camera() {
        let mut cam = crate::camera::SelectorCamera::new(Vec3::new(0.0, 64.0, 0.0), 40.0);
        cam.yaw = 0.0;
        cam.pitch = 0.25;
        let frustum = cam.frustum(16.0 / 9.0);
        let eye = cam.eye_position();
        let viewport_xz = cam.visible_xz_footprint(16.0 / 9.0, 512.0);
        let params = StreamViewParams {
            dimension: "overworld".to_string(),
            frustum,
            viewport_xz,
            eye_pos: eye,
            target_pos: cam.target,
            yaw: cam.yaw,
            pitch: cam.pitch,
            top_down_ortho: false,
            ortho_half_height: cam.ortho_half_height(),
            y_clip: None,
            preview_flags: PreviewRemeshFlags {
                mesh_fluids: true,
                enable_ctm: true,
                enable_animated_textures: false,
                smooth_biome_blend: true,
            },
        };

        let mut queue = VecDeque::new();
        rebuild_strict_frustum_queue(&params, None, &FxHashMap::default(), &mut queue);
        assert!(!queue.is_empty());
        for job in &queue {
            let (mn, mx) = tile_world_aabb(job.tx, job.tz);
            assert!(
                frustum.intersects_aabb(mn, mx),
                "tile ({}, {}) must intersect camera frustum",
                job.tx,
                job.tz
            );
        }
    }

    #[test]
    fn zoomed_out_3d_camera_uses_eye_distance_so_far_target_stays_lod() {
        // Camera is 500 blocks above city center (like overview screenshot): target tile is far from eye!
        let eye = Vec3::new(0.0, 500.0, 300.0);
        let d_target_tile = tile_distance_to_eye(0, 0, eye, 70.0);
        assert!(d_target_tile > 400.0);
        assert_eq!(
            desired_tile_lod(d_target_tile, 128.0, 320.0, 768.0, false, 100.0),
            LodLevel::Far
        );
    }
}
