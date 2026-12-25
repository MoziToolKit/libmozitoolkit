// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! Shared native GUI foundation for MoziToolKit sidecar tools (`mtk-gui`).

mod anim;
mod blender_icons;
mod fonts;
mod host;
mod i18n;
mod icon;
mod theme;
mod viewport;
mod widgets;

pub use anim::{
    animate_bool, animate_color32, animated_collapse, blender_side_drawer, scale_alpha, Easing,
    DURATION_CONTROL, DURATION_PANEL,
};
pub use blender_icons::{blender_icon_image, BlenderIcon};
pub use fonts::install_cjk_fallback_font;
pub use host::{run_host_daemon, run_standalone_window, GuiToolWindow, ToolFactory, WindowOutbox};
pub use i18n::Translations;
pub use theme::{apply_theme, rgba_to_opaque_color32, viewport_clear_color, ThemePalette};
pub use viewport::input::{
    can_begin_lmb_viewport_action, is_point_in_viewport, normalize_wheel_steps, NavDragMode,
};
pub use viewport::math::{ray_intersect_plane, Frustum, Ray};
pub use viewport::{
    AssetFileKey, GpuTextureEntry, SharedAssetHub, SharedGpuAtlas, ViewportRectPx, WindowViewport,
};
pub use widgets::{
    blender_box, blender_checkbox, blender_combo, blender_icon_button, blender_num_slider_i32,
    blender_panel, blender_property_row, danger_pill_button, format_thousands, header_icon_toggle,
    status_bar_frame, top_bar_frame, xyz_drag_f32, xyz_drag_i32, SegmentPos,
};
