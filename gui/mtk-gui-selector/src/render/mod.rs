//! wgpu device, swapchain, depth buffer, voxel pass, gizmo pass, and egui overlay composition.

pub mod gizmo_pass;
mod oit;
pub mod voxel_pass;

use std::sync::Arc;

use mtk_gui_core::{viewport_clear_color, SharedGpuAtlas, ViewportRectPx, WindowViewport};
use mtk_texture::RgbaBuffer;
use wgpu::util::DeviceExt;

use crate::camera::SelectorCamera;
use crate::state::{SelectorState, ViewMode};
use gizmo_pass::{AnchorVisual, GizmoPass};
use oit::{DepthPeelOit, PEEL_LAYERS};
use voxel_pass::{CameraUniform, VoxelPass};

pub struct SelectorRenderer {
    viewport: WindowViewport,
    camera_buf: wgpu::Buffer,
    camera_bg: wgpu::BindGroup,
    pub voxel_pass: VoxelPass,
    oit: DepthPeelOit,
    gizmo_pass: GizmoPass,
}

impl SelectorRenderer {
    pub fn new(
        viewport: WindowViewport,
        static_atlas: Arc<SharedGpuAtlas>,
    ) -> Result<Self, String> {
        let (width, height) = viewport.size();
        let format = viewport.surface_format();
        let depth_format = viewport.depth_format();
        let device = viewport.device();
        let queue = viewport.queue();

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

        let oit = DepthPeelOit::new(
            device,
            width,
            height,
            format,
            depth_format,
            viewport.depth_view(),
        );
        let voxel_pass = VoxelPass::new(
            device,
            queue,
            format,
            depth_format,
            &camera_bgl,
            oit.peel_bind_group_layout(),
            static_atlas,
        );
        let gizmo_pass = GizmoPass::new(device, format, depth_format, &camera_bgl);

        Ok(Self {
            viewport,
            camera_buf,
            camera_bg,
            voxel_pass,
            oit,
            gizmo_pass,
        })
    }

    pub fn viewport(&self) -> &WindowViewport {
        &self.viewport
    }

    pub fn replace_static_atlas(&mut self, static_atlas: Arc<SharedGpuAtlas>) {
        self.voxel_pass.replace_static_atlas(static_atlas);
    }

    pub fn upsert_dynamic_texture(&mut self, name: &str, buf: &RgbaBuffer) {
        self.voxel_pass
            .upsert_texture(self.viewport.device(), self.viewport.queue(), name, buf);
    }

    pub fn upload_tile_near(&mut self, tx: i32, tz: i32, batches: Vec<libmtk::RenderBatch>) {
        self.voxel_pass
            .upload_tile_near(self.viewport.device(), tx, tz, batches);
    }

    pub fn upload_tile_lod(
        &mut self,
        tx: i32,
        tz: i32,
        level: crate::lod_mesher::LodLevel,
        mesh: crate::lod_mesher::LodMeshData,
    ) {
        self.voxel_pass
            .upload_tile_lod(self.viewport.device(), tx, tz, level, mesh);
    }

    pub fn upload_tile_cap(
        &mut self,
        tx: i32,
        tz: i32,
        clip_y: i32,
        mesh: crate::lod_mesher::LodMeshData,
    ) {
        self.voxel_pass
            .upload_tile_cap(self.viewport.device(), tx, tz, clip_y, mesh);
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
        self.viewport.resize(width, height);
        let (w, h) = self.viewport.size();
        self.oit
            .resize(self.viewport.device(), w, h, self.viewport.depth_view());
    }

    /// Picks the nearest opaque surface world position under `(cursor_x, cursor_y)` via GPU Auto-Depth.
    #[inline]
    pub fn pick_world_pos_from_depth(
        &self,
        cursor_x: f32,
        cursor_y: f32,
        scale_factor: f32,
    ) -> Option<glam::Vec3> {
        self.viewport
            .pick_world_pos_from_depth(cursor_x, cursor_y, scale_factor)
    }

    #[inline]
    pub fn size(&self) -> (u32, u32) {
        self.viewport.size()
    }

    pub fn render_frame(
        &mut self,
        camera: &SelectorCamera,
        state: &SelectorState,
        viewport_px: ViewportRectPx,
        egui_ctx: &egui::Context,
        full_output: egui::FullOutput,
        pixels_per_point: f32,
        elapsed_secs: f32,
    ) -> Result<(), wgpu::SurfaceError> {
        let aspect = viewport_px.aspect();
        let vp = camera.view_proj(aspect);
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
        self.viewport
            .queue()
            .write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&cam_uniform));

        let output_frame = self.viewport.acquire_frame()?;
        let frame_view = output_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder =
            self.viewport
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("mtk_gui_selector_encoder"),
                });

        // Clear color synced to Blender viewport background theme.
        let clear_color = viewport_clear_color(&state.config.theme);

        let frustum = camera.frustum(aspect);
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
        let logical_h = (viewport_px.height as f32) / pixels_per_point.max(1.0);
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
                    view: self.viewport.depth_view(),
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            rpass.set_viewport(
                viewport_px.x as f32,
                viewport_px.y as f32,
                viewport_px.width as f32,
                viewport_px.height as f32,
                0.0,
                1.0,
            );
            rpass.set_scissor_rect(
                viewport_px.x,
                viewport_px.y,
                viewport_px.width,
                viewport_px.height,
            );

            self.voxel_pass
                .draw_opaque_and_cutout(&mut rpass, &self.camera_bg, &visible_frame);

            // Fast path when no translucent blocks are visible: draw gizmos in the same pass.
            if !visible_frame.has_translucent {
                self.gizmo_pass.draw(
                    self.viewport.device(),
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
                    rpass.set_viewport(
                        viewport_px.x as f32,
                        viewport_px.y as f32,
                        viewport_px.width as f32,
                        viewport_px.height as f32,
                        0.0,
                        1.0,
                    );
                    rpass.set_scissor_rect(
                        viewport_px.x,
                        viewport_px.y,
                        viewport_px.width,
                        viewport_px.height,
                    );
                    self.voxel_pass.draw_translucent_peel_layer(
                        &mut rpass,
                        &self.camera_bg,
                        peel_bg,
                        &visible_frame,
                    );
                }
                self.oit
                    .encode_blend_under_scissored(&mut encoder, layer_idx, Some(viewport_px));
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
                    view: self.viewport.depth_view(),
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rpass.set_scissor_rect(
                viewport_px.x,
                viewport_px.y,
                viewport_px.width,
                viewport_px.height,
            );
            self.oit.draw_composite_over(&mut rpass);
            rpass.set_viewport(
                viewport_px.x as f32,
                viewport_px.y as f32,
                viewport_px.width as f32,
                viewport_px.height as f32,
                0.0,
                1.0,
            );
            self.gizmo_pass.draw(
                self.viewport.device(),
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
        self.viewport.render_egui_overlay(
            &mut encoder,
            &frame_view,
            egui_ctx,
            full_output,
            pixels_per_point,
        );

        self.viewport.queue().submit(Some(encoder.finish()));
        self.viewport.mark_depth_rendered(vp.inverse(), viewport_px);
        output_frame.present();
        Ok(())
    }
}
