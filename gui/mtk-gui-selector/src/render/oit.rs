//! Exact 4-layer Front-to-Back Depth Peeling Order-Independent Transparency (OIT).
//!
//! Resolves arbitrary overlapping translucent geometry (e.g., ice over water, multi-layer
//! stained glass, Near <-> LOD seams, and Y-Clip translucent caps) with bit-exact Porter-Duff
//! compositing at every pixel without CPU per-quad sorting or double-sided backface artifacts.

use wgpu::util::DeviceExt;

/// Number of exact front-to-back translucent layers peeled per frame.
pub const PEEL_LAYERS: usize = 4;

/// High-precision linear HDR color format for intermediate peel layer and accumulation buffers.
pub const OIT_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

struct OitAttachments {
    layer_view: wgpu::TextureView,
    accum_view: wgpu::TextureView,
    peel_depth_views: [wgpu::TextureView; 2],
    peel_bg_first: wgpu::BindGroup,
    peel_bg_from_0: wgpu::BindGroup,
    peel_bg_from_1: wgpu::BindGroup,
    layer_src_bg: wgpu::BindGroup,
    accum_src_bg: wgpu::BindGroup,
}

/// Manages Depth Peeling OIT render targets, ping-pong depth bind groups, and composite pipelines.
pub struct DepthPeelOit {
    peel_bgl: wgpu::BindGroupLayout,
    composite_bgl: wgpu::BindGroupLayout,
    peel_params_first: wgpu::Buffer,
    peel_params_next: wgpu::Buffer,
    under_pipeline: wgpu::RenderPipeline,
    over_pipeline: wgpu::RenderPipeline,
    depth_format: wgpu::TextureFormat,
    attachments: OitAttachments,
}

impl DepthPeelOit {
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        opaque_depth_view: &wgpu::TextureView,
    ) -> Self {
        let peel_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("oit_peel_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let composite_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("oit_composite_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let peel_params_first = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("oit_peel_params_first"),
            contents: bytemuck::bytes_of(&[0u32, 0, 0, 0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let peel_params_next = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("oit_peel_params_next"),
            contents: bytemuck::bytes_of(&[1u32, 0, 0, 0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let comp_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("oit_composite_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/peel_composite.wgsl").into()),
        });
        let comp_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("oit_composite_layout"),
            bind_group_layouts: &[&composite_bgl],
            push_constant_ranges: &[],
        });

        // Front-to-back UNDER blend into `accum` (initial `(0, 0, 0, 1)` where A = transmittance T):
        //   accum.rgb += T * (layer.rgb)   (layer.rgb is already premultiplied by layer.a)
        //   accum.a    = T * (1 - layer.a)
        let under_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("oit_under_pipeline"),
            layout: Some(&comp_layout),
            vertex: wgpu::VertexState {
                module: &comp_shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &comp_shader,
                entry_point: Some("fs_copy"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: OIT_COLOR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::DstAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // Final OVER composite onto swapchain: `out.rgb = accum.rgb + dst.rgb * accum.a`.
        // Attaches the untouched opaque depth buffer with `Compare::Always` so `gizmo_pass`
        // can execute directly inside the same render pass.
        let over_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("oit_over_pipeline"),
            layout: Some(&comp_layout),
            vertex: wgpu::VertexState {
                module: &comp_shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &comp_shader,
                entry_point: Some("fs_copy"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::SrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let attachments = build_attachments(
            device,
            width,
            height,
            depth_format,
            &peel_bgl,
            &composite_bgl,
            opaque_depth_view,
            &peel_params_first,
            &peel_params_next,
        );

        Self {
            peel_bgl,
            composite_bgl,
            peel_params_first,
            peel_params_next,
            under_pipeline,
            over_pipeline,
            depth_format,
            attachments,
        }
    }

    #[inline]
    pub fn peel_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.peel_bgl
    }

    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        opaque_depth_view: &wgpu::TextureView,
    ) {
        self.attachments = build_attachments(
            device,
            width,
            height,
            self.depth_format,
            &self.peel_bgl,
            &self.composite_bgl,
            opaque_depth_view,
            &self.peel_params_first,
            &self.peel_params_next,
        );
    }

    /// Returns `(layer_color_view, write_depth_view, peel_read_bind_group)` for peel layer `layer_idx`.
    #[inline]
    pub fn layer_pass_targets(
        &self,
        layer_idx: usize,
    ) -> (&wgpu::TextureView, &wgpu::TextureView, &wgpu::BindGroup) {
        let write_slot = layer_idx & 1;
        let peel_bg = if layer_idx == 0 {
            &self.attachments.peel_bg_first
        } else if write_slot == 1 {
            &self.attachments.peel_bg_from_0
        } else {
            &self.attachments.peel_bg_from_1
        };
        (
            &self.attachments.layer_view,
            &self.attachments.peel_depth_views[write_slot],
            peel_bg,
        )
    }

    /// Blends the freshly rendered `layer_view` UNDER `accum_view`.
    /// On `layer_idx == 0`, clears `accum_view` to `(0, 0, 0, 1)` (zero color, 100% transmittance).
    #[cfg(test)]
    pub fn encode_blend_under(&self, encoder: &mut wgpu::CommandEncoder, layer_idx: usize) {
        self.encode_blend_under_scissored(encoder, layer_idx, None);
    }

    /// Blends the freshly rendered `layer_view` UNDER `accum_view`, optionally scissored to
    /// `viewport_px` so pixels outside a docked 3D viewport are skipped.
    pub fn encode_blend_under_scissored(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        layer_idx: usize,
        viewport_px: Option<mtk_gui_core::ViewportRectPx>,
    ) {
        let load = if layer_idx == 0 {
            wgpu::LoadOp::Clear(wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            })
        } else {
            wgpu::LoadOp::Load
        };
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("oit_under_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.attachments.accum_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        if let Some(vp) = viewport_px {
            rpass.set_scissor_rect(vp.x, vp.y, vp.width, vp.height);
        }
        rpass.set_pipeline(&self.under_pipeline);
        rpass.set_bind_group(0, &self.attachments.layer_src_bg, &[]);
        rpass.draw(0..3, 0..1);
    }

    /// Composites the accumulated translucent layers OVER the swapchain inside an active render pass.
    pub fn draw_composite_over<'a>(&'a self, rpass: &mut wgpu::RenderPass<'a>) {
        rpass.set_pipeline(&self.over_pipeline);
        rpass.set_bind_group(0, &self.attachments.accum_src_bg, &[]);
        rpass.draw(0..3, 0..1);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_attachments(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    depth_format: wgpu::TextureFormat,
    peel_bgl: &wgpu::BindGroupLayout,
    composite_bgl: &wgpu::BindGroupLayout,
    opaque_depth_view: &wgpu::TextureView,
    peel_params_first: &wgpu::Buffer,
    peel_params_next: &wgpu::Buffer,
) -> OitAttachments {
    let w = width.max(1);
    let h = height.max(1);
    let layer_view = create_color_view(device, "oit_peel_layer", w, h);
    let accum_view = create_color_view(device, "oit_peel_accum", w, h);
    let d0 = create_peel_depth_view(device, "oit_peel_depth_0", w, h, depth_format);
    let d1 = create_peel_depth_view(device, "oit_peel_depth_1", w, h, depth_format);

    let peel_bg_first = make_peel_bg(
        device,
        "oit_peel_bg_first",
        peel_bgl,
        opaque_depth_view,
        &d1,
        peel_params_first,
    );
    let peel_bg_from_0 = make_peel_bg(
        device,
        "oit_peel_bg_from_0",
        peel_bgl,
        opaque_depth_view,
        &d0,
        peel_params_next,
    );
    let peel_bg_from_1 = make_peel_bg(
        device,
        "oit_peel_bg_from_1",
        peel_bgl,
        opaque_depth_view,
        &d1,
        peel_params_next,
    );

    let layer_src_bg = make_src_bg(device, "oit_layer_src_bg", composite_bgl, &layer_view);
    let accum_src_bg = make_src_bg(device, "oit_accum_src_bg", composite_bgl, &accum_view);

    OitAttachments {
        layer_view,
        accum_view,
        peel_depth_views: [d0, d1],
        peel_bg_first,
        peel_bg_from_0,
        peel_bg_from_1,
        layer_src_bg,
        accum_src_bg,
    }
}

fn create_color_view(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OIT_COLOR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_peel_depth_view(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn make_peel_bg(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    opaque_depth: &wgpu::TextureView,
    prev_depth: &wgpu::TextureView,
    params_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(opaque_depth),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(prev_depth),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params_buf.as_entire_binding(),
            },
        ],
    })
}

fn make_src_bg(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::SelectorCamera;
    use crate::render::voxel_pass::{CameraUniform, VoxelPass};
    use glam::Vec3;
    use libmtk::{RenderBatch, RenderLayer};
    use mtk_texture::RgbaBuffer;
    use std::collections::HashMap;

    fn make_flat_quad_batch(
        chunk_id: i32,
        albedo_key: &str,
        render_layer: RenderLayer,
        y: f32,
    ) -> RenderBatch {
        // CCW outward +Y quad covering [-4..4, -4..4] at height `y`.
        RenderBatch {
            chunk_id,
            render_layer,
            is_animated: false,
            albedo_chunk_id: Some(albedo_key.to_string()),
            overlay_chunk_id: None,
            normal_chunk_id: None,
            orm_chunk_id: None,
            aux_chunk_id: None,
            positions: vec![-4.0, y, -4.0, -4.0, y, 4.0, 4.0, y, 4.0, 4.0, y, -4.0],
            normals: [[0.0, 1.0, 0.0]; 4].as_flattened().to_vec(),
            uvs: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0],
            colors: [[1.0, 1.0, 1.0, 1.0]; 4].as_flattened().to_vec(),
            tint_weights: [[0.0, 0.0]; 4].as_flattened().to_vec(),
            uv_transforms: [[1.0, 1.0, 0.0, 0.0]; 4].as_flattened().to_vec(),
            indices: vec![0, 1, 2, 0, 2, 3],
            anim_timings: Vec::new(),
            anim_frame_sizes: Vec::new(),
        }
    }

    #[test]
    fn headless_gpu_depth_peeling_resolves_ice_over_water_regardless_of_draw_order() {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            }))
        else {
            // Headless CI without GPU adapter: skip cleanly.
            return;
        };
        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        else {
            return;
        };

        let width = 64u32;
        let height = 64u32;
        let color_format = wgpu::TextureFormat::Rgba8Unorm;
        let depth_format = wgpu::TextureFormat::Depth32Float;

        let target_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test_target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: color_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target_view = target_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view =
            create_peel_depth_view(&device, "test_opaque_depth", width, height, depth_format);

        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("test_cam_bgl"),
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

        let mut cam = SelectorCamera::new(Vec3::new(0.0, 2.0, 0.0), 8.0);
        cam.yaw = 0.0;
        cam.pitch = 1.4; // looking nearly straight down onto the frozen river
        let vp = cam.view_proj(1.0);
        let cam_uniform = CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            flags: [0.0, 321.0, 0.0, 0.0],
            preview_flags: [1.0, 0.0, 0.0, 0.0],
            sel_min: [0.0; 4],
            sel_max: [0.0; 4],
        };
        let cam_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("test_cam_buf"),
            contents: bytemuck::bytes_of(&cam_uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let cam_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("test_cam_bg"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: cam_buf.as_entire_binding(),
            }],
        });

        // Distinct solid colors (in sRGB texture, decoded to linear in shader):
        // - riverbed: bright red [255, 0, 0, 255]
        // - water:    pure green [0, 255, 0, 180] (a ≈ 0.706)
        // - ice:      pure blue  [0, 0, 255, 190] (a ≈ 0.745)
        let mut textures = HashMap::new();
        textures.insert("bed".to_string(), RgbaBuffer::solid(2, 2, 255, 0, 0, 255));
        textures.insert("water".to_string(), RgbaBuffer::solid(2, 2, 0, 255, 0, 180));
        textures.insert("ice".to_string(), RgbaBuffer::solid(2, 2, 0, 0, 255, 190));

        let oit = DepthPeelOit::new(
            &device,
            width,
            height,
            color_format,
            depth_format,
            &depth_view,
        );
        let mut voxel_pass = VoxelPass::new(
            &device,
            &queue,
            color_format,
            depth_format,
            &camera_bgl,
            oit.peel_bind_group_layout(),
            mtk_gui_core::SharedGpuAtlas::empty(),
        );
        for (name, buf) in &textures {
            voxel_pass.upsert_texture(&device, &queue, name, buf);
        }

        // Intentionally submit ICE (y=3.0) BEFORE WATER (y=1.89) in different atlas chunks,
        // the exact worst-case draw order that previously blended water ON TOP OF ice!
        voxel_pass.upload_tile_near(
            &device,
            0,
            0,
            vec![
                make_flat_quad_batch(0, "bed", RenderLayer::Opaque, 0.0),
                make_flat_quad_batch(0, "ice", RenderLayer::Translucent, 3.0),
                make_flat_quad_batch(1, "water", RenderLayer::Translucent, 1.89),
            ],
        );

        let frustum = cam.frustum(1.0);
        let visible = voxel_pass.prepare_frame(
            &frustum,
            cam.eye_position(),
            cam.target,
            128.0,
            false,
            32.0,
            None,
        );
        assert!(visible.has_translucent);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test_opaque"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            voxel_pass.draw_opaque_and_cutout(&mut rpass, &cam_bg, &visible);
        }

        for layer_idx in 0..PEEL_LAYERS {
            let (layer_view, write_depth_view, peel_bg) = oit.layer_pass_targets(layer_idx);
            {
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("test_peel"),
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
                voxel_pass.draw_translucent_peel_layer(&mut rpass, &cam_bg, peel_bg, &visible);
            }
            oit.encode_blend_under(&mut encoder, layer_idx);
        }

        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test_composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            oit.draw_composite_over(&mut rpass);
        }

        let bytes_per_row = 256u32; // aligned to 256 for wgpu copy
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test_readback"),
            size: (bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let sub_idx = queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: Some(sub_idx),
            timeout: Some(std::time::Duration::from_secs(5)),
        });
        assert!(rx.recv().unwrap().is_ok());

        let data = slice.get_mapped_range();
        let cx = (width / 2) as usize;
        let cy = (height / 2) as usize;
        let off = cy * bytes_per_row as usize + cx * 4;
        let r = data[off] as f32 / 255.0;
        let g = data[off + 1] as f32 / 255.0;
        let b = data[off + 2] as f32 / 255.0;
        drop(data);
        readback.unmap();

        // Exact analytical Porter-Duff Over: Ice (blue, a=190/255) over Water (green, a=180/255) over Bed (red, a=1.0).
        let a_ice = 190.0 / 255.0;
        let a_water = 180.0 / 255.0;
        let expected_b = a_ice; // ~0.745
        let expected_g = (1.0 - a_ice) * a_water; // ~0.180
        let expected_r = (1.0 - a_ice) * (1.0 - a_water); // ~0.075

        assert!(
            (b - expected_b).abs() < 0.02
                && (g - expected_g).abs() < 0.02
                && (r - expected_r).abs() < 0.02,
            "Depth peeling OIT mismatch! got rgb=({r:.3}, {g:.3}, {b:.3}), expected=({expected_r:.3}, {expected_g:.3}, {expected_b:.3})"
        );
    }
}
