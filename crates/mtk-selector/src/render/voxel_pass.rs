//! wgpu voxel tile cache, atlas texture bind groups, frustum culling,
//! and two-pass (opaque/cutout + back-to-front translucent) rendering pipelines.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use libmtk::RenderBatch;
use mtk_texture::RgbaBuffer;
use wgpu::util::DeviceExt;

use crate::camera::Frustum;
use crate::chunk_stream::TILE_BLOCKS;

const MAX_GPU_TILES: usize = 640;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    /// `[y_clip_enabled, y_clip_max + 1.0, top_down_only, 1.0]`
    pub flags: [f32; 4],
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
}

impl VoxelVertex {
    const ATTRS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
        4 => Float32x2,
        5 => Float32x4,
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
    albedo_key: String,
    overlay_key: Option<String>,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
}

struct GpuTile {
    tx: i32,
    tz: i32,
    batches: Vec<GpuBatch>,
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

/// Manages GPU atlas textures, bind groups, and frustum-culled two-pass tile rendering.
pub struct VoxelPass {
    opaque_pipeline: wgpu::RenderPipeline,
    translucent_pipeline: wgpu::RenderPipeline,
    atlas_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    textures: HashMap<String, wgpu::TextureView>,
    fallback_white_view: wgpu::TextureView,
    transparent_dummy_view: wgpu::TextureView,
    bind_groups: HashMap<(String, Option<String>), wgpu::BindGroup>,
    tiles: HashMap<(i32, i32), GpuTile>,
}

impl VoxelPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        camera_bind_group_layout: &wgpu::BindGroupLayout,
        atlas_textures: &HashMap<String, RgbaBuffer>,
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

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("voxel_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/voxel.wgsl").into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("voxel_pipeline_layout"),
            bind_group_layouts: &[camera_bind_group_layout, &atlas_bind_group_layout],
            push_constant_ranges: &[],
        });

        // Pass 1A: Opaque + Alpha-Cutout (no alpha blending, full depth write).
        let opaque_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("voxel_opaque_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[VoxelVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_opaque"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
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
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // Pass 1B: Translucent (water, glass, ice) with alpha blending, depth test only (depth_write = false).
        let translucent_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("voxel_translucent_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[VoxelVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_translucent"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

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
            upload_rgba_texture(device, queue, "fallback_checker", 2, 2, &fallback_pixels);
        let transparent_dummy_view =
            upload_rgba_texture(device, queue, "transparent_dummy", 1, 1, &[0, 0, 0, 0]);

        let mut textures = HashMap::with_capacity(atlas_textures.len());
        for (name, buf) in atlas_textures {
            if buf.width > 0 && buf.height > 0 && !buf.pixels.is_empty() {
                let view =
                    upload_rgba_texture(device, queue, name, buf.width, buf.height, &buf.pixels);
                textures.insert(name.clone(), view);
            }
        }

        Self {
            opaque_pipeline,
            translucent_pipeline,
            atlas_bind_group_layout,
            sampler,
            textures,
            fallback_white_view,
            transparent_dummy_view,
            bind_groups: HashMap::new(),
            tiles: HashMap::new(),
        }
    }

    pub fn clear_tiles(&mut self) {
        self.tiles.clear();
    }

    pub fn loaded_tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// Uploads a streamed tile's render batches to GPU buffers.
    pub fn upload_tile(
        &mut self,
        device: &wgpu::Device,
        tx: i32,
        tz: i32,
        batches: Vec<RenderBatch>,
    ) {
        let mut gpu_batches = Vec::with_capacity(batches.len());
        for batch in batches {
            let vcount = batch.vertex_count();
            if vcount == 0 || batch.indices.is_empty() {
                continue;
            }
            let mut vertices = Vec::with_capacity(vcount);
            for i in 0..vcount {
                let p = i * 3;
                let u = i * 2;
                let c = i * 4;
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
                });
            }

            let albedo_key = batch.albedo_chunk_id.unwrap_or_default();
            let overlay_key = batch.overlay_chunk_id;
            self.ensure_bind_group(device, &albedo_key, overlay_key.as_deref());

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
            gpu_batches.push(GpuBatch {
                albedo_key,
                overlay_key,
                vertex_buf,
                index_buf,
                index_count: batch.indices.len() as u32,
            });
        }

        self.tiles.insert(
            (tx, tz),
            GpuTile {
                tx,
                tz,
                batches: gpu_batches,
            },
        );
    }

    /// Evicts tiles outside the camera frustum (and distant tiles beyond hysteresis keep radius),
    /// returning evicted keys so the background streamer can re-stream them if revisited.
    ///
    /// Crucial invariant: distance is measured relative to BOTH `target_pos` (what the user is
    /// looking at) and `eye_pos`, so zooming far out never evicts visible tiles at the screen center.
    pub fn evict_out_of_view(
        &mut self,
        frustum: &Frustum,
        eye_pos: Vec3,
        target_pos: Vec3,
        keep_radius_blocks: f32,
    ) -> Vec<(i32, i32)> {
        let keep_sq = keep_radius_blocks * keep_radius_blocks;
        let safety_ring_sq = (TILE_BLOCKS as f32 * 2.5).powi(2);
        let mut evicted = Vec::new();

        // 1. Evict out-of-frustum tiles outside the small safety ring around `target_pos`,
        //    and evict tiles beyond the generous hysteresis outer cap from BOTH target & eye.
        self.tiles.retain(|&key, tile| {
            let (cx, cz) = tile.center_xz();
            let dist_tgt_sq = (cx - target_pos.x).powi(2) + (cz - target_pos.z).powi(2);
            let dist_eye_sq = (cx - eye_pos.x).powi(2) + (cz - eye_pos.z).powi(2);
            let min_dist_sq = dist_tgt_sq.min(dist_eye_sq);

            if dist_tgt_sq <= safety_ring_sq {
                return true;
            }
            let (mn, mx) = tile.world_aabb();
            // Pad AABB by 16 blocks during eviction for clean edge hysteresis.
            let pad = Vec3::new(16.0, 0.0, 16.0);
            let visible = frustum.intersects_aabb(mn - pad, mx + pad);
            if !visible {
                // Out of frustum and outside small orbit safety ring -> unload to free budget for visible tiles.
                evicted.push(key);
                return false;
            }
            // Visible tile: keep as long as it is within the hysteresis cap of target or eye.
            if min_dist_sq > keep_sq {
                evicted.push(key);
                return false;
            }
            true
        });

        // 2. If still above MAX_GPU_TILES, evict farthest out-of-frustum tiles first, then farthest visible from target.
        if self.tiles.len() > MAX_GPU_TILES {
            let mut scored: Vec<(bool, f32, (i32, i32))> = self
                .tiles
                .iter()
                .map(|(&key, tile)| {
                    let (cx, cz) = tile.center_xz();
                    let dist_tgt_sq = (cx - target_pos.x).powi(2) + (cz - target_pos.z).powi(2);
                    let (mn, mx) = tile.world_aabb();
                    let visible = frustum.intersects_aabb(mn, mx);
                    (visible, dist_tgt_sq, key)
                })
                .collect();
            scored.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            });
            let excess = self.tiles.len() - MAX_GPU_TILES;
            for (_, _, key) in scored.into_iter().take(excess) {
                self.tiles.remove(&key);
                evicted.push(key);
            }
        }

        evicted
    }

    fn ensure_bind_group(
        &mut self,
        device: &wgpu::Device,
        albedo_key: &str,
        overlay_key: Option<&str>,
    ) {
        let map_key = (albedo_key.to_string(), overlay_key.map(str::to_string));
        if self.bind_groups.contains_key(&map_key) {
            return;
        }
        let albedo_view = self
            .textures
            .get(albedo_key)
            .unwrap_or(&self.fallback_white_view);
        let overlay_view = overlay_key
            .and_then(|k| self.textures.get(k))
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
        self.bind_groups.insert(map_key, bg);
    }

    /// Frustum-culls tiles, draws opaque/cutout pass front-to-back, then translucent pass back-to-front.
    pub fn draw<'a>(
        &'a self,
        rpass: &mut wgpu::RenderPass<'a>,
        camera_bg: &'a wgpu::BindGroup,
        frustum: &Frustum,
        eye_pos: Vec3,
    ) {
        let mut visible: Vec<(f32, &'a GpuTile)> = self
            .tiles
            .values()
            .filter_map(|tile| {
                if tile.batches.is_empty() {
                    return None;
                }
                let (mn, mx) = tile.world_aabb();
                if !frustum.intersects_aabb(mn, mx) {
                    return None;
                }
                let (cx, cz) = tile.center_xz();
                let dist_sq = (cx - eye_pos.x).powi(2) + (cz - eye_pos.z).powi(2);
                Some((dist_sq, tile))
            })
            .collect();

        // Front-to-back for opaque pass (optimal Early-Z rejection).
        visible.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        // Pass 1A: Opaque + Alpha-Cutout.
        rpass.set_pipeline(&self.opaque_pipeline);
        rpass.set_bind_group(0, camera_bg, &[]);
        for &(_, tile) in &visible {
            for batch in &tile.batches {
                let key = (batch.albedo_key.clone(), batch.overlay_key.clone());
                let Some(bg) = self.bind_groups.get(&key) else {
                    continue;
                };
                rpass.set_bind_group(1, bg, &[]);
                rpass.set_vertex_buffer(0, batch.vertex_buf.slice(..));
                rpass.set_index_buffer(batch.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..batch.index_count, 0, 0..1);
            }
        }

        // Pass 1B: Translucent (back-to-front so water & stained glass blend cleanly over seabed).
        rpass.set_pipeline(&self.translucent_pipeline);
        rpass.set_bind_group(0, camera_bg, &[]);
        for &(_, tile) in visible.iter().rev() {
            for batch in &tile.batches {
                let key = (batch.albedo_key.clone(), batch.overlay_key.clone());
                let Some(bg) = self.bind_groups.get(&key) else {
                    continue;
                };
                rpass.set_bind_group(1, bg, &[]);
                rpass.set_vertex_buffer(0, batch.vertex_buf.slice(..));
                rpass.set_index_buffer(batch.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..batch.index_count, 0, 0..1);
            }
        }
    }
}

fn upload_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> wgpu::TextureView {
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
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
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
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}
