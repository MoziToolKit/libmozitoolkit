//! Yefira-aligned 3D selection box, drag preview, hover block highlight, and 3-axis solid arrow gizmos.
//!
//! All colors, stroke widths, alpha opacities, and handle ratios mirror
//! `yefira/common-core/.../selection/SelectionStyle.java`, `SelectionBoxRenderer.java`, and
//! `GhostGizmoRenderer.java` directly, converted from sRGB ARGB into linear RGBA for the sRGB
//! swapchain, and rendered with crisp camera-scaled 3D edge beams instead of 1px hardware lines.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use wgpu::util::DeviceExt;

use crate::camera::SelectorCamera;
use crate::protocol::{SelectionBox, TargetContainer, ThemePalette};
use crate::state::gizmo::{
    AnchorHandle, GizmoAnchor, GizmoAxis, GizmoHandle, HANDLE_AXIS_RATIO, HANDLE_CENTER_RATIO,
};
use crate::state::{BoxCreateDrag, ViewMode};

// === Exact Yefira `SelectionStyle.java` ARGB constants ===
const ARGB_NORMAL_STROKE: u32 = 0xE600_FFFF;
const ARGB_NORMAL_FILL: u32 = 0x3300_FFFF;
const WIDTH_NORMAL_STROKE: f32 = 2.0;

const ARGB_OVERSIZED_STROKE: u32 = 0xF0FF_2222;
const ARGB_OVERSIZED_FILL: u32 = 0x40FF_2222;
const WIDTH_OVERSIZED_STROKE: f32 = 2.5;

const ARGB_PREVIEW_NORMAL_STROKE: u32 = 0xE600_FF00;
const ARGB_PREVIEW_NORMAL_FILL: u32 = 0x4000_FF00;
const ARGB_PREVIEW_OVERSIZED_STROKE: u32 = 0xF0FF_3300;
const ARGB_PREVIEW_OVERSIZED_FILL: u32 = 0x4DFF_3300;
const WIDTH_PREVIEW_STROKE: f32 = 2.5;

const ARGB_HOVER_BLOCK_STROKE: u32 = 0xFF00_FFEE;
const ARGB_HOVER_BLOCK_FILL: u32 = 0x3300_FFEE;
const WIDTH_HOVER_BLOCK_STROKE: f32 = 3.0;

const ARGB_BOX_CREATE_NORMAL_STROKE: u32 = 0xFF00_FF55;
const ARGB_BOX_CREATE_NORMAL_FILL: u32 = 0x4000_FF55;
const ARGB_BOX_CREATE_OVERSIZED_STROKE: u32 = 0xFFFF_3300;
const ARGB_BOX_CREATE_OVERSIZED_FILL: u32 = 0x4DFF_3300;
const WIDTH_BOX_CREATE_STROKE: f32 = 3.5;
const ARGB_BOX_CREATE_CORNER_START: u32 = 0xFF00_FF55;
const ARGB_BOX_CREATE_CORNER_END: u32 = 0xFFFF_FF55;
const ARGB_BOX_CREATE_CORNER_END_OVERSIZED: u32 = 0xFFFF_7755;

const ARGB_HANDLE_X: u32 = 0xFFFF_3333;
const ARGB_HANDLE_Y: u32 = 0xFF33_FF33;
const ARGB_HANDLE_Z: u32 = 0xFF33_88FF;
const ARGB_HANDLE_CENTER: u32 = 0xFFFF_CC00;
const ARGB_HANDLE_HIGHLIGHT: u32 = 0xFFFF_FF55;

// World Anchor marker & preview tether (matches Blender `[MTK Anchor]` helper Empty)
const ARGB_ANCHOR_HUB: u32 = 0xFFFF_B81E;
const ARGB_ANCHOR_LOCKED: u32 = 0xCCFF_9900;
const ARGB_ANCHOR_TETHER: u32 = 0xE6FF_CC33;

/// Render descriptor for the interactive 3D World Anchor Gizmo.
#[derive(Debug, Clone, Copy)]
pub struct AnchorVisual {
    pub active_pos: Vec3,
    pub locked_pos: Option<Vec3>,
    pub editing: bool,
    pub hovered: Option<AnchorHandle>,
    pub active_handle: Option<AnchorHandle>,
}

// Inactive same-dimension Blender container reference boxes (neutral gray, unobtrusive)
const ARGB_INACTIVE_TARGET_STROKE: u32 = 0xA69A_A2AC;
const ARGB_INACTIVE_TARGET_FILL: u32 = 0x1A8A_929C;
const WIDTH_INACTIVE_TARGET_STROKE: f32 = 1.4;

#[inline]
fn srgb_to_lin(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts a Yefira sRGB `0xAARRGGBB` color into linear `[r, g, b, a]` for sRGB swapchain output.
#[inline]
fn argb_to_linear(argb: u32) -> [f32; 4] {
    let a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let r = srgb_to_lin(((argb >> 16) & 0xFF) as f32 / 255.0);
    let g = srgb_to_lin(((argb >> 8) & 0xFF) as f32 / 255.0);
    let b = srgb_to_lin((argb & 0xFF) as f32 / 255.0);
    [r, g, b, a]
}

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
    /// Depth-tested hairline grid lines (world chunk grid).
    line_pipeline: wgpu::RenderPipeline,
    /// Depth-tested translucent selection fills & bold 3D box edge beams.
    fill_pipeline: wgpu::RenderPipeline,
    /// Always-on-top 3D arrow shafts, cone arrowheads, corner cubes, and box-create corner markers.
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

        let line_pipeline = build_gizmo_pipeline(
            device,
            "gizmo_line_pipeline",
            &layout,
            &shader,
            surface_format,
            depth_format,
            wgpu::PrimitiveTopology::LineList,
            wgpu::CompareFunction::LessEqual,
        );
        let fill_pipeline = build_gizmo_pipeline(
            device,
            "gizmo_fill_pipeline",
            &layout,
            &shader,
            surface_format,
            depth_format,
            wgpu::PrimitiveTopology::TriangleList,
            wgpu::CompareFunction::LessEqual,
        );
        let overlay_tri_pipeline = build_gizmo_pipeline(
            device,
            "gizmo_overlay_tri_pipeline",
            &layout,
            &shader,
            surface_format,
            depth_format,
            wgpu::PrimitiveTopology::TriangleList,
            wgpu::CompareFunction::Always,
        );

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
        viewport_height_px: f32,
        dimension: &str,
        committed_selection: Option<&SelectionBox>,
        drag_preview: Option<&SelectionBox>,
        box_create: Option<BoxCreateDrag>,
        targets: &[TargetContainer],
        bound_target_id: Option<&str>,
        theme: &ThemePalette,
        hovered_handle: Option<GizmoHandle>,
        active_handle: Option<GizmoHandle>,
        anchor_visual: Option<AnchorVisual>,
        hovered_block: Option<[i32; 3]>,
    ) {
        let mut lines: Vec<GizmoVertex> = Vec::with_capacity(256);
        let mut fills: Vec<GizmoVertex> = Vec::with_capacity(512);
        let mut overlay_tris: Vec<GizmoVertex> = Vec::with_capacity(1536);

        let top_down_ortho = camera.mode == ViewMode::TopDownOrtho;
        let eye = camera.eye_position();
        let vp_h = viewport_height_px.max(200.0);

        // Compute world units per logical pixel at a given world point so 3D box edge beams
        // match Yefira's crisp 2.0–3.5px stroke widths at any camera distance or ortho zoom.
        let world_per_px = |point: Vec3| -> f32 {
            if top_down_ortho {
                (2.0 * camera.ortho_half_height()) / vp_h
            } else {
                let dist = (point - eye).length().max(1.0);
                (2.0 * dist * (camera.fov_y * 0.5).tan()) / vp_h
            }
        };

        // 1. Subtle chunk grid on selection base Y plane (or camera target Y when empty).
        let (grid_center, grid_y) = if let Some(sel) = drag_preview.or(committed_selection) {
            (sel.center(), sel.min[1] as f32)
        } else {
            (camera.target, camera.target.y.floor())
        };
        push_chunk_grid(&mut lines, grid_center, grid_y, theme.grid);

        // 1B. Inactive same-dimension Blender save containers rendered as neutral gray reference boxes
        //     so users can see every existing container's footprint without visual fighting.
        let inactive_stroke = argb_to_linear(ARGB_INACTIVE_TARGET_STROKE);
        let inactive_fill = argb_to_linear(ARGB_INACTIVE_TARGET_FILL);
        for target in targets {
            if target.dimension != dimension {
                continue;
            }
            if bound_target_id.is_some_and(|id| id == target.id) {
                continue;
            }
            let t_box =
                SelectionBox::from_corners(target.dimension.clone(), target.min, target.max);
            let mn = t_box.aabb_min();
            let mx = t_box.aabb_max();
            let beam_r =
                (world_per_px(t_box.center()) * WIDTH_INACTIVE_TARGET_STROKE * 0.65).max(0.022);
            push_aabb_faces(&mut fills, mn, mx, inactive_fill);
            push_aabb_thick_edges(&mut fills, mn, mx, beam_r, inactive_stroke);
        }

        // 2. Committed selection box (exact Yefira cyan / oversized alert red).
        if let Some(sel) = committed_selection {
            let mn = sel.aabb_min();
            let mx = sel.aabb_max();
            let oversized = sel.is_oversized();
            let stroke = argb_to_linear(if oversized {
                ARGB_OVERSIZED_STROKE
            } else {
                ARGB_NORMAL_STROKE
            });
            let fill = argb_to_linear(if oversized {
                ARGB_OVERSIZED_FILL
            } else {
                ARGB_NORMAL_FILL
            });
            let width_px = if oversized {
                WIDTH_OVERSIZED_STROKE
            } else {
                WIDTH_NORMAL_STROKE
            };
            let beam_r = (world_per_px(sel.center()) * width_px * 0.65).max(0.03);
            push_aabb_faces(&mut fills, mn, mx, fill);
            push_aabb_thick_edges(&mut fills, mn, mx, beam_r, stroke);
        }

        // 3. Active Gizmo drag preview box (exact Yefira lime green / oversized red-orange)
        //    rendered alongside the committed cyan box, matching `SelectionBoxRenderer.java`.
        if let Some(prev) = drag_preview {
            let mn = prev.aabb_min();
            let mx = prev.aabb_max();
            let oversized = prev.is_oversized();
            let stroke = argb_to_linear(if oversized {
                ARGB_PREVIEW_OVERSIZED_STROKE
            } else {
                ARGB_PREVIEW_NORMAL_STROKE
            });
            let fill = argb_to_linear(if oversized {
                ARGB_PREVIEW_OVERSIZED_FILL
            } else {
                ARGB_PREVIEW_NORMAL_FILL
            });
            let beam_r = (world_per_px(prev.center()) * WIDTH_PREVIEW_STROKE * 0.70).max(0.035);
            push_aabb_faces(&mut fills, mn, mx, fill);
            push_aabb_thick_edges(&mut fills, mn, mx, beam_r, stroke);
        }

        // 4. Active Box Creation drag preview (exact Yefira bright green + Start/End corner points),
        //    hiding corner gizmos during creation just like `GhostGizmoRenderer.java:46-72`.
        if let Some(bc) = box_create {
            let create_sel = bc.preview_box(dimension);
            let mn = create_sel.aabb_min();
            let mx = create_sel.aabb_max();
            let oversized = create_sel.is_oversized();
            let stroke = argb_to_linear(if oversized {
                ARGB_BOX_CREATE_OVERSIZED_STROKE
            } else {
                ARGB_BOX_CREATE_NORMAL_STROKE
            });
            let fill = argb_to_linear(if oversized {
                ARGB_BOX_CREATE_OVERSIZED_FILL
            } else {
                ARGB_BOX_CREATE_NORMAL_FILL
            });
            let beam_r =
                (world_per_px(create_sel.center()) * WIDTH_BOX_CREATE_STROKE * 0.75).max(0.045);
            push_aabb_faces(&mut fills, mn, mx, fill);
            push_aabb_thick_edges(&mut fills, mn, mx, beam_r, stroke);

            let start_pt = Vec3::new(
                bc.start_block[0] as f32 + 0.5,
                bc.start_block[1] as f32 + 0.5,
                bc.start_block[2] as f32 + 0.5,
            );
            let end_pt = Vec3::new(
                bc.current_block[0] as f32 + 0.5,
                bc.current_block[1] as f32 + 0.5,
                bc.current_block[2] as f32 + 0.5,
            );
            let s_r = (world_per_px(start_pt) * 5.0).max(0.18);
            let e_r = (world_per_px(end_pt) * 5.0).max(0.18);
            let start_col = argb_to_linear(if oversized {
                ARGB_BOX_CREATE_OVERSIZED_STROKE
            } else {
                ARGB_BOX_CREATE_CORNER_START
            });
            let end_col = argb_to_linear(if oversized {
                ARGB_BOX_CREATE_CORNER_END_OVERSIZED
            } else {
                ARGB_BOX_CREATE_CORNER_END
            });
            push_aabb_faces(
                &mut overlay_tris,
                start_pt - Vec3::splat(s_r),
                start_pt + Vec3::splat(s_r),
                start_col,
            );
            push_aabb_faces(
                &mut overlay_tris,
                end_pt - Vec3::splat(e_r),
                end_pt + Vec3::splat(e_r),
                end_col,
            );
        } else {
            // 5. Free cursor hovered block outline (glowing cyan) when empty or Shift-drawing.
            if let Some([bx, by, bz]) = hovered_block {
                let bmin = Vec3::new(bx as f32, by as f32, bz as f32);
                let bmax = bmin + Vec3::ONE;
                let center = bmin + Vec3::splat(0.5);
                let beam_r = (world_per_px(center) * WIDTH_HOVER_BLOCK_STROKE * 0.70).max(0.035);
                push_aabb_faces(
                    &mut fills,
                    bmin,
                    bmax,
                    argb_to_linear(ARGB_HOVER_BLOCK_FILL),
                );
                push_aabb_thick_edges(
                    &mut fills,
                    bmin,
                    bmax,
                    beam_r,
                    argb_to_linear(ARGB_HOVER_BLOCK_STROKE),
                );
            }

            // 6. Yefira-aligned 3-axis 3D Arrow Gizmos at Pos1, Pos2, and Center (always visible on top).
            if let Some(effective_sel) = drag_preview.or(committed_selection) {
                let highlighted = active_handle.or(hovered_handle);
                let col_x = argb_to_linear(ARGB_HANDLE_X);
                let col_y = argb_to_linear(ARGB_HANDLE_Y);
                let col_z = argb_to_linear(ARGB_HANDLE_Z);
                let col_center = argb_to_linear(ARGB_HANDLE_CENTER);
                let col_hi = argb_to_linear(ARGB_HANDLE_HIGHLIGHT);

                for anchor in GizmoAnchor::ALL {
                    let origin = anchor.world_origin(effective_sel);
                    let dist = (origin - eye).length().max(0.5);
                    let axis_len = if top_down_ortho {
                        (camera.ortho_half_height() * 0.15).max(2.0)
                    } else {
                        dist * HANDLE_AXIS_RATIO
                    };
                    let hub_half = if top_down_ortho {
                        (camera.ortho_half_height() * 0.015).max(0.28)
                    } else {
                        (dist * HANDLE_CENTER_RATIO).max(0.18)
                    };

                    let is_center_anchor = anchor == GizmoAnchor::Center;
                    let hub_hot = highlighted
                        == Some(GizmoHandle {
                            anchor,
                            axis: GizmoAxis::Center,
                        });
                    let hub_col = if hub_hot { col_hi } else { col_center };
                    let hsz = if hub_hot {
                        hub_half * 1.35
                    } else if is_center_anchor {
                        hub_half * 0.85
                    } else {
                        hub_half
                    };

                    // Corner hubs: translucent gold cube + crisp gold border (matches GhostGizmoRenderer:135)
                    let hub_fill = if is_center_anchor {
                        hub_col
                    } else {
                        [hub_col[0], hub_col[1], hub_col[2], 0.55]
                    };
                    push_aabb_faces(
                        &mut overlay_tris,
                        origin - Vec3::splat(hsz),
                        origin + Vec3::splat(hsz),
                        hub_fill,
                    );
                    if !is_center_anchor {
                        push_aabb_thick_edges(
                            &mut overlay_tris,
                            origin - Vec3::splat(hsz),
                            origin + Vec3::splat(hsz),
                            hsz * 0.16,
                            hub_col,
                        );
                    }

                    for axis in GizmoAxis::AXES {
                        if top_down_ortho && axis == GizmoAxis::Y {
                            continue;
                        }
                        let hot = highlighted == Some(GizmoHandle { anchor, axis });
                        let base_col = match axis {
                            GizmoAxis::X => col_x,
                            GizmoAxis::Y => col_y,
                            GizmoAxis::Z => col_z,
                            GizmoAxis::Center => col_center,
                        };
                        // Center gizmo arrows use 0xAA alpha (0.667) & thinner shaft, matching GhostGizmoRenderer:168-179.
                        let col = if hot {
                            col_hi
                        } else if is_center_anchor {
                            [base_col[0], base_col[1], base_col[2], 0.667]
                        } else {
                            base_col
                        };

                        let width_scale = if is_center_anchor { 0.72 } else { 1.0 };
                        let shaft_r = axis_len * if hot { 0.028 } else { 0.018 } * width_scale;
                        let cone_r = axis_len * if hot { 0.075 } else { 0.054 } * width_scale;
                        let cone_len = axis_len * 0.24;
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
            }

            // 7. Interactive 3D World Anchor Gizmo (gold octahedron + RGB Move arrows + preview tether).
            if let Some(av) = anchor_visual {
                let col_x = argb_to_linear(ARGB_HANDLE_X);
                let col_y = argb_to_linear(ARGB_HANDLE_Y);
                let col_z = argb_to_linear(ARGB_HANDLE_Z);
                let col_hi = argb_to_linear(ARGB_HANDLE_HIGHLIGHT);
                let col_anchor = argb_to_linear(ARGB_ANCHOR_HUB);
                let col_locked = argb_to_linear(ARGB_ANCHOR_LOCKED);
                let col_tether = argb_to_linear(ARGB_ANCHOR_TETHER);

                // Ghosted locked origin marker + golden tether beam when previewing an anchor offset.
                if av.editing {
                    if let Some(locked) = av.locked_pos {
                        if (av.active_pos - locked).length() > 1e-3 {
                            let locked_r = (world_per_px(locked) * 6.0).max(0.16);
                            push_octahedron(&mut overlay_tris, locked, locked_r, col_locked);
                            let mid = (locked + av.active_pos) * 0.5;
                            let beam_r = (world_per_px(mid) * 2.0).max(0.035);
                            push_beam(&mut overlay_tris, locked, av.active_pos, beam_r, col_tether);
                        }
                    }
                }

                let origin = av.active_pos;
                let dist = (origin - eye).length().max(0.5);
                let axis_len = if top_down_ortho {
                    (camera.ortho_half_height() * 0.14).max(2.0)
                } else {
                    dist * HANDLE_AXIS_RATIO * 0.92
                };
                let hub_r = if top_down_ortho {
                    (camera.ortho_half_height() * 0.022).max(0.32)
                } else {
                    (dist * HANDLE_CENTER_RATIO * 1.45).max(0.24)
                };

                let highlighted = av.active_handle.or(av.hovered);
                let hub_hot = highlighted
                    == Some(AnchorHandle {
                        axis: GizmoAxis::Center,
                    });
                let hub_col = if hub_hot { col_hi } else { col_anchor };
                let r = if hub_hot { hub_r * 1.3 } else { hub_r };
                push_octahedron(&mut overlay_tris, origin, r, hub_col);

                for axis in GizmoAxis::AXES {
                    if top_down_ortho && axis == GizmoAxis::Y {
                        continue;
                    }
                    let hot = highlighted == Some(AnchorHandle { axis });
                    let base_col = match axis {
                        GizmoAxis::X => col_x,
                        GizmoAxis::Y => col_y,
                        GizmoAxis::Z => col_z,
                        GizmoAxis::Center => col_anchor,
                    };
                    let col = if hot { col_hi } else { base_col };
                    let shaft_r = axis_len * if hot { 0.026 } else { 0.017 };
                    let cone_r = axis_len * if hot { 0.072 } else { 0.052 };
                    let cone_len = axis_len * 0.24;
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

#[allow(clippy::too_many_arguments)]
fn build_gizmo_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    topology: wgpu::PrimitiveTopology,
    depth_compare: wgpu::CompareFunction,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[GizmoVertex::layout()],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: false,
            depth_compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

/// Emits 12 solid 3D thin box-beams along the edges of `[mn, mx]` so selection outlines look bold
/// and crisp on Retina/HiDPI Metal & Vulkan surfaces (where `LineList` is locked to 1 physical px).
fn push_aabb_thick_edges(out: &mut Vec<GizmoVertex>, mn: Vec3, mx: Vec3, r: f32, color: [f32; 4]) {
    // 4 edges along X
    for y in [mn.y, mx.y] {
        for z in [mn.z, mx.z] {
            push_aabb_faces(
                out,
                Vec3::new(mn.x - r, y - r, z - r),
                Vec3::new(mx.x + r, y + r, z + r),
                color,
            );
        }
    }
    // 4 edges along Y
    for x in [mn.x, mx.x] {
        for z in [mn.z, mx.z] {
            push_aabb_faces(
                out,
                Vec3::new(x - r, mn.y - r, z - r),
                Vec3::new(x + r, mx.y + r, z + r),
                color,
            );
        }
    }
    // 4 edges along Z
    for x in [mn.x, mx.x] {
        for y in [mn.y, mx.y] {
            push_aabb_faces(
                out,
                Vec3::new(x - r, y - r, mn.z - r),
                Vec3::new(x + r, y + r, mx.z + r),
                color,
            );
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

        let s0 = origin + n0 * shaft_radius;
        let s1 = origin + n1 * shaft_radius;
        let e0 = shaft_end + n0 * shaft_radius;
        let e1 = shaft_end + n1 * shaft_radius;
        push_quad(out, s0, s1, e1, e0, shade);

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

/// Emits a shaded 3D octahedron (diamond marker) centered at `center` with radius `r`.
fn push_octahedron(out: &mut Vec<GizmoVertex>, center: Vec3, r: f32, color: [f32; 4]) {
    let top = center + Vec3::Y * r;
    let bot = center - Vec3::Y * r;
    let ring = [
        center + Vec3::X * r,
        center + Vec3::Z * r,
        center - Vec3::X * r,
        center - Vec3::Z * r,
    ];
    let darker = [
        (color[0] * 0.78).min(1.0),
        (color[1] * 0.78).min(1.0),
        (color[2] * 0.78).min(1.0),
        color[3],
    ];
    let v = |p: Vec3, c: [f32; 4]| GizmoVertex {
        position: p.to_array(),
        color: c,
    };
    for i in 0..4 {
        let a = ring[i];
        let b = ring[(i + 1) % 4];
        let c_top = if i % 2 == 0 { color } else { darker };
        let c_bot = if i % 2 == 0 { darker } else { color };
        out.extend_from_slice(&[v(top, c_top), v(a, c_top), v(b, c_top)]);
        out.extend_from_slice(&[v(bot, c_bot), v(b, c_bot), v(a, c_bot)]);
    }
}

/// Emits a crisp 4-sided 3D beam between arbitrary world points `a` and `b`.
fn push_beam(out: &mut Vec<GizmoVertex>, a: Vec3, b: Vec3, radius: f32, color: [f32; 4]) {
    let diff = b - a;
    let len = diff.length();
    if len <= 1e-4 {
        return;
    }
    let dir = diff / len;
    let ref_up = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let u = dir.cross(ref_up).normalize() * radius;
    let v = dir.cross(u).normalize() * radius;
    let offsets = [u + v, -u + v, -u - v, u - v];
    for i in 0..4 {
        let o0 = offsets[i];
        let o1 = offsets[(i + 1) % 4];
        push_quad(out, a + o0, a + o1, b + o1, b + o0, color);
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

fn push_chunk_grid(out: &mut Vec<GizmoVertex>, center: Vec3, y: f32, grid_color: [f32; 4]) {
    let cx0 = ((center.x / 16.0).floor() as i32) * 16;
    let cz0 = ((center.z / 16.0).floor() as i32) * 16;
    let span = 8 * 16;
    let col = [
        srgb_to_lin(grid_color[0]),
        srgb_to_lin(grid_color[1]),
        srgb_to_lin(grid_color[2]),
        0.26,
    ];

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
