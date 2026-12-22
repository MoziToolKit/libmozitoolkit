//! wgpu device, swapchain, depth buffer, voxel pass, gizmo pass, and egui overlay composition.

pub mod gizmo_pass;
mod oit;
pub mod voxel_pass;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use egui_wgpu::ScreenDescriptor;
use mtk_texture::RgbaBuffer;
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::camera::SelectorCamera;
use crate::state::{SelectorState, ViewMode};
use gizmo_pass::{AnchorVisual, GizmoPass};
use oit::{DepthPeelOit, PEEL_LAYERS};
use voxel_pass::{CameraUniform, VoxelPass};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MAX_DEPTH_PICK_RADIUS: f32 = 10.0;

const DEPTH_PICK_WGSL: &str = r#"
@group(0) @binding(0) var depth_tex: texture_depth_2d;
@group(0) @binding(1) var<uniform> params: vec4<i32>; // (cx, cy, r1, r2)
@group(0) @binding(2) var<storage, read_write> out_depth: array<f32>;

fn search_radius(cx: i32, cy: i32, rad: i32, dims: vec2<i32>) -> f32 {
    var best = 2.0;
    let x0 = max(cx - rad, 0);
    let x1 = min(cx + rad, dims.x - 1);
    let y0 = max(cy - rad, 0);
    let y1 = min(cy + rad, dims.y - 1);
    for (var y = y0; y <= y1; y = y + 1) {
        for (var x = x0; x <= x1; x = x + 1) {
            let z = textureLoad(depth_tex, vec2<i32>(x, y), 0);
            if (z >= 0.0 && z < 0.999999 && z < best) {
                best = z;
            }
        }
    }
    return best;
}

@compute @workgroup_size(1)
fn main() {
    let dims = vec2<i32>(textureDimensions(depth_tex));
    let cx = clamp(params.x, 0, max(dims.x - 1, 0));
    let cy = clamp(params.y, 0, max(dims.y - 1, 0));
    let r1 = params.z;
    let r2 = params.w;

    var z = search_radius(cx, cy, 0, dims);
    if (z > 1.0) {
        z = search_radius(cx, cy, r1, dims);
    }
    if (z > 1.0) {
        z = search_radius(cx, cy, r2, dims);
    }
    out_depth[0] = z;
}
"#;

pub struct SelectorRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth_view: wgpu::TextureView,
    depth_pick_bgl: wgpu::BindGroupLayout,
    depth_pick_pipeline: wgpu::ComputePipeline,
    depth_pick_bg: wgpu::BindGroup,
    depth_pick_params_buf: wgpu::Buffer,
    depth_pick_out_buf: wgpu::Buffer,
    depth_readback_buf: wgpu::Buffer,
    last_inv_view_proj: Option<glam::Mat4>,
    has_rendered_depth: bool,
    camera_buf: wgpu::Buffer,
    camera_bg: wgpu::BindGroup,
    pub voxel_pass: VoxelPass,
    oit: DepthPeelOit,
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
        let depth_pick_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth_pick_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let depth_pick_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth_pick_shader"),
            source: wgpu::ShaderSource::Wgsl(DEPTH_PICK_WGSL.into()),
        });
        let depth_pick_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth_pick_pl"),
            bind_group_layouts: &[&depth_pick_bgl],
            push_constant_ranges: &[],
        });
        let depth_pick_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("depth_pick_pipeline"),
                layout: Some(&depth_pick_pl),
                module: &depth_pick_shader,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
        let depth_pick_params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("depth_pick_params"),
            contents: bytemuck::bytes_of(&[0_i32; 4]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let depth_pick_out_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("depth_pick_out"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let depth_readback_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("selector_depth_readback"),
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let depth_pick_bg = create_depth_pick_bind_group(
            &device,
            &depth_pick_bgl,
            &depth_view,
            &depth_pick_params_buf,
            &depth_pick_out_buf,
        );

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
            preview_flags: [1.0, 0.0, 0.0, 0.0],
            sel_min: [0.0; 4],
            sel_max: [0.0; 4],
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

        let oit = DepthPeelOit::new(&device, width, height, format, DEPTH_FORMAT, &depth_view);
        let voxel_pass = VoxelPass::new(
            &device,
            &queue,
            format,
            DEPTH_FORMAT,
            &camera_bgl,
            oit.peel_bind_group_layout(),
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
            depth_pick_bgl,
            depth_pick_pipeline,
            depth_pick_bg,
            depth_pick_params_buf,
            depth_pick_out_buf,
            depth_readback_buf,
            last_inv_view_proj: None,
            has_rendered_depth: false,
            camera_buf,
            camera_bg,
            voxel_pass,
            oit,
            gizmo_pass,
            egui_renderer,
        })
    }

    pub fn upsert_dynamic_texture(&mut self, name: &str, buf: &RgbaBuffer) {
        self.voxel_pass
            .upsert_texture(&self.device, &self.queue, name, buf);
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
        self.oit
            .resize(&self.device, width, height, &self.depth_view);
        self.depth_pick_bg = create_depth_pick_bind_group(
            &self.device,
            &self.depth_pick_bgl,
            &self.depth_view,
            &self.depth_pick_params_buf,
            &self.depth_pick_out_buf,
        );
        self.has_rendered_depth = false;
    }

    /// Samples the rendered `Depth32Float` buffer around physical cursor `(cursor_x, cursor_y)` on
    /// the GPU via a 1-thread compute pass using Blender's concentric `{0, 2, 4}` logical-pixel
    /// margin search (`ED_view3d_autodist`), reading back just 4 bytes and unprojecting the nearest
    /// opaque surface hit into world coordinates.
    pub fn pick_world_pos_from_depth(
        &self,
        cursor_x: f32,
        cursor_y: f32,
        scale_factor: f32,
    ) -> Option<glam::Vec3> {
        if !self.has_rendered_depth || self.config.width == 0 || self.config.height == 0 {
            return None;
        }
        let inv_vp = self.last_inv_view_proj?;
        let w = self.config.width as i32;
        let h = self.config.height as i32;
        if cursor_x < 0.0 || cursor_y < 0.0 || cursor_x >= w as f32 || cursor_y >= h as f32 {
            return None;
        }

        let cx = (cursor_x as i32).clamp(0, w - 1);
        let cy = (cursor_y as i32).clamp(0, h - 1);
        let scale = scale_factor.max(1.0);
        let r1 = (2.0 * scale).round().clamp(2.0, 6.0) as i32;
        let r2 = (4.0 * scale).round().clamp(4.0, MAX_DEPTH_PICK_RADIUS) as i32;

        let params: [i32; 4] = [cx, cy, r1, r2];
        self.queue
            .write_buffer(&self.depth_pick_params_buf, 0, bytemuck::bytes_of(&params));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("depth_pick_encoder"),
            });
        {
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("depth_pick_pass"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.depth_pick_pipeline);
            cpass.set_bind_group(0, &self.depth_pick_bg, &[]);
            cpass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.depth_pick_out_buf, 0, &self.depth_readback_buf, 0, 4);
        let sub_idx = self.queue.submit(Some(encoder.finish()));

        let slice = self.depth_readback_buf.slice(..4);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(sub_idx),
            timeout: Some(Duration::from_millis(200)),
        });
        let mapped_ok = rx.recv().ok().and_then(|r| r.ok()).is_some();
        if !mapped_ok {
            return None;
        }

        let z_ndc = {
            let data = slice.get_mapped_range();
            if data.len() >= 4 {
                f32::from_le_bytes([data[0], data[1], data[2], data[3]])
            } else {
                2.0
            }
        };
        self.depth_readback_buf.unmap();

        if !z_ndc.is_finite() || !(0.0..0.999_999).contains(&z_ndc) {
            return None;
        }
        let ndc_x = ((cx as f32 + 0.5) / w as f32) * 2.0 - 1.0;
        let ndc_y = 1.0 - ((cy as f32 + 0.5) / h as f32) * 2.0;
        let world_h = inv_vp * glam::Vec4::new(ndc_x, ndc_y, z_ndc, 1.0);
        if world_h.w.abs() <= 1e-6 {
            return None;
        }
        let world_pos = world_h.truncate() / world_h.w;
        world_pos.is_finite().then_some(world_pos)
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
        elapsed_secs: f32,
    ) -> Result<(), wgpu::SurfaceError> {
        let vp = camera.view_proj(self.aspect());
        let active_sel = state.effective_selection();
        let (has_sel, sel_min, sel_max) = if let Some(sel) = active_sel {
            let mn = sel.aabb_min();
            let mx = sel.aabb_max();
            (1.0, [mn.x, mn.y, mn.z, 0.0], [mx.x, mx.y, mx.z, 0.0])
        } else {
            (0.0, [0.0; 4], [0.0; 4])
        };
        let region_step_blocks = if state.meshing_options.region_chunks > 0 {
            (state.meshing_options.region_chunks * 16) as f32
        } else {
            0.0
        };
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
                if state.meshing_options.enable_animated_textures {
                    elapsed_secs
                } else {
                    0.0
                },
            ],
            preview_flags: [
                if state.meshing_options.enable_ao {
                    1.0
                } else {
                    0.0
                },
                region_step_blocks,
                has_sel,
                0.0,
            ],
            sel_min,
            sel_max,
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

        let frustum = camera.frustum(self.aspect());
        let eye_pos = camera.eye_position();
        let top_down_ortho = state.view_mode == ViewMode::TopDownOrtho;
        let detail_blocks = crate::chunk_stream::DETAIL_RADIUS_BLOCKS;
        let y_clip = state.y_clip_enabled.then_some(state.y_clip_max);
        let visible_frame = self.voxel_pass.prepare_frame(
            &frustum,
            eye_pos,
            camera.target,
            detail_blocks,
            top_down_ortho,
            camera.ortho_half_height(),
            y_clip,
        );
        let logical_h = (self.config.height as f32) / pixels_per_point.max(1.0);
        let anchor_visual = if state.show_anchor_gizmo || state.anchor.editing {
            state.effective_anchor_mc().map(|pos| AnchorVisual {
                active_pos: glam::Vec3::from_array(pos),
                locked_pos: state.anchor.locked_anchor.map(glam::Vec3::from_array),
                editing: state.anchor.editing,
                hovered: state.hovered_anchor_handle,
                active_handle: state.active_anchor_drag.as_ref().map(|d| d.handle),
            })
        } else {
            None
        };

        // Pass 1A: Opaque + Cutout Voxels (populates color + authoritative `self.depth_view`).
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("voxel_opaque_pass"),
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

            self.voxel_pass
                .draw_opaque_and_cutout(&mut rpass, &self.camera_bg, &visible_frame);

            // Fast path when no translucent blocks are visible: draw gizmos in the same pass.
            if !visible_frame.has_translucent {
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
                    &state.targets,
                    state.bound_target_id.as_deref(),
                    &state.config.theme,
                    state.hovered_handle,
                    state.active_drag.as_ref().map(|d| d.handle),
                    anchor_visual,
                    state.hovered_block,
                );
            }
        }

        // Pass 1B: Exact 4-layer Front-to-Back Depth Peeling OIT + Gizmo Overlay.
        if visible_frame.has_translucent {
            for layer_idx in 0..PEEL_LAYERS {
                let (layer_view, write_depth_view, peel_bg) =
                    self.oit.layer_pass_targets(layer_idx);
                {
                    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("oit_peel_layer_pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: layer_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: write_depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    self.voxel_pass.draw_translucent_peel_layer(
                        &mut rpass,
                        &self.camera_bg,
                        peel_bg,
                        &visible_frame,
                    );
                }
                self.oit.encode_blend_under(&mut encoder, layer_idx);
            }

            // Composite accumulated translucent layers OVER the opaque scene, then draw gizmos
            // against the untouched opaque depth buffer.
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("oit_composite_and_gizmo_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            self.oit.draw_composite_over(&mut rpass);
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
                &state.targets,
                state.bound_target_id.as_deref(),
                &state.config.theme,
                state.hovered_handle,
                state.active_drag.as_ref().map(|d| d.handle),
                anchor_visual,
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
        self.last_inv_view_proj = Some(vp.inverse());
        self.has_rendered_depth = true;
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
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_depth_pick_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    depth_view: &wgpu::TextureView,
    params_buf: &wgpu::Buffer,
    out_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("depth_pick_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: params_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: out_buf.as_entire_binding(),
            },
        ],
    })
}
