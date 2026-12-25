//! Blender theme palette extraction contract, `egui::Visuals` mapping, and `wgpu` clear color.

use egui::{Color32, CornerRadius, Stroke, Style, Visuals};
use serde::{Deserialize, Serialize};

/// Theme colors extracted from Blender `preferences.themes[0]` (sRGB `[0.0..=1.0]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub viewport_bg_high: [f32; 4],
    pub viewport_bg_low: [f32; 4],
    pub grid: [f32; 4],
    pub selection_outline: [f32; 4],
    pub selection_active: [f32; 4],
    pub axis_x: [f32; 4],
    pub axis_y: [f32; 4],
    pub axis_z: [f32; 4],
    pub panel_bg: [f32; 4],
    pub panel_header: [f32; 4],
    pub topbar_bg: Option<[f32; 4]>,
    pub statusbar_bg: Option<[f32; 4]>,
    pub window_bg: Option<[f32; 4]>,
    pub input_bg: Option<[f32; 4]>,
    pub panel_outline: Option<[f32; 4]>,
    pub widget_bg: [f32; 4],
    pub widget_bg_active: [f32; 4],
    pub widget_outline: [f32; 4],
    pub text: [f32; 4],
    pub text_active: [f32; 4],
    pub accent: [f32; 4],
    pub error: [f32; 4],
    pub warning: [f32; 4],
}

impl Default for ThemePalette {
    /// Built-in Blender Dark fallback palette for standalone CLI launches.
    fn default() -> Self {
        Self {
            is_dark: true,
            viewport_bg_high: [0.239, 0.239, 0.239, 1.0],
            viewport_bg_low: [0.157, 0.157, 0.157, 1.0],
            grid: [0.329, 0.329, 0.329, 0.50],
            selection_outline: [0.929, 0.341, 0.0, 1.0],
            selection_active: [1.0, 0.627, 0.157, 1.0],
            axis_x: [0.96, 0.21, 0.32, 1.0],
            axis_y: [0.44, 0.78, 0.18, 1.0],
            axis_z: [0.18, 0.52, 0.96, 1.0],
            panel_bg: [0.188, 0.188, 0.188, 0.94],
            panel_header: [0.157, 0.157, 0.157, 0.96],
            topbar_bg: None,
            statusbar_bg: None,
            window_bg: None,
            input_bg: None,
            panel_outline: None,
            widget_bg: [0.329, 0.329, 0.329, 1.0],
            widget_bg_active: [0.278, 0.447, 0.702, 1.0],
            widget_outline: [0.239, 0.239, 0.239, 1.0],
            text: [0.902, 0.902, 0.902, 1.0],
            text_active: [1.0, 1.0, 1.0, 1.0],
            accent: [0.278, 0.447, 0.702, 1.0],
            error: [0.85, 0.18, 0.22, 1.0],
            warning: [0.90, 0.60, 0.12, 1.0],
        }
    }
}

impl ThemePalette {
    #[inline]
    pub fn topbar_bg(&self) -> [f32; 4] {
        self.topbar_bg.unwrap_or(self.panel_header)
    }

    #[inline]
    pub fn statusbar_bg(&self) -> [f32; 4] {
        self.statusbar_bg.unwrap_or(self.panel_header)
    }

    #[inline]
    pub fn window_bg(&self) -> [f32; 4] {
        self.window_bg.unwrap_or(self.panel_bg)
    }

    #[inline]
    pub fn input_bg(&self) -> [f32; 4] {
        self.input_bg.unwrap_or(self.panel_header)
    }

    #[inline]
    pub fn panel_outline(&self) -> [f32; 4] {
        self.panel_outline.unwrap_or(self.widget_outline)
    }
}

/// Converts normalized sRGB `[r, g, b, a]` into `egui::Color32`.
#[inline]
pub fn rgba_to_color32(c: [f32; 4]) -> Color32 {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(c[3]))
}

/// Converts normalized sRGB `[r, g, b, _]` into an opaque `egui::Color32` (`a = 255`).
#[inline]
pub fn rgba_to_opaque_color32(c: [f32; 4]) -> Color32 {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(to_u8(c[0]), to_u8(c[1]), to_u8(c[2]))
}

/// Converts the active viewport background color into a linear `wgpu::Color` for swapchain clears.
#[inline]
pub fn viewport_clear_color(palette: &ThemePalette) -> wgpu::Color {
    let bg = palette.viewport_bg_low;
    let to_lin = |c: f32| (c.clamp(0.0, 1.0) as f64).powf(2.2);
    wgpu::Color {
        r: to_lin(bg[0]),
        g: to_lin(bg[1]),
        b: to_lin(bg[2]),
        a: 1.0,
    }
}

/// Builds an `egui::Visuals` matching the active Blender theme palette.
pub fn build_egui_visuals(palette: &ThemePalette) -> Visuals {
    let mut visuals = if palette.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    let panel_bg = rgba_to_opaque_color32(palette.panel_bg);
    let header_bg = rgba_to_opaque_color32(palette.panel_header);
    let window_bg = rgba_to_opaque_color32(palette.window_bg());
    let input_bg = rgba_to_opaque_color32(palette.input_bg());
    let panel_outline = rgba_to_color32(palette.panel_outline());
    let widget_bg = rgba_to_opaque_color32(palette.widget_bg);
    let widget_active = rgba_to_opaque_color32(palette.widget_bg_active);
    let widget_outline = rgba_to_color32(palette.widget_outline);
    let text = rgba_to_opaque_color32(palette.text);
    let text_active = rgba_to_opaque_color32(palette.text_active);
    let accent = rgba_to_opaque_color32(palette.accent);
    let error = rgba_to_opaque_color32(palette.error);
    let warning = rgba_to_opaque_color32(palette.warning);

    visuals.window_fill = window_bg;
    visuals.panel_fill = panel_bg;
    visuals.extreme_bg_color = input_bg;
    visuals.faint_bg_color = header_bg;
    visuals.override_text_color = Some(text);
    visuals.error_fg_color = error;
    visuals.warn_fg_color = warning;
    visuals.selection.bg_fill = accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, text_active);

    let cr = CornerRadius::same(4);
    visuals.window_corner_radius = CornerRadius::same(6);
    visuals.window_stroke = Stroke::new(1.0_f32, panel_outline);

    visuals.widgets.noninteractive.bg_fill = header_bg;
    visuals.widgets.noninteractive.weak_bg_fill = header_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, panel_outline);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
    visuals.widgets.noninteractive.corner_radius = cr;

    visuals.widgets.inactive.bg_fill = widget_bg;
    visuals.widgets.inactive.weak_bg_fill = widget_bg;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, widget_outline);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
    visuals.widgets.inactive.corner_radius = cr;

    visuals.widgets.hovered.bg_fill = widget_active;
    visuals.widgets.hovered.weak_bg_fill = widget_active;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, text_active);
    visuals.widgets.hovered.corner_radius = cr;

    visuals.widgets.active.bg_fill = accent;
    visuals.widgets.active.weak_bg_fill = accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, text_active);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, text_active);
    visuals.widgets.active.corner_radius = cr;

    visuals.widgets.open.bg_fill = widget_active;
    visuals.widgets.open.weak_bg_fill = widget_active;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, text_active);
    visuals.widgets.open.corner_radius = cr;

    visuals
}

/// Applies the Blender theme palette and spacing to an `egui::Context`.
pub fn apply_theme(ctx: &egui::Context, palette: &ThemePalette, ui_scale: f32) {
    let mut style = Style {
        visuals: build_egui_visuals(palette),
        ..Style::default()
    };
    style.spacing.item_spacing = egui::vec2(6.0, 5.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    ctx.set_style(style);
    if ui_scale.is_finite() && ui_scale > 0.25 {
        ctx.set_zoom_factor(ui_scale.clamp(0.5, 3.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_dark_and_light_blender_palettes() {
        let dark = ThemePalette::default();
        let v_dark = build_egui_visuals(&dark);
        assert!(v_dark.dark_mode);
        assert_eq!(v_dark.error_fg_color, rgba_to_opaque_color32(dark.error));

        let light = ThemePalette {
            is_dark: false,
            panel_bg: [0.92, 0.92, 0.92, 0.95],
            window_bg: Some([0.96, 0.96, 0.96, 1.0]),
            input_bg: Some([0.85, 0.85, 0.85, 1.0]),
            ..ThemePalette::default()
        };
        let v_light = build_egui_visuals(&light);
        assert!(!v_light.dark_mode);
        assert_eq!(v_light.panel_fill, rgba_to_opaque_color32(light.panel_bg));
        assert_eq!(
            v_light.window_fill,
            rgba_to_opaque_color32(light.window_bg())
        );
        assert_eq!(
            v_light.extreme_bg_color,
            rgba_to_opaque_color32(light.input_bg())
        );
    }
}
