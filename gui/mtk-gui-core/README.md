# mtk-gui-core

Shared native GUI foundation for MoziToolKit sidecar tools (`mtk-gui`).

- **Blender theme sync**: `ThemePalette` (matching Blender 5.x `userdef_default_theme.c` with `region_bg`, `panel_sub_bg`, `menu_bg`, `widget_emboss`, `editor_border`), tonal hover lift (`interface_widgets.cc`), `apply_theme`, `rgba_to_opaque_color32`, `viewport_clear_color`.
- **Blender icon atlas**: Complete set of 790 Blender 5.x vector UI icons rasterized into a single 8-bit grayscale coverage atlas (`assets/blender_icons_atlas.png`, regenerated via `tools/build_blender_icons.py`), exposed as `BlenderIcon` and `blender_icon_image` (internal `paint_blender_icon` helper powers custom widgets). License attribution lives in `assets/BLENDER_ICONS_LICENSE.txt`.
- **Reusable transitions & animations**: `anim` provides interruptible frame-rate-independent tweens (`Easing`, `animate_bool`, `animate_color32`, `scale_alpha`), smooth height/opacity collapsibles (`animated_collapse`), and the width-preserving sliding docked sidebar (`blender_side_drawer`). Micro-transitions power panel chevrons, checkboxes, buttons, dropdown arrows, slider jumps, hover lifts, inline control reveals, and viewport HUD pills.
- **Reusable Blender-styled widgets**: `top_bar_frame`, `status_bar_frame`, `blender_panel`, `blender_box`, `blender_property_row`, `blender_checkbox`, `blender_icon_button`, `blender_combo`, `blender_num_slider_i32`, `header_icon_toggle`, `danger_pill_button`, `SegmentPos`, stacked aligned `xyz_drag_i32`/`xyz_drag_f32`, and `format_thousands`.
- **i18n & CJK fonts**: `Translations` (external JSON pack loader) and `install_cjk_fallback_font` (system CJK font discovery without bundling megabytes of TTFs).
- **App & window icons**: `install_macos_dock_icon` (Apple HIG squircle) and `apply_window_icon` (Windows taskbar/window + Linux `_NET_WM_ICON`).
- **Local IPC**: `LocalIpcBridge<HostMsg, ClientMsg>` wrapping `mtk-ipc` (zero network sockets).
- **Shared viewport GPU shell**: `ViewportGpu` (`wgpu` surface, `Depth32Float`, concentric Auto-Depth compute picker, `ViewportRectPx` sub-rect projection/NDC mapping, `egui-wgpu` overlay renderer), `Ray`/`Frustum`/`ray_intersect_plane`, and Blender-aligned input helpers (`NavDragMode`, `is_point_in_viewport`, `can_begin_lmb_viewport_action`, `normalize_wheel_steps`).
