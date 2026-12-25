//! Multi-LOD `wgpu` voxel renderer:
//! - LOD 0 (`Near`): full `BakedModelDatabase` + Albedo/Overlay atlas textures (opaque + translucent).
//! - LOD 1/2 (`Mid` / `Far`): compact 20-byte textureless `average_color` greedy meshes with
//!   dedicated `+Y` index prefix so Top-Down Ortho skips 100% of side/bottom vertices.
//! - Hysteresis-based LRU tile caching & graceful `Near -> Mid` downgrade (never flashes to void).

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use libmtk::{RenderBatch, RenderLayer};
use mtk_gui_core::{GpuTextureEntry, SharedGpuAtlas};
use mtk_texture::RgbaBuffer;
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

use crate::camera::Frustum;
use crate::chunk_stream::{tile_distance_to_eye, TILE_BLOCKS};
use crate::lod_mesher::{LodLevel, LodMeshData, LodVertex};
use crate::render::oit::OIT_COLOR_FORMAT;

/// Warm off-screen + visible GPU tile cache budget for lightweight textureless LOD tiles.
/// Visible in-frustum tiles are never evicted below this cap so panoramic zoom fills the window.
const MAX_GPU_TILES: usize = 16384;
/// Cap for heavier textured LOD 0 (`Near`) tiles (covers full 16-chunk circle + hysteresis ring).
const MAX_NEAR_TILES: usize = 320;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    /// `[y_clip_enabled, y_clip_max + 1.0, top_down_only, anim_elapsed_secs]`
    pub flags: [f32; 4],
    /// `[ao_enabled (0/1), region_step_blocks (0 or 16..=256), has_active_sel (0/1), 0.0]`
    pub preview_flags: [f32; 4],
    /// Continuous world-space AABB min of active selection `[x, y, z, 0.0]`
    pub sel_min: [f32; 4],
    /// Continuous world-space AABB max of active selection `[x+1, y+1, z+1, 0.0]`
    pub sel_max: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct VoxelVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color_ao: [f32; 4],
    pub tint_weights: [f32; 2],
    pub uv_transform: [f32; 4],
    pub anim_params: [f32; 4],
}

impl VoxelVertex {
    const ATTRS: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
        4 => Float32x2,
        5 => Float32x4,
        6 => Float32x4,
    ];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRS,
        }
    }
}

struct GpuBatch {
    bg_idx: usize,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
}

#[derive(Default)]
struct GpuNearTile {
    opaque: Vec<GpuBatch>,
    cutout: Vec<GpuBatch>,
    translucent: Vec<GpuBatch>,
}

impl GpuNearTile {
    #[inline]
    fn is_empty(&self) -> bool {
        self.opaque.is_empty() && self.cutout.is_empty() && self.translucent.is_empty()
    }
}

struct GpuLodMesh {
    level: LodLevel,
    opaque_vb: Option<wgpu::Buffer>,
    opaque_ib: Option<wgpu::Buffer>,
    opaque_index_count: u32,
    opaque_top_index_count: u32,
    translucent_vb: Option<wgpu::Buffer>,
    translucent_ib: Option<wgpu::Buffer>,
    translucent_index_count: u32,
    translucent_top_index_count: u32,
}

struct GpuTile {
    tx: i32,
    tz: i32,
    lod: Option<GpuLodMesh>,
    near: Option<GpuNearTile>,
    /// Single-slice `+Y` cross-section cap `(clip_y, mesh)` when Y-Clip is active.
    cap: Option<(i32, GpuLodMesh)>,
}

impl GpuTile {
    #[inline]
    fn world_aabb(&self) -> (Vec3, Vec3) {
        let x0 = (self.tx * TILE_BLOCKS) as f32;
        let z0 = (self.tz * TILE_BLOCKS) as f32;
        (
            Vec3::new(x0, -64.0, z0),
            Vec3::new(x0 + TILE_BLOCKS as f32, 320.0, z0 + TILE_BLOCKS as f32),
        )
    }

    #[inline]
    fn center_xz(&self) -> (f32, f32) {
        (
            (self.tx * TILE_BLOCKS) as f32 + TILE_BLOCKS as f32 * 0.5,
            (self.tz * TILE_BLOCKS) as f32 + TILE_BLOCKS as f32 * 0.5,
        )
    }
}

/// Eviction outcome synced back to [`crate::chunk_stream::ChunkStreamer`].
#[derive(Debug, Default)]
pub struct EvictResult {
    pub full_evicts: Vec<(i32, i32)>,
    pub near_evicts: Vec<(i32, i32)>,
}

/// Pre-culled visible tile lists for one frame's opaque, cutout, and depth-peel passes.
pub struct VisibleVoxelFrame<'a> {
    visible_near: Vec<(f32, &'a GpuNearTile)>,
    visible_lod: Vec<(f32, &'a GpuLodMesh)>,
    visible_caps: Vec<(f32, &'a GpuLodMesh)>,
    top_down_ortho: bool,
    pub has_translucent: bool,
}

/// Manages GPU atlas textures, bind groups, LOD/Near pipelines, and frustum-culled rendering.
pub struct VoxelPass {
    opaque_pipeline: wgpu::RenderPipeline,
    cutout_pipeline: wgpu::RenderPipeline,
    translucent_peel_pipeline: wgpu::RenderPipeline,
    lod_opaque_pipeline: wgpu::RenderPipeline,
    lod_translucent_peel_pipeline: wgpu::RenderPipeline,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    static_atlas: Arc<SharedGpuAtlas>,
    dynamic_textures: HashMap<String, GpuTextureEntry>,
    fallback_white_view: wgpu::TextureView,
    transparent_dummy_view: wgpu::TextureView,
    bind_group_lookup: HashMap<(String, Option<String>), usize>,
    bind_groups: Vec<wgpu::BindGroup>,
    tiles: FxHashMap<(i32, i32), GpuTile>,
}

impl VoxelPass {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        camera_bind_group_layout: &wgpu::BindGroupLayout,
        peel_bind_group_layout: &wgpu::BindGroupLayout,
        static_atlas: Arc<SharedGpuAtlas>,
    ) -> Self {
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("voxel_atlas_bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let voxel_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("voxel_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/voxel.wgsl").into()),
        });
        let voxel_solid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("voxel_solid_pipeline_layout"),
            bind_group_layouts: &[camera_bind_group_layout, &atlas_bind_group_layout],
            push_constant_ranges: &[],
        });
        let voxel_peel_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("voxel_peel_pipeline_layout"),
            bind_group_layouts: &[
                camera_bind_group_layout,
                &atlas_bind_group_layout,
                peel_bind_group_layout,
            ],
            push_constant_ranges: &[],
        });

        let opaque_pipeline = build_voxel_pipeline(
            device,
            "voxel_opaque_pipeline",
            &voxel_solid_layout,
            &voxel_shader,
            "fs_opaque",
            VoxelVertex::layout(),
            surface_format,
            depth_format,
            wgpu::CompareFunction::LessEqual,
        );
        let cutout_pipeline = build_voxel_pipeline(
            device,
            "voxel_cutout_pipeline",
            &voxel_solid_layout,
            &voxel_shader,
            "fs_cutout",
            VoxelVertex::layout(),
            surface_format,
            depth_format,
            wgpu::CompareFunction::LessEqual,
        );
        let translucent_peel_pipeline = build_voxel_pipeline(
            device,
            "voxel_translucent_peel_pipeline",
            &voxel_peel_layout,
            &voxel_shader,
            "fs_translucent_peel",
            VoxelVertex::layout(),
            OIT_COLOR_FORMAT,
            depth_format,
            wgpu::CompareFunction::Less,
        );

        let lod_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lod_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/lod.wgsl").into()),
        });
        let lod_solid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lod_solid_pipeline_layout"),
            bind_group_layouts: &[camera_bind_group_layout],
            push_constant_ranges: &[],
        });
        let lod_peel_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lod_peel_pipeline_layout"),
            bind_group_layouts: &[camera_bind_group_layout, peel_bind_group_layout],
            push_constant_ranges: &[],
        });

        let lod_opaque_pipeline = build_voxel_pipeline(
            device,
            "lod_opaque_pipeline",
            &lod_solid_layout,
            &lod_shader,
            "fs_opaque",
            LodVertex::layout(),
            surface_format,
            depth_format,
            wgpu::CompareFunction::LessEqual,
        );
        let lod_translucent_peel_pipeline = build_voxel_pipeline(
            device,
            "lod_translucent_peel_pipeline",
            &lod_peel_layout,
            &lod_shader,
            "fs_translucent_peel",
            LodVertex::layout(),
            OIT_COLOR_FORMAT,
            depth_format,
            wgpu::CompareFunction::Less,
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("voxel_atlas_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let fallback_pixels: [u8; 16] = [
            248, 0, 248, 255, 16, 16, 16, 255, 16, 16, 16, 255, 248, 0, 248, 255,
        ];
        let fallback_white_view =
            upload_rgba_texture(device, queue, "fallback_checker", 2, 2, &fallback_pixels).view;
        let transparent_dummy_view =
            upload_rgba_texture(device, queue, "transparent_dummy", 1, 1, &[0, 0, 0, 0]).view;

        Self {
            opaque_pipeline,
            cutout_pipeline,
            translucent_peel_pipeline,
            lod_opaque_pipeline,
            lod_translucent_peel_pipeline,
            atlas_bind_group_layout,
            sampler,
            static_atlas,
            dynamic_textures: HashMap::new(),
            fallback_white_view,
            transparent_dummy_view,
            bind_group_lookup: HashMap::new(),
            bind_groups: Vec::new(),
            tiles: FxHashMap::default(),
        }
    }

    #[inline]
    fn get_texture(&self, name: &str) -> Option<&GpuTextureEntry> {
        self.dynamic_textures
            .get(name)
            .or_else(|| self.static_atlas.get(name))
    }

    /// Hot-swaps the shared immutable static atlas, dropping stale bind groups and tiles.
    pub fn replace_static_atlas(&mut self, new_atlas: Arc<SharedGpuAtlas>) {
        self.static_atlas = new_atlas;
        self.dynamic_textures.clear();
        self.bind_group_lookup.clear();
        self.bind_groups.clear();
        self.tiles.clear();
    }

    pub fn clear_tiles(&mut self) {
        self.tiles.clear();
    }

    /// Drops cached LOD 0 (`Near`) meshes while preserving coarse LOD meshes (zero void flicker).
    pub fn clear_near_tiles(&mut self) {
        for tile in self.tiles.values_mut() {
            tile.near = None;
        }
    }

    /// Inserts or updates a runtime dynamic atlas texture (`dynamic/chunk_<id>.png`) on the GPU.
    ///
    /// When a matching-sized texture already exists, overwrites pixels in-place via
    /// `queue.write_texture` so existing `BindGroup`s see new banners/skins/maps immediately.
    pub fn upsert_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        buf: &RgbaBuffer,
    ) {
        if buf.width == 0 || buf.height == 0 || buf.pixels.is_empty() {
            return;
        }
        if let Some(existing) = self.dynamic_textures.get(name) {
            if existing.width == buf.width && existing.height == buf.height {
                write_rgba_to_texture(queue, &existing.texture, buf.width, buf.height, &buf.pixels);
                return;
            }
        }
        let entry = upload_rgba_texture(device, queue, name, buf.width, buf.height, &buf.pixels);
        self.dynamic_textures.insert(name.to_string(), entry);
        // Rebuild any previously created bind groups referencing this key (e.g. if a batch had
        // bound `fallback_white_view` before the first dynamic atlas chunk arrived).
        let stale_keys: Vec<((String, Option<String>), usize)> = self
            .bind_group_lookup
            .iter()
            .filter(|((a, o), _)| a == name || o.as_deref() == Some(name))
            .map(|(k, &idx)| (k.clone(), idx))
            .collect();
        for ((albedo_key, overlay_key), idx) in stale_keys {
            let albedo_view = self
                .get_texture(&albedo_key)
                .map(|e| &e.view)
                .unwrap_or(&self.fallback_white_view);
            let overlay_view = overlay_key
                .as_deref()
                .and_then(|k| self.get_texture(k))
                .map(|e| &e.view)
                .unwrap_or(&self.transparent_dummy_view);
            self.bind_groups[idx] = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("voxel_atlas_bg"),
                layout: &self.atlas_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(albedo_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(overlay_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
        }
    }

    /// Returns `(total_loaded_tiles, near_detailed_tiles)`.
    pub fn tile_counts(&self) -> (usize, usize) {
        let total = self.tiles.len();
        let near = self.tiles.values().filter(|t| t.near.is_some()).count();
        (total, near)
    }

    /// Uploads a LOD 1/2/3 (`average_color`) tile mesh while preserving any existing `Near` or `cap` mesh.
    pub fn upload_tile_lod(
        &mut self,
        device: &wgpu::Device,
        tx: i32,
        tz: i32,
        level: LodLevel,
        mesh: LodMeshData,
    ) {
        let gpu_lod = upload_lod_mesh_buffers(device, level, mesh);
        let entry = self.tiles.entry((tx, tz)).or_insert_with(|| GpuTile {
            tx,
            tz,
            lod: None,
            near: None,
            cap: None,
        });
        entry.lod = Some(gpu_lod);
    }

    /// Uploads a single-slice `+Y` Y-Clip cross-section cap for tile `(tx, tz)` at `clip_y`.
    pub fn upload_tile_cap(
        &mut self,
        device: &wgpu::Device,
        tx: i32,
        tz: i32,
        clip_y: i32,
        mesh: LodMeshData,
    ) {
        let gpu_cap = upload_lod_mesh_buffers(device, LodLevel::Mid, mesh);
        let entry = self.tiles.entry((tx, tz)).or_insert_with(|| GpuTile {
            tx,
            tz,
            lod: None,
            near: None,
            cap: None,
        });
        entry.cap = Some((clip_y, gpu_cap));
    }

    /// Uploads a LOD 0 (`Near`) textured tile while retaining its lightweight `lod` fallback.
    pub fn upload_tile_near(
        &mut self,
        device: &wgpu::Device,
        tx: i32,
        tz: i32,
        batches: Vec<RenderBatch>,
    ) {
        let mut near_tile = GpuNearTile::default();
        for batch in batches {
            let vcount = batch.vertex_count();
            if vcount == 0 || batch.indices.is_empty() {
                continue;
            }
            let render_layer = batch.render_layer;
            let has_anim = batch.has_animation()
                && batch.anim_timings.len() >= vcount * 3
                && batch.anim_frame_sizes.len() >= vcount * 3;
            let albedo_key = batch.albedo_chunk_id.unwrap_or_default();
            let overlay_key = batch.overlay_chunk_id;
            let atlas_height = self
                .get_texture(&albedo_key)
                .map(|e| e.height as f32)
                .unwrap_or(512.0)
                .max(1.0);
            let mut vertices = Vec::with_capacity(vcount);
            for i in 0..vcount {
                let p = i * 3;
                let u = i * 2;
                let c = i * 4;
                let anim_params = if has_anim {
                    let total_frames = batch.anim_timings[p];
                    let frametime = batch.anim_timings[p + 1];
                    let interp = batch.anim_timings[p + 2];
                    let frame_h = batch.anim_frame_sizes[p + 1].max(1.0);
                    let step_v = if total_frames > 1.0 {
                        frame_h / atlas_height
                    } else {
                        0.0
                    };
                    [total_frames, frametime, interp, step_v]
                } else {
                    [0.0; 4]
                };
                vertices.push(VoxelVertex {
                    position: [
                        batch.positions[p],
                        batch.positions[p + 1],
                        batch.positions[p + 2],
                    ],
                    normal: [batch.normals[p], batch.normals[p + 1], batch.normals[p + 2]],
                    uv: [batch.uvs[u], batch.uvs[u + 1]],
                    color_ao: [
                        batch.colors[c],
                        batch.colors[c + 1],
                        batch.colors[c + 2],
                        batch.colors[c + 3],
                    ],
                    tint_weights: [batch.tint_weights[u], batch.tint_weights[u + 1]],
                    uv_transform: [
                        batch.uv_transforms[c],
                        batch.uv_transforms[c + 1],
                        batch.uv_transforms[c + 2],
                        batch.uv_transforms[c + 3],
                    ],
                    anim_params,
                });
            }

            let bg_idx = self.ensure_bind_group(device, &albedo_key, overlay_key.as_deref());

            let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tile_vb"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tile_ib"),
                contents: bytemuck::cast_slice(&batch.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            let gpu_batch = GpuBatch {
                bg_idx,
                vertex_buf,
                index_buf,
                index_count: batch.indices.len() as u32,
            };
            match render_layer {
                RenderLayer::Opaque => near_tile.opaque.push(gpu_batch),
                RenderLayer::Cutout => near_tile.cutout.push(gpu_batch),
                RenderLayer::Translucent => near_tile.translucent.push(gpu_batch),
            }
        }

        let entry = self.tiles.entry((tx, tz)).or_insert_with(|| GpuTile {
            tx,
            tz,
            lod: None,
            near: None,
            cap: None,
        });
        entry.near = Some(near_tile);
    }

    /// Viewport-footprint & LRU hysteresis eviction:
    /// - Keeps all tiles inside the padded window viewport footprint warm (never clips visible world!).
    /// - Evicts far off-viewport tiles only beyond the padded footprint or when exceeding `MAX_GPU_TILES`.
    /// - Gracefully downgrades heavy `Near` (LOD 0) meshes back to cached `Mid/Far` based on
    ///   camera-eye 3D distance (in 3D mode) or ortho zoom (in Top-Down Ortho).
    #[allow(clippy::too_many_arguments)]
    pub fn evict_tiles(
        &mut self,
        frustum: &Frustum,
        viewport_xz: (f32, f32, f32, f32),
        eye_pos: Vec3,
        target_pos: Vec3,
        near_keep_blocks: f32,
        top_down_ortho: bool,
        ortho_half_height: f32,
    ) -> EvictResult {
        let mut res = EvictResult::default();
        let force_lod_ortho = top_down_ortho && ortho_half_height > 150.0;
        let pad = 256.0_f32;
        let (vx_min, vx_max, vz_min, vz_max) = (
            viewport_xz.0 - pad,
            viewport_xz.1 + pad,
            viewport_xz.2 - pad,
            viewport_xz.3 + pad,
        );

        // 1. Evict tiles well outside the padded viewport footprint (and keep visible tiles safe).
        self.tiles.retain(|&key, tile| {
            let (cx, cz) = tile.center_xz();
            let in_footprint = cx >= vx_min && cx <= vx_max && cz >= vz_min && cz <= vz_max;
            if !in_footprint {
                let (mn, mx) = tile.world_aabb();
                if !frustum.intersects_aabb(mn, mx) {
                    res.full_evicts.push(key);
                    return false;
                }
            }
            // Downgrade heavy Near (LOD 0) buffers based on camera-eye 3D distance or ortho zoom,
            // keeping `tile.lod` intact so there is zero void flicker.
            if tile.near.is_some() {
                let dist_eye = tile_distance_to_eye(tile.tx, tile.tz, eye_pos, target_pos.y);
                let downgrade = if top_down_ortho {
                    force_lod_ortho
                } else {
                    dist_eye > near_keep_blocks
                };
                if downgrade {
                    tile.near = None;
                    res.near_evicts.push(key);
                }
            }
            true
        });

        // 2. Enforce MAX_NEAR_TILES budget by downgrading farthest-from-eye Near tiles first.
        let near_count = self.tiles.values().filter(|t| t.near.is_some()).count();
        if near_count > MAX_NEAR_TILES {
            let mut near_scored: Vec<(bool, f32, (i32, i32))> = self
                .tiles
                .iter()
                .filter(|(_, t)| t.near.is_some())
                .map(|(&key, tile)| {
                    let dist = tile_distance_to_eye(tile.tx, tile.tz, eye_pos, target_pos.y);
                    let (mn, mx) = tile.world_aabb();
                    let visible = frustum.intersects_aabb(mn, mx);
                    (visible, dist, key)
                })
                .collect();
            near_scored.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            });
            let excess = near_count - MAX_NEAR_TILES;
            for (_, _, key) in near_scored.into_iter().take(excess) {
                if let Some(tile) = self.tiles.get_mut(&key) {
                    tile.near = None;
                    res.near_evicts.push(key);
                }
            }
        }

        // 3. Enforce MAX_GPU_TILES budget by evicting out-of-frustum farthest tiles only
        //    (never evict currently visible tiles, eliminating circular cutoff & rebuild thrashing).
        if self.tiles.len() > MAX_GPU_TILES {
            let mut offscreen_scored: Vec<(f32, (i32, i32))> = self
                .tiles
                .iter()
                .filter_map(|(&key, tile)| {
                    let (mn, mx) = tile.world_aabb();
                    if frustum.intersects_aabb(mn, mx) {
                        return None;
                    }
                    let (cx, cz) = tile.center_xz();
                    let dist_sq = (cx - target_pos.x).powi(2) + (cz - target_pos.z).powi(2);
                    Some((dist_sq, key))
                })
                .collect();
            if !offscreen_scored.is_empty() {
                offscreen_scored
                    .sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                let excess = self.tiles.len() - MAX_GPU_TILES;
                for (_, key) in offscreen_scored.into_iter().take(excess) {
                    self.tiles.remove(&key);
                    res.full_evicts.push(key);
                }
            }
        }

        res
    }

    fn ensure_bind_group(
        &mut self,
        device: &wgpu::Device,
        albedo_key: &str,
        overlay_key: Option<&str>,
    ) -> usize {
        let map_key = (albedo_key.to_string(), overlay_key.map(str::to_string));
        if let Some(&idx) = self.bind_group_lookup.get(&map_key) {
            return idx;
        }
        let albedo_view = self
            .get_texture(albedo_key)
            .map(|e| &e.view)
            .unwrap_or(&self.fallback_white_view);
        let overlay_view = overlay_key
            .and_then(|k| self.get_texture(k))
            .map(|e| &e.view)
            .unwrap_or(&self.transparent_dummy_view);

        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("voxel_atlas_bg"),
            layout: &self.atlas_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(overlay_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let idx = self.bind_groups.len();
        self.bind_groups.push(bg);
        self.bind_group_lookup.insert(map_key, idx);
        idx
    }

    /// Frustum-culls tiles once per frame and returns front-to-back sorted Near, LOD, and Y-Clip lists.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_frame<'a>(
        &'a self,
        frustum: &Frustum,
        eye_pos: Vec3,
        target_pos: Vec3,
        detail_radius_blocks: f32,
        top_down_ortho: bool,
        ortho_half_height: f32,
        y_clip: Option<i32>,
    ) -> VisibleVoxelFrame<'a> {
        let near_cutoff_eye = detail_radius_blocks + TILE_BLOCKS as f32;

        let mut visible_near: Vec<(f32, &'a GpuNearTile)> = Vec::new();
        let mut visible_lod: Vec<(f32, &'a GpuLodMesh)> = Vec::new();
        let mut visible_caps: Vec<(f32, &'a GpuLodMesh)> = Vec::new();
        let mut has_translucent = false;

        for tile in self.tiles.values() {
            let (mn, mx) = tile.world_aabb();
            if !frustum.intersects_aabb(mn, mx) {
                continue;
            }
            let (cx, cz) = tile.center_xz();
            let dist_eye_sq = (cx - eye_pos.x).powi(2) + (cz - eye_pos.z).powi(2);
            let dist_eye_3d = tile_distance_to_eye(tile.tx, tile.tz, eye_pos, target_pos.y);

            if let Some(clip_y) = y_clip {
                if let Some((cy, ref cap)) = tile.cap {
                    if cy == clip_y
                        && (cap.opaque_index_count > 0 || cap.translucent_index_count > 0)
                    {
                        if cap.translucent_index_count > 0 {
                            has_translucent = true;
                        }
                        visible_caps.push((dist_eye_sq, cap));
                    }
                }
            }

            let prefer_near = if top_down_ortho {
                ortho_half_height <= 120.0
            } else {
                dist_eye_3d <= near_cutoff_eye
            };
            if prefer_near {
                if let Some(ref near_tile) = tile.near {
                    if !near_tile.is_empty() {
                        if !near_tile.translucent.is_empty() {
                            has_translucent = true;
                        }
                        visible_near.push((dist_eye_sq, near_tile));
                    }
                    continue;
                }
            }
            if let Some(ref lod) = tile.lod {
                let _ = lod.level;
                if lod.opaque_index_count > 0 || lod.translucent_index_count > 0 {
                    let trans_count = if top_down_ortho {
                        lod.translucent_top_index_count
                    } else {
                        lod.translucent_index_count
                    };
                    if trans_count > 0 {
                        has_translucent = true;
                    }
                    visible_lod.push((dist_eye_sq, lod));
                }
            } else if let Some(ref near_tile) = tile.near {
                if !near_tile.is_empty() {
                    if !near_tile.translucent.is_empty() {
                        has_translucent = true;
                    }
                    visible_near.push((dist_eye_sq, near_tile));
                }
            }
        }

        // Front-to-back sort for optimal Early-Z rejection in opaque/cutout and depth-peel passes.
        let cmp = |a: f32, b: f32| a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal);
        visible_near.sort_by(|a, b| cmp(a.0, b.0));
        visible_lod.sort_by(|a, b| cmp(a.0, b.0));
        visible_caps.sort_by(|a, b| cmp(a.0, b.0));

        VisibleVoxelFrame {
            visible_near,
            visible_lod,
            visible_caps,
            top_down_ortho,
            has_translucent,
        }
    }

    /// Pass 1A: Draws Opaque (zero alpha discard), Cutout (alpha >= 0.5), LOD Opaque, and Y-Clip Caps.
    pub fn draw_opaque_and_cutout<'a>(
        &'a self,
        rpass: &mut wgpu::RenderPass<'a>,
        camera_bg: &'a wgpu::BindGroup,
        frame: &VisibleVoxelFrame<'a>,
    ) {
        // 1. Textured Opaque (front-to-back, zero alpha discard for optimal Early-Z).
        if !frame.visible_near.is_empty() {
            let mut bound = false;
            for &(_, tile) in &frame.visible_near {
                for batch in &tile.opaque {
                    if !bound {
                        rpass.set_pipeline(&self.opaque_pipeline);
                        rpass.set_bind_group(0, camera_bg, &[]);
                        bound = true;
                    }
                    rpass.set_bind_group(1, &self.bind_groups[batch.bg_idx], &[]);
                    rpass.set_vertex_buffer(0, batch.vertex_buf.slice(..));
                    rpass.set_index_buffer(batch.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..batch.index_count, 0, 0..1);
                }
            }

            // 2. Textured Cutout (leaves, grass, flowers, clear glass, doors).
            let mut cutout_bound = false;
            for &(_, tile) in &frame.visible_near {
                for batch in &tile.cutout {
                    if !cutout_bound {
                        rpass.set_pipeline(&self.cutout_pipeline);
                        rpass.set_bind_group(0, camera_bg, &[]);
                        cutout_bound = true;
                    }
                    rpass.set_bind_group(1, &self.bind_groups[batch.bg_idx], &[]);
                    rpass.set_vertex_buffer(0, batch.vertex_buf.slice(..));
                    rpass.set_index_buffer(batch.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..batch.index_count, 0, 0..1);
                }
            }
        }

        // 3. Distant LOD Opaque + Y-Clip Solid Cross-Section Caps (zero texture binds).
        if !frame.visible_lod.is_empty() || !frame.visible_caps.is_empty() {
            let mut lod_bound = false;
            for &(_, lod) in &frame.visible_lod {
                let count = if frame.top_down_ortho {
                    lod.opaque_top_index_count
                } else {
                    lod.opaque_index_count
                };
                if count == 0 {
                    continue;
                }
                if let (Some(vb), Some(ib)) = (&lod.opaque_vb, &lod.opaque_ib) {
                    if !lod_bound {
                        rpass.set_pipeline(&self.lod_opaque_pipeline);
                        rpass.set_bind_group(0, camera_bg, &[]);
                        lod_bound = true;
                    }
                    rpass.set_vertex_buffer(0, vb.slice(..));
                    rpass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..count, 0, 0..1);
                }
            }
            for &(_, cap) in &frame.visible_caps {
                if cap.opaque_index_count == 0 {
                    continue;
                }
                if let (Some(vb), Some(ib)) = (&cap.opaque_vb, &cap.opaque_ib) {
                    if !lod_bound {
                        rpass.set_pipeline(&self.lod_opaque_pipeline);
                        rpass.set_bind_group(0, camera_bg, &[]);
                        lod_bound = true;
                    }
                    rpass.set_vertex_buffer(0, vb.slice(..));
                    rpass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..cap.opaque_index_count, 0, 0..1);
                }
            }
        }
    }

    /// Pass 1B-Peel: Draws ALL translucent geometry (Near + LOD + Y-Clip Caps) for one exact
    /// Front-to-Back depth peeling layer. Hardware Z-buffer selects the exact nearest surviving surface.
    pub fn draw_translucent_peel_layer<'a>(
        &'a self,
        rpass: &mut wgpu::RenderPass<'a>,
        camera_bg: &'a wgpu::BindGroup,
        peel_bg: &'a wgpu::BindGroup,
        frame: &VisibleVoxelFrame<'a>,
    ) {
        if !frame.visible_near.is_empty() {
            let mut bound = false;
            for &(_, tile) in &frame.visible_near {
                for batch in &tile.translucent {
                    if !bound {
                        rpass.set_pipeline(&self.translucent_peel_pipeline);
                        rpass.set_bind_group(0, camera_bg, &[]);
                        rpass.set_bind_group(2, peel_bg, &[]);
                        bound = true;
                    }
                    rpass.set_bind_group(1, &self.bind_groups[batch.bg_idx], &[]);
                    rpass.set_vertex_buffer(0, batch.vertex_buf.slice(..));
                    rpass.set_index_buffer(batch.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..batch.index_count, 0, 0..1);
                }
            }
        }

        if !frame.visible_lod.is_empty() || !frame.visible_caps.is_empty() {
            let mut bound = false;
            for &(_, lod) in &frame.visible_lod {
                let count = if frame.top_down_ortho {
                    lod.translucent_top_index_count
                } else {
                    lod.translucent_index_count
                };
                if count == 0 {
                    continue;
                }
                if let (Some(vb), Some(ib)) = (&lod.translucent_vb, &lod.translucent_ib) {
                    if !bound {
                        rpass.set_pipeline(&self.lod_translucent_peel_pipeline);
                        rpass.set_bind_group(0, camera_bg, &[]);
                        rpass.set_bind_group(1, peel_bg, &[]);
                        bound = true;
                    }
                    rpass.set_vertex_buffer(0, vb.slice(..));
                    rpass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..count, 0, 0..1);
                }
            }
            for &(_, cap) in &frame.visible_caps {
                if cap.translucent_index_count == 0 {
                    continue;
                }
                if let (Some(vb), Some(ib)) = (&cap.translucent_vb, &cap.translucent_ib) {
                    if !bound {
                        rpass.set_pipeline(&self.lod_translucent_peel_pipeline);
                        rpass.set_bind_group(0, camera_bg, &[]);
                        rpass.set_bind_group(1, peel_bg, &[]);
                        bound = true;
                    }
                    rpass.set_vertex_buffer(0, vb.slice(..));
                    rpass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..cap.translucent_index_count, 0, 0..1);
                }
            }
        }
    }
}

fn upload_lod_mesh_buffers(
    device: &wgpu::Device,
    level: LodLevel,
    mesh: LodMeshData,
) -> GpuLodMesh {
    let opaque_index_count = mesh.opaque_indices.len() as u32;
    let (opaque_vb, opaque_ib) = if !mesh.opaque_indices.is_empty() {
        (
            Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("lod_opaque_vb"),
                    contents: bytemuck::cast_slice(&mesh.opaque_vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            ),
            Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("lod_opaque_ib"),
                    contents: bytemuck::cast_slice(&mesh.opaque_indices),
                    usage: wgpu::BufferUsages::INDEX,
                }),
            ),
        )
    } else {
        (None, None)
    };

    let translucent_index_count = mesh.translucent_indices.len() as u32;
    let (translucent_vb, translucent_ib) = if !mesh.translucent_indices.is_empty() {
        (
            Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("lod_trans_vb"),
                    contents: bytemuck::cast_slice(&mesh.translucent_vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            ),
            Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("lod_trans_ib"),
                    contents: bytemuck::cast_slice(&mesh.translucent_indices),
                    usage: wgpu::BufferUsages::INDEX,
                }),
            ),
        )
    } else {
        (None, None)
    };

    GpuLodMesh {
        level,
        opaque_vb,
        opaque_ib,
        opaque_index_count,
        opaque_top_index_count: mesh.opaque_top_index_count,
        translucent_vb,
        translucent_ib,
        translucent_index_count,
        translucent_top_index_count: mesh.translucent_top_index_count,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_voxel_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    frag_entry: &str,
    vertex_layout: wgpu::VertexBufferLayout<'static>,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    depth_compare: wgpu::CompareFunction,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[vertex_layout],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(frag_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: Some(wgpu::Face::Back),
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: true,
            depth_compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn write_rgba_to_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    rgba: &[u8],
) {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * width),
            rows_per_image: Some(height),
        },
        size,
    );
}

fn upload_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> GpuTextureEntry {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    write_rgba_to_texture(queue, &texture, width, height, rgba);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    GpuTextureEntry {
        texture,
        view,
        width,
        height,
    }
}
