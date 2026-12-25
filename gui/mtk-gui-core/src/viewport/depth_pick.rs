//! GPU `Depth32Float` buffer creation and Blender-style concentric Auto-Depth picking.

use std::time::Duration;

use wgpu::util::DeviceExt;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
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

pub(crate) fn create_depth_view(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mtk_gui_viewport_depth"),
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

pub(crate) struct DepthPicker {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    bg: wgpu::BindGroup,
    params_buf: wgpu::Buffer,
    out_buf: wgpu::Buffer,
    readback_buf: wgpu::Buffer,
}

impl DepthPicker {
    pub(crate) fn new(device: &wgpu::Device, depth_view: &wgpu::TextureView) -> Self {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth_pick_shader"),
            source: wgpu::ShaderSource::Wgsl(DEPTH_PICK_WGSL.into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth_pick_pl"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("depth_pick_pipeline"),
            layout: Some(&pl),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("depth_pick_params"),
            contents: bytemuck::bytes_of(&[0_i32; 4]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let out_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("depth_pick_out"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mtk_gui_depth_readback"),
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let bg = create_bind_group(device, &bgl, depth_view, &params_buf, &out_buf);
        Self {
            bgl,
            pipeline,
            bg,
            params_buf,
            out_buf,
            readback_buf,
        }
    }

    pub(crate) fn resize(&mut self, device: &wgpu::Device, depth_view: &wgpu::TextureView) {
        self.bg = create_bind_group(
            device,
            &self.bgl,
            depth_view,
            &self.params_buf,
            &self.out_buf,
        );
    }

    pub(crate) fn pick_world_pos(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        viewport_px: super::ViewportRectPx,
        inv_vp: glam::Mat4,
        cursor_x: f32,
        cursor_y: f32,
        scale_factor: f32,
    ) -> Option<glam::Vec3> {
        let w = width as i32;
        let h = height as i32;
        if w <= 0 || h <= 0 {
            return None;
        }
        if !viewport_px.contains_px(cursor_x, cursor_y) {
            return None;
        }
        if cursor_x < 0.0 || cursor_y < 0.0 || cursor_x >= w as f32 || cursor_y >= h as f32 {
            return None;
        }

        let cx = (cursor_x as i32).clamp(0, w - 1);
        let cy = (cursor_y as i32).clamp(0, h - 1);
        let scale = scale_factor.max(1.0);
        let r1 = (2.0 * scale).round().clamp(2.0, 6.0) as i32;
        let r2 = (4.0 * scale).round().clamp(4.0, MAX_DEPTH_PICK_RADIUS) as i32;

        let params: [i32; 4] = [cx, cy, r1, r2];
        queue.write_buffer(&self.params_buf, 0, bytemuck::bytes_of(&params));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("depth_pick_encoder"),
        });
        {
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("depth_pick_pass"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.pipeline);
            cpass.set_bind_group(0, &self.bg, &[]);
            cpass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.out_buf, 0, &self.readback_buf, 0, 4);
        let sub_idx = queue.submit(Some(encoder.finish()));

        let slice = self.readback_buf.slice(..4);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::Wait {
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
        self.readback_buf.unmap();

        if !z_ndc.is_finite() || !(0.0..0.999_999).contains(&z_ndc) {
            return None;
        }
        let (ndc_x, ndc_y) = viewport_px.pixel_to_ndc(cx as f32 + 0.5, cy as f32 + 0.5);
        let world_h = inv_vp * glam::Vec4::new(ndc_x, ndc_y, z_ndc, 1.0);
        if world_h.w.abs() <= 1e-6 {
            return None;
        }
        let world_pos = world_h.truncate() / world_h.w;
        world_pos.is_finite().then_some(world_pos)
    }
}

fn create_bind_group(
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
