//! Reusable `wgpu` surface, `Depth32Float` buffer, Auto-Depth picker, and `egui-wgpu` overlay shell.

mod depth_pick;
pub(crate) mod input;
pub(crate) mod math;

use std::sync::Arc;

use egui_wgpu::ScreenDescriptor;
use winit::window::Window;

use depth_pick::{create_depth_view, DepthPicker, DEPTH_FORMAT};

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

/// Owns the core `wgpu` swapchain, depth attachment, GPU depth picker, and `egui` renderer
/// shared across every `mtk-gui` 3D viewer tool.
pub struct ViewportGpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth_view: wgpu::TextureView,
    depth_picker: DepthPicker,
    egui_renderer: egui_wgpu::Renderer,
    last_inv_view_proj: Option<glam::Mat4>,
    last_viewport_px: ViewportRectPx,
    has_rendered_depth: bool,
}

impl ViewportGpu {
    /// Initializes a `wgpu` surface, high-performance device, depth buffer, depth picker, and
    /// `egui-wgpu` renderer for `window`.
    pub fn new(window: Arc<Window>, device_label: &str) -> Result<Self, String> {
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
            label: Some(device_label),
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
        let depth_picker = DepthPicker::new(&device, &depth_view);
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
            depth_picker,
            egui_renderer,
            last_inv_view_proj: None,
            last_viewport_px: ViewportRectPx::full(width, height),
            has_rendered_depth: false,
        })
    }

    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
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
        self.surface.configure(&self.device, &self.config);
        self.depth_view = create_depth_view(&self.device, width, height);
        self.depth_picker.resize(&self.device, &self.depth_view);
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
            self.egui_renderer
                .update_texture(&self.device, &self.queue, *id, image_delta);
        }
        self.egui_renderer.update_buffers(
            &self.device,
            &self.queue,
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
            &self.device,
            &self.queue,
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
