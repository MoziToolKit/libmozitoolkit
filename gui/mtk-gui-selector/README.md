# mtk-gui-selector

Native 3D Minecraft save region selector UI module hosted inside the unified `mtk-gui` binary (`mtk-gui host` and standalone `mtk-gui selector`).

Built on top of `mtk-gui-core` for:
- **Zero-copy shared assets & in-place hot reload**: Shares `SharedSelectorAssets` (models, atlas maps, biome resolvers, colormaps, CTM rules, paintings, banners) and immutable `SharedGpuAtlas` textures across multiple simultaneously open selector windows; hot-reloads changed `.mtkcache` bundles on a background thread without closing the window or resetting the camera.
- **Recovery snapshots**: Emits throttled `SelectorRecoverySnapshot` payloads (dimension, selection box, target binding, meshing options, anchor state, camera pose, Y-clip) so an unexpected hard crash can replay exact working state on respawn.
- **Docked resizable & collapsible right sidebar** (`N` hotkey or right-edge top-bar toggle button) that genuinely squeezes both the top header bar and the GPU 3D viewport (`ViewportRectPx` scissor/viewport, camera aspect, OIT, Auto-Depth picking, and gizmo projection).
- **Complete Blender 5.x icon atlas, widget styling & transitions** (`top_bar`, `side_panel`, `status_bar`, `viewport_hud`).
