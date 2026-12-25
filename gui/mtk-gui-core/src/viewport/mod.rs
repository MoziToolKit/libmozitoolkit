//! Reusable per-window `wgpu` swapchain, `Depth32Float` buffer, Auto-Depth picker,
//! and `egui-wgpu` overlay shell backed by a shared [`SharedGpuContext`].

mod depth_pick;
pub(crate) mod input;
pub(crate) mod math;
mod shared_gpu;

use std::sync::Arc;

use egui_wgpu::ScreenDescriptor;

use depth_pick::{create_depth_view, DEPTH_FORMAT};
pub use shared_gpu::{
    AssetFileKey, GpuTextureEntry, SharedAssetHub, SharedGpuAtlas, SharedGpuContext,
};

/// Physical pixel sub-rectangle for the central 3D viewport inside the swapchain surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportRectPx {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl ViewportRectPx {
    /// Full-surface viewport rectangle.
    #[inline]
    pub fn full(surface_w: u32, surface_h: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width: surface_w.max(1),
            height: surface_h.max(1),
        }
    }

    /// Converts an `egui` logical viewport rect into clamped physical pixel coordinates.
    /// Falls back to the full surface if `rect` is non-positive or collapses below `4×4` px.
    pub fn from_egui_rect(
        rect: egui::Rect,
        pixels_per_point: f32,
        surface_w: u32,
        surface_h: u32,
    ) -> Self {
        let sw = surface_w.max(1);
        let sh = surface_h.max(1);
        if !rect.is_positive() {
            return Self::full(sw, sh);
        }
        let ppp = pixels_per_point.max(1.0);
        let x0 = (rect.min.x * ppp).round().clamp(0.0, sw as f32) as u32;
        let y0 = (rect.min.y * ppp).round().clamp(0.0, sh as f32) as u32;
        let x1 = (rect.max.x * ppp).round().clamp(0.0, sw as f32) as u32;
        let y1 = (rect.max.y * ppp).round().clamp(0.0, sh as f32) as u32;
        let width = x1.saturating_sub(x0);
        let height = y1.saturating_sub(y0);
        if width < 4 || height < 4 {
            return Self::full(sw, sh);
        }
        Self {
            x: x0,
            y: y0,
            width,
            height,
        }
    }

    #[inline]
    pub fn aspect(self) -> f32 {
        (self.width as f32) / (self.height.max(1) as f32)
    }

    /// Maps framebuffer physical pixel coordinates into viewport-local NDC `[-1..=1]`.
    #[inline]
    pub fn pixel_to_ndc(self, px_x: f32, px_y: f32) -> (f32, f32) {
        let ndc_x = ((px_x - self.x as f32) / (self.width.max(1) as f32)) * 2.0 - 1.0;
        let ndc_y = 1.0 - ((px_y - self.y as f32) / (self.height.max(1) as f32)) * 2.0;
        (ndc_x, ndc_y)
    }

    #[inline]
    pub fn contains_px(self, px_x: f32, px_y: f32) -> bool {
        let x0 = self.x as f32;
        let y0 = self.y as f32;
        px_x >= x0 && px_y >= y0 && px_x < x0 + self.width as f32 && px_y < y0 + self.height as f32
    }
}

/// Per-window swapchain, depth attachment, GPU depth picker, and `egui` renderer
/// sharing one [`SharedGpuContext`] across all windows in the `mtk-gui` process.
pub struct WindowViewport {
    pub(crate) gpu: Arc<SharedGpuContext>,
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) config: wgpu::SurfaceConfiguration,
    pub(crate) depth_view: wgpu::TextureView,
    pub(crate) depth_picker: depth_pick::DepthPicker,
    pub(crate) egui_renderer: egui_wgpu::Renderer,
    pub(crate) last_inv_view_proj: Option<glam::Mat4>,
    pub(crate) last_viewport_px: ViewportRectPx,
    pub(crate) has_rendered_depth: bool,
}

impl WindowViewport {
    #[inline]
    pub fn gpu(&self) -> &Arc<SharedGpuContext> {
        &self.gpu
    }

    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        self.gpu.device()
    }

    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        self.gpu.queue()
    }

    #[inline]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    #[inline]
    pub fn depth_format(&self) -> wgpu::TextureFormat {
        DEPTH_FORMAT
    }

    #[inline]
    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self.depth_view
    }

    #[inline]
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    #[inline]
    pub fn aspect(&self) -> f32 {
        (self.config.width as f32) / (self.config.height.max(1) as f32)
    }

    /// Reconfigures the swapchain and depth attachment for a new physical window size.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(self.gpu.device(), &self.config);
        self.depth_view = create_depth_view(self.gpu.device(), width, height);
        self.depth_picker
            .resize(self.gpu.device(), &self.depth_view);
        self.has_rendered_depth = false;
    }

    /// Acquires the next swapchain surface texture for rendering.
    pub fn acquire_frame(&self) -> Result<wgpu::SurfaceTexture, wgpu::SurfaceError> {
        self.surface.get_current_texture()
    }

    /// Encodes the `egui` overlay pass onto `frame_view`.
    pub fn render_egui_overlay(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame_view: &wgpu::TextureView,
        egui_ctx: &egui::Context,
        full_output: egui::FullOutput,
        pixels_per_point: f32,
    ) {
        let paint_jobs = egui_ctx.tessellate(full_output.shapes, pixels_per_point);
        let screen_desc = ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        for (id, image_delta) in &full_output.textures_delta.set {
            self.egui_renderer.update_texture(
                self.gpu.device(),
                self.gpu.queue(),
                *id,
                image_delta,
            );
        }
        self.egui_renderer.update_buffers(
            self.gpu.device(),
            self.gpu.queue(),
            encoder,
            &paint_jobs,
            &screen_desc,
        );
        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame_view,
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
    }

    /// Records the inverse view-projection matrix and pixel viewport rect of the frame just
    /// submitted so [`pick_world_pos_from_depth`](Self::pick_world_pos_from_depth) can unproject hits.
    #[inline]
    pub fn mark_depth_rendered(&mut self, inv_view_proj: glam::Mat4, viewport_px: ViewportRectPx) {
        self.last_inv_view_proj = Some(inv_view_proj);
        self.last_viewport_px = viewport_px;
        self.has_rendered_depth = true;
    }

    /// Samples the rendered `Depth32Float` buffer around physical cursor `(cursor_x, cursor_y)` on
    /// the GPU via a 1-thread compute pass using Blender's concentric `{0, 2, 4}` logical-pixel
    /// margin search (`ED_view3d_autodist`), reading back 4 bytes and unprojecting the nearest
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
        self.depth_picker.pick_world_pos(
            self.gpu.device(),
            self.gpu.queue(),
            self.config.width,
            self.config.height,
            self.last_viewport_px,
            inv_vp,
            cursor_x,
            cursor_y,
            scale_factor,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_rect_px_maps_sub_rect_and_ndc_under_hidpi() {
        let egui_rect = egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(1060.0, 836.0));
        let vp = ViewportRectPx::from_egui_rect(egui_rect, 2.0, 2720, 1720);
        assert_eq!(vp.x, 0);
        assert_eq!(vp.y, 60);
        assert_eq!(vp.width, 2120);
        assert_eq!(vp.height, 1612);
        assert!((vp.aspect() - (2120.0 / 1612.0)).abs() < 1e-4);

        let (lx, ly) = vp.pixel_to_ndc(0.0, 60.0);
        assert!((lx + 1.0).abs() < 1e-4 && (ly - 1.0).abs() < 1e-4);
        let (cx, cy) = vp.pixel_to_ndc(1060.0, 60.0 + 806.0);
        assert!(cx.abs() < 1e-4 && cy.abs() < 1e-4);
        let (rx, ry) = vp.pixel_to_ndc(2120.0, 60.0 + 1612.0);
        assert!((rx - 1.0).abs() < 1e-4 && (ry + 1.0).abs() < 1e-4);

        assert!(vp.contains_px(100.0, 100.0));
        assert!(!vp.contains_px(100.0, 10.0));
        assert!(!vp.contains_px(2200.0, 200.0));

        // Degenerate or collapsed rect falls back safely to full surface.
        assert_eq!(
            ViewportRectPx::from_egui_rect(egui::Rect::NOTHING, 2.0, 1280, 720),
            ViewportRectPx::full(1280, 720)
        );
    }
}
