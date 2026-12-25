//! Reusable Blender-theme-synchronized `egui` panels, buttons, and numeric controls.

use std::ops::RangeInclusive;

use egui::{Color32, RichText, Ui};

use crate::theme::{rgba_to_color32, rgba_to_opaque_color32, ThemePalette};

/// Standard top toolbar frame synced to the Blender theme topbar background.
#[inline]
pub fn top_bar_frame(ctx: &egui::Context, theme: &ThemePalette) -> egui::Frame {
    egui::Frame::side_top_panel(&ctx.style()).fill(rgba_to_opaque_color32(theme.topbar_bg()))
}

/// Standard bottom status bar frame synced to the Blender theme statusbar background.
#[inline]
pub fn status_bar_frame(ctx: &egui::Context, theme: &ThemePalette) -> egui::Frame {
    egui::Frame::side_top_panel(&ctx.style()).fill(rgba_to_opaque_color32(theme.statusbar_bg()))
}

/// Standard side inspector panel frame synced to the Blender theme panel background.
#[inline]
pub fn side_panel_frame(ctx: &egui::Context, theme: &ThemePalette) -> egui::Frame {
    egui::Frame::side_top_panel(&ctx.style()).fill(rgba_to_opaque_color32(theme.panel_bg))
}

/// Primary action button styled with the active Blender theme accent color.
#[inline]
pub fn accent_button(label: impl Into<String>, theme: &ThemePalette) -> egui::Button<'static> {
    let accent = rgba_to_opaque_color32(theme.accent);
    let fg = rgba_to_opaque_color32(theme.text_active);
    egui::Button::new(RichText::new(label.into()).strong().color(fg)).fill(accent)
}

/// Compact high-visibility warning/error pill button styled with the Blender theme error color.
#[inline]
pub fn danger_pill_button(label: impl Into<String>, theme: &ThemePalette) -> egui::Button<'static> {
    let error_col = rgba_to_opaque_color32(theme.error);
    egui::Button::new(
        RichText::new(label.into())
            .small()
            .strong()
            .color(Color32::WHITE),
    )
    .fill(error_col)
}

/// Blender X/Y/Z axis-colored integer coordinate drag row.
/// Returns `true` when any drag ends or loses focus (suitable for committing undo history).
pub fn xyz_drag_i32(
    ui: &mut Ui,
    coords: &mut [i32; 3],
    theme: &ThemePalette,
    y_range: RangeInclusive<i32>,
) -> bool {
    let mut committed = false;
    let labels = [
        ("X", rgba_to_color32(theme.axis_x), -30_000_000..=30_000_000),
        ("Y", rgba_to_color32(theme.axis_y), y_range),
        ("Z", rgba_to_color32(theme.axis_z), -30_000_000..=30_000_000),
    ];
    ui.horizontal(|ui| {
        for (i, (label, col, range)) in labels.into_iter().enumerate() {
            ui.label(RichText::new(label).strong().color(col));
            let resp = ui.add(egui::DragValue::new(&mut coords[i]).range(range).speed(0.5));
            if resp.drag_stopped() || resp.lost_focus() {
                committed = true;
            }
        }
    });
    committed
}

/// Blender X/Y/Z axis-colored floating-point coordinate drag row.
/// Returns `true` when any coordinate changes by more than `1e-5`.
pub fn xyz_drag_f32(
    ui: &mut Ui,
    coords: &mut [f32; 3],
    theme: &ThemePalette,
    y_range: RangeInclusive<f32>,
) -> bool {
    let before = *coords;
    let labels = [
        (
            "X",
            rgba_to_color32(theme.axis_x),
            -30_000_000.0..=30_000_000.0,
        ),
        ("Y", rgba_to_color32(theme.axis_y), y_range),
        (
            "Z",
            rgba_to_color32(theme.axis_z),
            -30_000_000.0..=30_000_000.0,
        ),
    ];
    ui.horizontal(|ui| {
        for (i, (label, col, range)) in labels.into_iter().enumerate() {
            ui.label(RichText::new(label).strong().color(col));
            ui.add(
                egui::DragValue::new(&mut coords[i])
                    .range(range)
                    .speed(0.5)
                    .fixed_decimals(2),
            );
        }
    });
    (coords[0] - before[0]).abs() > 1e-5
        || (coords[1] - before[1]).abs() > 1e-5
        || (coords[2] - before[2]).abs() > 1e-5
}

/// Formats an unsigned integer with comma thousands separators.
pub fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
