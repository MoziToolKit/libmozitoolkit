# mtk-gui-selector

Native 3D Minecraft save region selector UI module hosted inside the unified `mtk-gui` binary (`mtk-gui selector`).

Built on top of `mtk-gui-core` for:
- **Docked resizable & collapsible right sidebar** (`N` hotkey or right-edge top-bar toggle button) that genuinely squeezes both the top header bar and the GPU 3D viewport (`ViewportRectPx` scissor/viewport, camera aspect, OIT, Auto-Depth picking, and gizmo projection).
- **Complete Blender 5.x icon atlas, widget styling & transitions** (`top_bar`, `side_panel`, `status_bar`, `viewport_hud`) replacing Unicode/ASCII glyphs with crisp native Blender icons, panel cards, tonal hover lifts, segmented rows, stacked aligned X/Y/Z coordinate controls, smooth drawer slide, collapsible card transitions, rotated chevrons, Y-Clip slider reveal, and HUD pill fade/color transitions.
- **Typed local IPC, i18n, CJK fonts, and shared `wgpu`/`egui` viewport shell (`ViewportGpu`)**.
