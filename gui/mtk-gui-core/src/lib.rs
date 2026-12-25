// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! Shared native GUI foundation for MoziToolKit sidecar tools (`mtk-gui`).

mod fonts;
mod i18n;
mod icon;
mod ipc;
mod theme;
mod viewport;
mod widgets;

pub use fonts::install_cjk_fallback_font;
pub use i18n::Translations;
pub use icon::{apply_window_icon, install_macos_dock_icon};
pub use ipc::LocalIpcBridge;
pub use theme::{apply_theme, rgba_to_opaque_color32, viewport_clear_color, ThemePalette};
pub use viewport::input::{
    can_begin_lmb_viewport_action, is_point_in_viewport, normalize_wheel_steps, NavDragMode,
};
pub use viewport::math::{ray_intersect_plane, Frustum, Ray};
pub use viewport::ViewportGpu;
pub use widgets::{
    accent_button, danger_pill_button, format_thousands, side_panel_frame, status_bar_frame,
    top_bar_frame, xyz_drag_f32, xyz_drag_i32,
};
