# mtk-gui-core

Shared native GUI and 3D viewport foundation for MoziToolKit sidecar tools (`mtk-gui`).

Provides:
- **Blender theme sync**: `ThemePalette`, `apply_theme`, `rgba_to_opaque_color32`, `viewport_clear_color`.
- **Reusable widgets**: `top_bar_frame`, `status_bar_frame`, `side_panel_frame`, `accent_button`, `danger_pill_button`, `xyz_drag_i32`, `xyz_drag_f32`, `format_thousands`.
- **Localization & fonts**: host-supplied JSON `Translations` catalog and system CJK fallback font registration.
- **Native app/window icons**: embedded macOS HIG squircle Dock icon and Windows/Linux window/taskbar icons.
- **Zero-network local IPC**: generic typed `LocalIpcBridge<HostMsg, GuiMsg>` over `mtk-ipc`.
- **Reusable 3D viewport shell**: `ViewportGpu` (`wgpu` swapchain, `Depth32Float`, GPU Auto-Depth picker, `egui-wgpu` overlay), `Ray`, `Frustum`, `ray_intersect_plane`, and Blender-aligned navigation input helpers (`NavDragMode`, `is_point_in_viewport`, `can_begin_lmb_viewport_action`, `normalize_wheel_steps`).
