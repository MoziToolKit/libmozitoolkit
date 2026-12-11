//! Yefira-style 3D selection box, hover block preview, and 3-axis solid arrow gizmos
//! (`Pos1`, `Pos2`, `Center` with X/Y/Z 3D cylindrical shafts + conical arrowheads).

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use wgpu::util::DeviceExt;

use crate::camera::SelectorCamera;
use crate::protocol::{SelectionBox, ThemePalette};
use crate::state::gizmo::{
    GizmoAnchor, GizmoAxis, GizmoHandle, HANDLE_AXIS_RATIO, HANDLE_CENTER_RATIO,
};
use crate::state::ViewMode;

const COLOR_HIGHLIGHT: [f32; 4] = [1.0, 1.0, 0.33, 1.0]; // Yefira bright yellow highlight
const COLOR_CENTER_GOLD: [f32; 4] = [1.0, 0.80, 0.0, 0.95]; // Yefira gold center cube
const COLOR_PREVIEW_LIME: [f32; 4] = [0.0, 1.0, 0.25, 0.95]; // Yefira drag preview lime green
const COLOR_HOVER_BLOCK: [f32; 4] = [0.0, 1.0, 0.93, 0.95]; // Yefira glowing cyan block hover

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GizmoVertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
}

impl GizmoVertex {
    const ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x4,
    ];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRS,
        }
    }
}

pub struct GizmoPass {
    /// Depth-tested wireframe lines (world chunk grid & selection box).
    line_pipeline: wgpu::RenderPipeline,
    /// Depth-tested translucent selection fill faces.
    fill_pipeline: wgpu::RenderPipeline,
    /// Always-on-top 3D arrow shafts, cone arrowheads, and corner cubes (never buried in terrain).
    overlay_tri_pipeline: wgpu::RenderPipeline,
}

impl GizmoPass {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        camera_bind_group_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gizmo_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/gizmo.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gizmo_pipeline_layout"),
            bind_group_layouts: &[camera_bind_group_layout],
            push_constant_ranges: &[],
        });

        let line_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gizmo_line_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[GizmoVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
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

        let fill_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gizmo_fill_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[GizmoVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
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

        let overlay_tri_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gizmo_overlay_tri_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[GizmoVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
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

        Self {
            line_pipeline,
            fill_pipeline,
            overlay_tri_pipeline,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        rpass: &mut wgpu::RenderPass<'_>,
        camera_bg: &wgpu::BindGroup,
        camera: &SelectorCamera,
        selection: &SelectionBox,
        theme: &ThemePalette,
        hovered_handle: Option<GizmoHandle>,
        active_handle: Option<GizmoHandle>,
        is_box_creating: bool,
        hovered_block: Option<[i32; 3]>,
    ) {
        let mut lines: Vec<GizmoVertex> = Vec::with_capacity(512);
        let mut fills: Vec<GizmoVertex> = Vec::with_capacity(128);
        let mut overlay_tris: Vec<GizmoVertex> = Vec::with_capacity(1024);

        let top_down_ortho = camera.mode == ViewMode::TopDownOrtho;
        let eye = camera.eye_position();
        let is_dragging = active_handle.is_some() || is_box_creating;

        // 1. Subtle chunk grid on selection base Y plane.
        push_chunk_grid(&mut lines, selection, theme.grid);

        // 2. Selection bounding box wireframe + subtle translucent fill (Yefira color semantics).
        let mn = selection.aabb_min();
        let mx = selection.aabb_max();
        let stroke_col = if selection.is_oversized() {
            if is_dragging {
                [1.0, 0.20, 0.0, 0.95]
            } else {
                theme.error
            }
        } else if is_dragging {
            COLOR_PREVIEW_LIME
        } else {
            theme.selection_outline
        };
        push_aabb_wireframe(&mut lines, mn, mx, stroke_col);
        push_aabb_faces(
            &mut fills,
            mn,
            mx,
            [stroke_col[0], stroke_col[1], stroke_col[2], 0.12],
        );

        // 3. Optional glowing hovered block preview when Shift-drawing a new selection.
        if let Some([bx, by, bz]) = hovered_block {
            let bmin = Vec3::new(bx as f32, by as f32, bz as f32);
            let bmax = bmin + Vec3::ONE;
            push_aabb_wireframe(&mut lines, bmin, bmax, COLOR_HOVER_BLOCK);
            push_aabb_faces(
                &mut fills,
                bmin,
                bmax,
                [
                    COLOR_HOVER_BLOCK[0],
                    COLOR_HOVER_BLOCK[1],
                    COLOR_HOVER_BLOCK[2],
                    0.22,
                ],
            );
        }

        // 4. Yefira-aligned 3-axis 3D Arrow Gizmos at Pos1, Pos2, and Center (always visible on top).
        let highlighted = active_handle.or(hovered_handle);
        for anchor in GizmoAnchor::ALL {
            let origin = anchor.world_origin(selection);
            let dist = (origin - eye).length().max(0.5);
            let axis_len = if top_down_ortho {
                (camera.ortho_half_height() * 0.22).max(2.0)
            } else {
                dist * HANDLE_AXIS_RATIO
            };
            let hub_half = if top_down_ortho {
                (camera.ortho_half_height() * 0.025).max(0.4)
            } else {
                (dist * HANDLE_CENTER_RATIO).max(0.25)
            };

            let is_center_anchor = anchor == GizmoAnchor::Center;
            let hub_hot = highlighted
                == Some(GizmoHandle {
                    anchor,
                    axis: GizmoAxis::Center,
                });
            let hub_col = if hub_hot {
                COLOR_HIGHLIGHT
            } else {
                COLOR_CENTER_GOLD
            };
            let hsz = if hub_hot {
                hub_half * 1.35
            } else if is_center_anchor {
                hub_half * 0.85
            } else {
                hub_half
            };
            push_aabb_faces(
                &mut overlay_tris,
                origin - Vec3::splat(hsz),
                origin + Vec3::splat(hsz),
                hub_col,
            );

            for axis in GizmoAxis::AXES {
                if top_down_ortho && axis == GizmoAxis::Y {
                    continue;
                }
                let hot = highlighted == Some(GizmoHandle { anchor, axis });
                let base_col = match axis {
                    GizmoAxis::X => theme.axis_x,
                    GizmoAxis::Y => theme.axis_y,
                    GizmoAxis::Z => theme.axis_z,
                    GizmoAxis::Center => COLOR_CENTER_GOLD,
                };
                let col = if hot {
                    COLOR_HIGHLIGHT
                } else if is_center_anchor {
                    [base_col[0], base_col[1], base_col[2], 0.78]
                } else {
                    [base_col[0], base_col[1], base_col[2], 0.96]
                };

                let shaft_r = axis_len * if hot { 0.042 } else { 0.028 };
                let cone_r = axis_len * if hot { 0.11 } else { 0.082 };
                let cone_len = axis_len * 0.26;
                push_3d_arrow(
                    &mut overlay_tris,
                    origin,
                    axis.unit_dir(),
                    axis_len,
                    shaft_r,
                    cone_r,
                    cone_len,
                    col,
                );
            }
        }

        if !fills.is_empty() {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gizmo_fill_vb"),
                contents: bytemuck::cast_slice(&fills),
                usage: wgpu::BufferUsages::VERTEX,
            });
            rpass.set_pipeline(&self.fill_pipeline);
            rpass.set_bind_group(0, camera_bg, &[]);
            rpass.set_vertex_buffer(0, vb.slice(..));
            rpass.draw(0..fills.len() as u32, 0..1);
        }

        if !lines.is_empty() {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gizmo_line_vb"),
                contents: bytemuck::cast_slice(&lines),
                usage: wgpu::BufferUsages::VERTEX,
            });
            rpass.set_pipeline(&self.line_pipeline);
            rpass.set_bind_group(0, camera_bg, &[]);
            rpass.set_vertex_buffer(0, vb.slice(..));
            rpass.draw(0..lines.len() as u32, 0..1);
        }

        if !overlay_tris.is_empty() {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gizmo_overlay_tri_vb"),
                contents: bytemuck::cast_slice(&overlay_tris),
                usage: wgpu::BufferUsages::VERTEX,
            });
            rpass.set_pipeline(&self.overlay_tri_pipeline);
            rpass.set_bind_group(0, camera_bg, &[]);
            rpass.set_vertex_buffer(0, vb.slice(..));
            rpass.draw(0..overlay_tris.len() as u32, 0..1);
        }
    }
}

/// Emits a solid 3D hexagonal shaft + 6-sided cone arrowhead along `dir`.
#[allow(clippy::too_many_arguments)]
fn push_3d_arrow(
    out: &mut Vec<GizmoVertex>,
    origin: Vec3,
    dir: Vec3,
    total_len: f32,
    shaft_radius: f32,
    cone_radius: f32,
    cone_len: f32,
    color: [f32; 4],
) {
    let ref_up = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let u = dir.cross(ref_up).normalize();
    let v = dir.cross(u).normalize();

    let shaft_end = origin + dir * (total_len - cone_len).max(total_len * 0.5);
    let tip = origin + dir * total_len;
    let segments = 6usize;

    let darker = [
        (color[0] * 0.78).min(1.0),
        (color[1] * 0.78).min(1.0),
        (color[2] * 0.78).min(1.0),
        color[3],
    ];

    for i in 0..segments {
        let a0 = (i as f32) * std::f32::consts::TAU / (segments as f32);
        let a1 = ((i + 1) as f32) * std::f32::consts::TAU / (segments as f32);
        let n0 = u * a0.cos() + v * a0.sin();
        let n1 = u * a1.cos() + v * a1.sin();

        let shade = if i % 2 == 0 { color } else { darker };

        // Shaft quad
        let s0 = origin + n0 * shaft_radius;
        let s1 = origin + n1 * shaft_radius;
        let e0 = shaft_end + n0 * shaft_radius;
        let e1 = shaft_end + n1 * shaft_radius;
        push_quad(out, s0, s1, e1, e0, shade);

        // Cone arrowhead side triangle
        let c0 = shaft_end + n0 * cone_radius;
        let c1 = shaft_end + n1 * cone_radius;
        out.push(GizmoVertex {
            position: c0.to_array(),
            color: shade,
        });
        out.push(GizmoVertex {
            position: c1.to_array(),
            color: shade,
        });
        out.push(GizmoVertex {
            position: tip.to_array(),
            color,
        });

        // Cone base cap
        out.push(GizmoVertex {
            position: shaft_end.to_array(),
            color: darker,
        });
        out.push(GizmoVertex {
            position: c1.to_array(),
            color: darker,
        });
        out.push(GizmoVertex {
            position: c0.to_array(),
            color: darker,
        });
    }
}

fn push_line(out: &mut Vec<GizmoVertex>, a: Vec3, b: Vec3, color: [f32; 4]) {
    out.push(GizmoVertex {
        position: a.to_array(),
        color,
    });
    out.push(GizmoVertex {
        position: b.to_array(),
        color,
    });
}

fn push_quad(out: &mut Vec<GizmoVertex>, p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, color: [f32; 4]) {
    let v = |p: Vec3| GizmoVertex {
        position: p.to_array(),
        color,
    };
    out.extend_from_slice(&[v(p0), v(p1), v(p2), v(p0), v(p2), v(p3)]);
}

fn push_aabb_wireframe(out: &mut Vec<GizmoVertex>, mn: Vec3, mx: Vec3, color: [f32; 4]) {
    let c000 = Vec3::new(mn.x, mn.y, mn.z);
    let c100 = Vec3::new(mx.x, mn.y, mn.z);
    let c110 = Vec3::new(mx.x, mx.y, mn.z);
    let c010 = Vec3::new(mn.x, mx.y, mn.z);
    let c001 = Vec3::new(mn.x, mn.y, mx.z);
    let c101 = Vec3::new(mx.x, mn.y, mx.z);
    let c111 = Vec3::new(mx.x, mx.y, mx.z);
    let c011 = Vec3::new(mn.x, mx.y, mx.z);

    for (a, b) in [
        (c000, c100),
        (c100, c101),
        (c101, c001),
        (c001, c000),
        (c010, c110),
        (c110, c111),
        (c111, c011),
        (c011, c010),
        (c000, c010),
        (c100, c110),
        (c101, c111),
        (c001, c011),
    ] {
        push_line(out, a, b, color);
    }
}

fn push_aabb_faces(out: &mut Vec<GizmoVertex>, mn: Vec3, mx: Vec3, color: [f32; 4]) {
    let c000 = Vec3::new(mn.x, mn.y, mn.z);
    let c100 = Vec3::new(mx.x, mn.y, mn.z);
    let c110 = Vec3::new(mx.x, mx.y, mn.z);
    let c010 = Vec3::new(mn.x, mx.y, mn.z);
    let c001 = Vec3::new(mn.x, mn.y, mx.z);
    let c101 = Vec3::new(mx.x, mn.y, mx.z);
    let c111 = Vec3::new(mx.x, mx.y, mx.z);
    let c011 = Vec3::new(mn.x, mx.y, mx.z);

    push_quad(out, c100, c110, c111, c101, color); // +X
    push_quad(out, c001, c011, c010, c000, color); // -X
    push_quad(out, c010, c011, c111, c110, color); // +Y
    push_quad(out, c000, c100, c101, c001, color); // -Y
    push_quad(out, c001, c101, c111, c011, color); // +Z
    push_quad(out, c100, c000, c010, c110, color); // -Z
}

fn push_chunk_grid(out: &mut Vec<GizmoVertex>, selection: &SelectionBox, grid_color: [f32; 4]) {
    let center = selection.center();
    let cx0 = ((center.x / 16.0).floor() as i32) * 16;
    let cz0 = ((center.z / 16.0).floor() as i32) * 16;
    let y = selection.min[1] as f32;
    let span = 8 * 16;
    let col = [grid_color[0], grid_color[1], grid_color[2], 0.30];

    for step in (-span..=span).step_by(16) {
        let x = (cx0 + step) as f32;
        push_line(
            out,
            Vec3::new(x, y, (cz0 - span) as f32),
            Vec3::new(x, y, (cz0 + span) as f32),
            col,
        );
        let z = (cz0 + step) as f32;
        push_line(
            out,
            Vec3::new((cx0 - span) as f32, y, z),
            Vec3::new((cx0 + span) as f32, y, z),
            col,
        );
    }
}
