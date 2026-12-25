# mtk-gui-core

Shared native GUI foundation for MoziToolKit sidecar tools (`mtk-gui`).

- **Multi-window host runtime (`host`)**: `run_host_daemon`, `run_standalone_window`, `GuiToolWindow`, `ToolFactory`, and `WindowOutbox` provide single-process multi-window hosting, deduplicated foreground activation (`bring_window_to_front`), per-window `catch_unwind` fault isolation (`panic = "unwind"`), throttled recovery snapshots, and automatic exit when the last window closes or host IPC disconnects.
- **Shared GPU & asset hub (`viewport`)**: `SharedGpuContext` (single `wgpu::Instance`/`Device`/`Queue` with non-panicking uncaptured error handler), per-window `WindowViewport` (`Surface`, `Depth32Float`, concentric Auto-Depth compute picker, `ViewportRectPx` sub-rect projection/NDC mapping, `egui-wgpu` overlay renderer), and weak-referenced `SharedAssetHub` / `SharedGpuAtlas` keyed by `(canonical_path, len, mtime_ns)`.
- **Blender theme sync**: `ThemePalette`, `apply_theme`, `rgba_to_opaque_color32`, `viewport_clear_color`.
- **Blender icon atlas**: Complete set of 790 Blender 5.x vector UI icons rasterized into a single 8-bit grayscale coverage atlas (`assets/blender_icons_atlas.png`, regenerated via `tools/build_blender_icons.py`), exposed as `BlenderIcon` and `blender_icon_image`. License attribution lives in `assets/BLENDER_ICONS_LICENSE.txt`.
- **Reusable transitions & animations**: `anim` provides interruptible frame-rate-independent tweens (`Easing`, `animate_bool`, `animate_color32`, `scale_alpha`), smooth height/opacity collapsibles (`animated_collapse`), and the width-preserving sliding docked sidebar (`blender_side_drawer`).
- **Reusable Blender-styled widgets**: `top_bar_frame`, `status_bar_frame`, `blender_panel`, `blender_box`, `blender_property_row`, `blender_checkbox`, `blender_icon_button`, `blender_combo`, `blender_num_slider_i32`, `header_icon_toggle`, `danger_pill_button`, `SegmentPos`, stacked aligned `xyz_drag_i32`/`xyz_drag_f32`, and `format_thousands`.
- **i18n & CJK fonts**: `Translations` (external JSON pack loader) and `install_cjk_fallback_font`.
- **App & window icons**: `install_macos_dock_icon` (Apple HIG squircle) and `apply_window_icon` (Windows taskbar/window + Linux `_NET_WM_ICON`).
