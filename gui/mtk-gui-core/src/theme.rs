//! Blender 5.x theme palette extraction contract, `egui::Visuals` mapping, and `wgpu` clear color.
//!
//! Default color values mirror `release/datafiles/userdef/userdef_default_theme.c` (Blender Dark),
//! and hover state brightening mirrors `widget_active_color()` in `interface_widgets.cc`.

use egui::{Color32, CornerRadius, Stroke, Style, TextStyle, Visuals};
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
    /// Sidebar backdrop (`space_properties.back`, `#303030` dark fallback).
    pub region_bg: Option<[f32; 4]>,
    /// Card surface for collapsible panels (`user_interface.panel_back`, `#3D3D3D`).
    pub panel_bg: [f32; 4],
    /// Collapsible panel header strip (`user_interface.panel_header`, `#3D3D3D`).
    pub panel_header: [f32; 4],
    /// Inset sub-panel / box fill (`user_interface.panel_sub_back`).
    pub panel_sub_bg: Option<[f32; 4]>,
    pub topbar_bg: Option<[f32; 4]>,
    pub statusbar_bg: Option<[f32; 4]>,
    /// Popup/dropdown menu background (`wcol_menu_back.inner`, `#181818`).
    pub window_bg: Option<[f32; 4]>,
    /// Closed dropdown button fill (`wcol_menu.inner`, `#282828`).
    pub menu_bg: Option<[f32; 4]>,
    /// Numeric field fill (`wcol_num.inner`, `#545454`).
    pub input_bg: Option<[f32; 4]>,
    pub panel_outline: Option<[f32; 4]>,
    /// Subtle bottom highlight/shadow emboss (`user_interface.widget_emboss`).
    pub widget_emboss: Option<[f32; 4]>,
    /// Hairline region divider (`user_interface.editor_border`, `#161616`).
    pub editor_border: Option<[f32; 4]>,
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
    /// Built-in Blender 5.x Dark fallback palette matching `userdef_default_theme.c`.
    fn default() -> Self {
        Self {
            is_dark: true,
            viewport_bg_high: [0.239, 0.239, 0.239, 1.0],
            viewport_bg_low: [0.188, 0.188, 0.188, 1.0],
            grid: [0.329, 0.329, 0.329, 0.50],
            selection_outline: [0.929, 0.341, 0.0, 1.0],
            selection_active: [1.0, 0.627, 0.157, 1.0],
            axis_x: [1.0, 0.20, 0.322, 1.0],
            axis_y: [0.545, 0.863, 0.0, 1.0],
            axis_z: [0.157, 0.565, 1.0, 1.0],
            region_bg: Some([0.188, 0.188, 0.188, 1.0]),
            panel_bg: [0.239, 0.239, 0.239, 1.0],
            panel_header: [0.239, 0.239, 0.239, 1.0],
            panel_sub_bg: Some([0.208, 0.208, 0.208, 1.0]),
            topbar_bg: Some([0.188, 0.188, 0.188, 1.0]),
            statusbar_bg: Some([0.114, 0.114, 0.114, 1.0]),
            window_bg: Some([0.094, 0.094, 0.094, 1.0]),
            menu_bg: Some([0.157, 0.157, 0.157, 1.0]),
            input_bg: Some([0.329, 0.329, 0.329, 1.0]),
            panel_outline: Some([0.290, 0.290, 0.290, 1.0]),
            widget_emboss: Some([0.0, 0.0, 0.0, 0.15]),
            editor_border: Some([0.086, 0.086, 0.086, 1.0]),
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
    pub fn region_bg(&self) -> [f32; 4] {
        self.region_bg.unwrap_or(self.panel_header)
    }

    #[inline]
    pub fn panel_sub_bg(&self) -> [f32; 4] {
        self.panel_sub_bg.unwrap_or_else(|| {
            let p = self.panel_bg;
            if self.is_dark {
                [p[0] * 0.87, p[1] * 0.87, p[2] * 0.87, 1.0]
            } else {
                [p[0] * 0.94, p[1] * 0.94, p[2] * 0.94, 1.0]
            }
        })
    }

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
    pub fn menu_bg(&self) -> [f32; 4] {
        self.menu_bg.unwrap_or_else(|| {
            let r = self.region_bg();
            if self.is_dark {
                [r[0] * 0.84, r[1] * 0.84, r[2] * 0.84, 1.0]
            } else {
                [
                    (r[0] * 1.04).min(1.0),
                    (r[1] * 1.04).min(1.0),
                    (r[2] * 1.04).min(1.0),
                    1.0,
                ]
            }
        })
    }

    #[inline]
    pub fn input_bg(&self) -> [f32; 4] {
        self.input_bg.unwrap_or(self.widget_bg)
    }

    #[inline]
    pub fn panel_outline(&self) -> [f32; 4] {
        self.panel_outline.unwrap_or(self.widget_outline)
    }

    #[inline]
    pub fn widget_emboss(&self) -> [f32; 4] {
        self.widget_emboss.unwrap_or([0.0, 0.0, 0.0, 0.15])
    }

    #[inline]
    pub fn editor_border(&self) -> [f32; 4] {
        self.editor_border.unwrap_or(self.widget_outline)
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

/// Computes Blender's tonal hover lift (`widget_active_color()` in `interface_widgets.cc:3060`):
/// subtle luminance shift instead of accent-blue fill.
#[inline]
pub fn blender_hover_color(base: Color32, is_dark: bool) -> Color32 {
    let factor = if is_dark { 1.18 } else { 0.92 };
    let lift = |c: u8| -> u8 {
        if is_dark {
            ((c as f32 * factor) + 6.0).clamp(0.0, 255.0).round() as u8
        } else {
            (c as f32 * factor).clamp(0.0, 255.0).round() as u8
        }
    };
    Color32::from_rgba_unmultiplied(lift(base.r()), lift(base.g()), lift(base.b()), base.a())
}

/// Returns a muted secondary label color harmonized with `palette.text`.
#[inline]
pub fn muted_text_color(palette: &ThemePalette) -> Color32 {
    let t = rgba_to_opaque_color32(palette.text);
    let bg = rgba_to_opaque_color32(palette.panel_bg);
    let mix = |a: u8, b: u8| ((a as f32) * 0.72 + (b as f32) * 0.28).round() as u8;
    Color32::from_rgb(mix(t.r(), bg.r()), mix(t.g(), bg.g()), mix(t.b(), bg.b()))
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

/// Builds an `egui::Visuals` matching Blender 5.x's tonal widget & panel styling.
pub fn build_egui_visuals(palette: &ThemePalette) -> Visuals {
    let mut visuals = if palette.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    let region_bg = rgba_to_opaque_color32(palette.region_bg());
    let panel_bg = rgba_to_opaque_color32(palette.panel_bg);
    let window_bg = rgba_to_opaque_color32(palette.window_bg());
    let menu_bg = rgba_to_opaque_color32(palette.menu_bg());
    let input_bg = rgba_to_opaque_color32(palette.input_bg());
    let panel_outline = rgba_to_color32(palette.panel_outline());
    let widget_bg = rgba_to_opaque_color32(palette.widget_bg);
    let widget_outline = rgba_to_color32(palette.widget_outline);
    let hover_bg = blender_hover_color(widget_bg, palette.is_dark);
    let hover_outline = blender_hover_color(widget_outline, palette.is_dark);
    let text = rgba_to_opaque_color32(palette.text);
    let text_active = rgba_to_opaque_color32(palette.text_active);
    let accent = rgba_to_opaque_color32(palette.accent);
    let error = rgba_to_opaque_color32(palette.error);
    let warning = rgba_to_opaque_color32(palette.warning);

    visuals.window_fill = window_bg;
    visuals.panel_fill = region_bg;
    visuals.extreme_bg_color = input_bg;
    visuals.faint_bg_color = panel_bg;
    visuals.override_text_color = Some(text);
    visuals.error_fg_color = error;
    visuals.warn_fg_color = warning;
    visuals.selection.bg_fill = accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, text_active);

    let cr = CornerRadius::same(4);
    visuals.window_corner_radius = cr;
    visuals.menu_corner_radius = cr;
    visuals.window_stroke = Stroke::new(1.0_f32, panel_outline);
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 3],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(if palette.is_dark { 85 } else { 42 }),
    };

    visuals.widgets.noninteractive.bg_fill = menu_bg;
    visuals.widgets.noninteractive.weak_bg_fill = panel_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, panel_outline);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
    visuals.widgets.noninteractive.corner_radius = cr;
    visuals.widgets.noninteractive.expansion = 0.0;

    visuals.widgets.inactive.bg_fill = widget_bg;
    visuals.widgets.inactive.weak_bg_fill = widget_bg;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, widget_outline);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
    visuals.widgets.inactive.corner_radius = cr;
    visuals.widgets.inactive.expansion = 0.0;

    // Blender tonal hover: subtle brighten, zero expansion, no accent-blue flash.
    visuals.widgets.hovered.bg_fill = hover_bg;
    visuals.widgets.hovered.weak_bg_fill = hover_bg;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, hover_outline);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, text_active);
    visuals.widgets.hovered.corner_radius = cr;
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = accent;
    visuals.widgets.active.weak_bg_fill = accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, widget_outline);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, text_active);
    visuals.widgets.active.corner_radius = cr;
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = hover_bg;
    visuals.widgets.open.weak_bg_fill = hover_bg;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, text_active);
    visuals.widgets.open.corner_radius = cr;
    visuals.widgets.open.expansion = 0.0;

    visuals
}

/// Applies the Blender 5.x theme palette, typography scale, and compact spacing to an `egui::Context`.
pub fn apply_theme(ctx: &egui::Context, palette: &ThemePalette, ui_scale: f32) {
    let mut style = Style {
        visuals: build_egui_visuals(palette),
        ..Style::default()
    };
    style.text_styles = [
        (TextStyle::Small, egui::FontId::proportional(10.5)),
        (TextStyle::Body, egui::FontId::proportional(11.5)),
        (TextStyle::Button, egui::FontId::proportional(11.5)),
        (TextStyle::Monospace, egui::FontId::monospace(11.0)),
        (TextStyle::Heading, egui::FontId::proportional(12.5)),
    ]
    .into();
    style.spacing.interact_size = egui::vec2(36.0, 20.0);
    style.spacing.item_spacing = egui::vec2(4.0, 3.0);
    style.spacing.button_padding = egui::vec2(6.0, 2.0);
    style.spacing.combo_height = 220.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    ctx.set_style(style);
    if ui_scale.is_finite() && ui_scale > 0.25 {
        ctx.set_zoom_factor(ui_scale.clamp(0.5, 3.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_dark_and_light_blender_palettes_with_tonal_hover() {
        let dark = ThemePalette::default();
        let v_dark = build_egui_visuals(&dark);
        assert!(v_dark.dark_mode);
        assert_eq!(v_dark.error_fg_color, rgba_to_opaque_color32(dark.error));
        // Hover must be a tonal lift, NOT accent blue.
        assert_ne!(
            v_dark.widgets.hovered.bg_fill,
            rgba_to_opaque_color32(dark.accent)
        );
        assert!(v_dark.widgets.hovered.bg_fill.r() > v_dark.widgets.inactive.bg_fill.r());
        assert_eq!(v_dark.widgets.hovered.expansion, 0.0);

        let light = ThemePalette {
            is_dark: false,
            region_bg: Some([0.82, 0.82, 0.82, 1.0]),
            panel_bg: [0.92, 0.92, 0.92, 1.0],
            window_bg: Some([0.96, 0.96, 0.96, 1.0]),
            menu_bg: Some([0.88, 0.88, 0.88, 1.0]),
            input_bg: Some([0.85, 0.85, 0.85, 1.0]),
            ..ThemePalette::default()
        };
        let v_light = build_egui_visuals(&light);
        assert!(!v_light.dark_mode);
        assert_eq!(
            v_light.panel_fill,
            rgba_to_opaque_color32(light.region_bg())
        );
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
