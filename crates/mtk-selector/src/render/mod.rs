//! wgpu device, swapchain, depth buffer, voxel pass, gizmo pass, and egui overlay composition.

pub mod gizmo_pass;
pub mod voxel_pass;

use std::collections::HashMap;
use std::sync::Arc;

use egui_wgpu::ScreenDescriptor;
use mtk_texture::RgbaBuffer;
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::camera::SelectorCamera;
use crate::state::{SelectorState, ViewMode};
use gizmo_pass::GizmoPass;
use voxel_pass::{CameraUniform, VoxelPass};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

pub struct SelectorRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth_view: wgpu::TextureView,
    camera_buf: wgpu::Buffer,
    camera_bg: wgpu::BindGroup,
    pub voxel_pass: VoxelPass,
    gizmo_pass: GizmoPass,
    egui_renderer: egui_wgpu::Renderer,
}

impl SelectorRenderer {
    pub fn new(
        window: Arc<Window>,
        atlas_textures: &HashMap<String, RgbaBuffer>,
    ) -> Result<Self, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("Failed creating wgpu surface: {e}"))?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .map_err(|e| format!("No compatible GPU adapter found: {e}"))?;

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("mtk_selector_device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .map_err(|e| format!("Failed creating wgpu device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let depth_view = create_depth_view(&device, width, height);

        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let init_uniform = CameraUniform {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            flags: [0.0, 321.0, 0.0, 1.0],
        };
        let camera_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("camera_uniform_buf"),
            contents: bytemuck::bytes_of(&init_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let camera_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera_bg"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buf.as_entire_binding(),
            }],
        });

        let voxel_pass = VoxelPass::new(
            &device,
            &queue,
            format,
            DEPTH_FORMAT,
            &camera_bgl,
            atlas_textures,
        );
        let gizmo_pass = GizmoPass::new(&device, format, DEPTH_FORMAT, &camera_bgl);
        let egui_renderer = egui_wgpu::Renderer::new(
            &device,
            format,
            egui_wgpu::RendererOptions {
                depth_stencil_format: None,
                msaa_samples: 1,
                dithering: false,
                predictable_texture_filtering: false,
            },
        );

        Ok(Self {
            surface,
            device,
            queue,
            config,
            depth_view,
            camera_buf,
            camera_bg,
            voxel_pass,
            gizmo_pass,
            egui_renderer,
        })
    }

    pub fn upload_tile_near(&mut self, tx: i32, tz: i32, batches: Vec<libmtk::RenderBatch>) {
        self.voxel_pass
            .upload_tile_near(&self.device, tx, tz, batches);
    }

    pub fn upload_tile_lod(
        &mut self,
        tx: i32,
        tz: i32,
        level: crate::lod_mesher::LodLevel,
        mesh: crate::lod_mesher::LodMeshData,
    ) {
        self.voxel_pass
            .upload_tile_lod(&self.device, tx, tz, level, mesh);
    }

    pub fn upload_tile_cap(
        &mut self,
        tx: i32,
        tz: i32,
        clip_y: i32,
        mesh: crate::lod_mesher::LodMeshData,
    ) {
        self.voxel_pass
            .upload_tile_cap(&self.device, tx, tz, clip_y, mesh);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn evict_tiles(
        &mut self,
        frustum: &crate::camera::Frustum,
        viewport_xz: (f32, f32, f32, f32),
        eye_pos: glam::Vec3,
        target_pos: glam::Vec3,
        near_keep_blocks: f32,
        top_down_ortho: bool,
        ortho_half_height: f32,
    ) -> voxel_pass::EvictResult {
        self.voxel_pass.evict_tiles(
            frustum,
            viewport_xz,
            eye_pos,
            target_pos,
            near_keep_blocks,
            top_down_ortho,
            ortho_half_height,
        )
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth_view = create_depth_view(&self.device, width, height);
    }

    #[inline]
    pub fn aspect(&self) -> f32 {
        (self.config.width as f32) / (self.config.height.max(1) as f32)
    }

    #[inline]
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn render_frame(
        &mut self,
        camera: &SelectorCamera,
        state: &SelectorState,
        egui_ctx: &egui::Context,
        full_output: egui::FullOutput,
        pixels_per_point: f32,
    ) -> Result<(), wgpu::SurfaceError> {
        let vp = camera.view_proj(self.aspect());
        let cam_uniform = CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            flags: [
                if state.y_clip_enabled { 1.0 } else { 0.0 },
                // +0.002 prevents floating-point interpolation stipple on real +Y faces sitting exactly at y_clip_max + 1.0.
                (state.y_clip_max + 1) as f32 + 0.002,
                if state.view_mode == ViewMode::TopDownOrtho {
                    1.0
                } else {
                    0.0
                },
                1.0,
            ],
        };
        self.queue
            .write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&cam_uniform));

        let output_frame = self.surface.get_current_texture()?;
        let frame_view = output_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("mtk_selector_encoder"),
            });

        // Clear color synced to Blender viewport background theme.
        let bg = state.config.theme.viewport_bg_low;
        let to_lin = |c: f32| (c.clamp(0.0, 1.0) as f64).powf(2.2);
        let clear_color = wgpu::Color {
            r: to_lin(bg[0]),
            g: to_lin(bg[1]),
            b: to_lin(bg[2]),
            a: 1.0,
        };

        // Pass 1: 3D Voxels + 3D Selection Box / Gizmos.
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("voxel_and_gizmo_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            let frustum = camera.frustum(self.aspect());
            let eye_pos = camera.eye_position();
            let top_down_ortho = state.view_mode == ViewMode::TopDownOrtho;
            let detail_blocks = (state.config.detail_radius_chunks.clamp(2, 16) * 16) as f32;
            let y_clip = state.y_clip_enabled.then_some(state.y_clip_max);
            self.voxel_pass.draw(
                &mut rpass,
                &self.camera_bg,
                &frustum,
                eye_pos,
                camera.target,
                detail_blocks,
                top_down_ortho,
                camera.ortho_half_height(),
                y_clip,
            );
            let logical_h = (self.config.height as f32) / pixels_per_point.max(1.0);
            self.gizmo_pass.draw(
                &self.device,
                &mut rpass,
                &self.camera_bg,
                camera,
                logical_h,
                &state.dimension,
                state.selection.as_ref(),
                state.drag_preview.as_ref(),
                state.box_create,
                &state.config.theme,
                state.hovered_handle,
                state.active_drag.as_ref().map(|d| d.handle),
                state.hovered_block,
            );
        }

        // Pass 2: egui HUD & Status Bar overlay.
        let paint_jobs = egui_ctx.tessellate(full_output.shapes, pixels_per_point);
        let screen_desc = ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        for (id, image_delta) in &full_output.textures_delta.set {
            self.egui_renderer
                .update_texture(&self.device, &self.queue, *id, image_delta);
        }
        self.egui_renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &paint_jobs,
            &screen_desc,
        );
        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let mut rpass = rpass.forget_lifetime();
            self.egui_renderer
                .render(&mut rpass, &paint_jobs, &screen_desc);
        }
        for id in &full_output.textures_delta.free {
            self.egui_renderer.free_texture(id);
        }

        self.queue.submit(Some(encoder.finish()));
        output_frame.present();
        Ok(())
    }
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("selector_depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}
