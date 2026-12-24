// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! `mtk-selector` standalone native 3D Minecraft save region selector.

mod camera;
mod chunk_stream;
mod icon;
mod lod_mesher;
mod protocol;
mod render;
mod state;
mod ui;

use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use clap::Parser;
use glam::{Vec2, Vec3};
use mtk_save::{load_yefira_selection, normalize_dimension, resolve_world_directory, SaveLoader};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

use camera::{OrbitAnchor, SelectorCamera, WHEEL_ZOOM_FACTOR};
use chunk_stream::{
    ChunkStreamer, PreviewRemeshFlags, SelectorAssets, StreamViewParams, StreamedTilePayload,
    StreamerAssets, DETAIL_RADIUS_CHUNKS, TILE_BLOCKS,
};
use protocol::{HostMessage, IpcBridge, SelectionBox, SelectorMessage, SessionConfig};
use render::SelectorRenderer;
use state::gizmo::{
    begin_anchor_drag, begin_drag, pick_anchor_handle_with_dist, pick_gizmo_handle_with_dist,
    ray_intersect_plane, update_anchor_drag, update_drag, AnchorHandle, GizmoHandle,
};
use state::{BoxCreateDrag, SelectorState, ViewMode};
use ui::UiAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavDragMode {
    None,
    Orbit,
    Pan,
    Zoom,
    Fly,
}

#[derive(Parser, Debug)]
#[command(
    name = "mtk-selector",
    about = "Native 3D Minecraft save region selector"
)]
struct CliArgs {
    /// Read SessionConfig JSON payload from stdin.
    #[arg(long)]
    session_stdin: bool,
    /// Read SessionConfig JSON payload from a file path.
    #[arg(long)]
    session_file: Option<PathBuf>,
    /// Standalone mode: Minecraft world directory or level.dat path.
    #[arg(long)]
    world: Option<PathBuf>,
    /// Standalone mode: precompiled `.mtkcache` path.
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Optional local player-skin cache directory (hits only; zero outbound network).
    #[arg(long)]
    skin_cache: Option<PathBuf>,
    /// Standalone mode: initial dimension (`overworld`, `the_nether`, `the_end`).
    #[arg(long)]
    dimension: Option<String>,
    /// Optional host OS local IPC endpoint URL (`ipc://...`).
    #[arg(long)]
    ipc: Option<String>,
    /// Optional external JSON translation file (`{ "key": "translated text" }`).
    #[arg(long)]
    translation_file: Option<PathBuf>,
    /// Enable animated water/lava/fire textures in Near view (default: off for maximum throughput).
    #[arg(long)]
    animated_textures: bool,
}

fn load_session_config(args: CliArgs) -> Result<SessionConfig, String> {
    let mut cfg = if args.session_stdin {
        let mut raw = String::new();
        std::io::stdin()
            .read_to_string(&mut raw)
            .map_err(|e| format!("Failed reading session JSON from stdin: {e}"))?;
        serde_json::from_str::<SessionConfig>(&raw)
            .map_err(|e| format!("Invalid session JSON on stdin: {e}"))?
    } else if let Some(path) = args.session_file {
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("Failed reading session file {}: {e}", path.display()))?;
        serde_json::from_str::<SessionConfig>(&raw)
            .map_err(|e| format!("Invalid session JSON in {}: {e}", path.display()))?
    } else {
        SessionConfig::default()
    };

    if let Some(world) = args.world {
        cfg.world_dir = world;
    }
    if let Some(cache) = args.cache {
        cfg.cache_path = Some(cache);
    }
    if let Some(skin_cache) = args.skin_cache {
        cfg.skin_cache_dir = Some(skin_cache);
    }
    if let Some(dim) = args.dimension {
        cfg.dimension = Some(dim);
    }
    if let Some(ipc) = args.ipc {
        cfg.ipc_url = Some(ipc);
    }
    if let Some(tr_file) = args.translation_file {
        cfg.translation_file = Some(tr_file);
    }
    if args.animated_textures {
        cfg.meshing_options.enable_animated_textures = true;
    }
    cfg.meshing_options = cfg.meshing_options.normalized();

    if cfg.world_dir.as_os_str().is_empty() {
        return Err("Missing world directory (--world or --session-stdin / --session-file)".into());
    }
    if let Some(resolved) = resolve_world_directory(&cfg.world_dir) {
        cfg.world_dir = resolved;
    }
    Ok(cfg)
}

struct SelectorApp {
    state: SelectorState,
    camera: SelectorCamera,
    assets: Option<SelectorAssets>,
    streamer: ChunkStreamer,
    ipc: Option<IpcBridge>,
    window: Option<Arc<Window>>,
    renderer: Option<SelectorRenderer>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    /// Exact central 3D viewport rect in `egui` points (excluding top bar, status bar, and side panel).
    viewport_rect: egui::Rect,
    modifiers: ModifiersState,
    pressed_keys: HashSet<KeyCode>,
    cursor_pos: (f32, f32),
    last_cursor_pos: Option<(f32, f32)>,
    nav_drag: NavDragMode,
    /// Active Auto-Depth orbit anchor locked to the surface point under the cursor at MMB press.
    orbit_anchor: Option<OrbitAnchor>,
    /// Surface pivot picked on MMB press in Top-Down Ortho, promoted to `orbit_anchor` on first drag.
    pending_ortho_orbit_pivot: Option<Vec3>,
    /// Cursor NDC recorded at `Ctrl+MMB` zoom start (Blender `Zoom to Mouse Position`).
    zoom_drag_ndc: (f32, f32),
    /// Blender `ED_view3d_autodist_last_*` cache for consecutive scroll wheel ticks at one cursor pos.
    last_scroll_depth: Option<((f32, f32), Instant)>,
    start_time: Instant,
    last_frame_time: Instant,
    last_draft_emit: Instant,
    last_preview_flags: PreviewRemeshFlags,
}

impl SelectorApp {
    fn new(config: SessionConfig) -> Result<Self, String> {
        let level_data = SaveLoader::read_level_data(&config.world_dir)
            .map_err(|e| format!("Failed reading level.dat: {e}"))?;
        let dimensions = SaveLoader::discover_dimensions(&config.world_dir);
        let players = SaveLoader::read_player_locations(&config.world_dir);
        let yefira_sel = load_yefira_selection(&config.world_dir);

        let (initial_dim, initial_selection, mut camera) =
            if let Some([x0, y0, z0, x1, y1, z1]) = config.initial_selection {
                let dim = normalize_dimension(config.dimension.as_deref());
                let sel = SelectionBox::from_corners(dim.clone(), [x0, y0, z0], [x1, y1, z1]);
                let mut cam = SelectorCamera::new(sel.center(), 48.0);
                cam.frame_box(&sel);
                (dim, Some(sel), cam)
            } else if let Some(ref yef) = yefira_sel {
                let dim = yef.dimension.clone();
                let sel = SelectionBox::from_corners(dim.clone(), yef.min_coord, yef.max_coord);
                let mut cam = SelectorCamera::new(sel.center(), 48.0);
                cam.frame_box(&sel);
                (dim, Some(sel), cam)
            } else if let Some(player) = players.first() {
                let dim = config
                    .dimension
                    .as_deref()
                    .map(|d| normalize_dimension(Some(d)))
                    .unwrap_or_else(|| player.dimension.clone());
                let px = player.position[0].floor() as i32;
                let py = (player.position[1].floor() as i32).clamp(-64, 300);
                let pz = player.position[2].floor() as i32;
                let sel = SelectionBox::from_corners(
                    dim.clone(),
                    [px - 24, (py - 8).max(-64), pz - 24],
                    [px + 24, (py + 40).min(320), pz + 24],
                );
                let mut cam = SelectorCamera::new(sel.center(), 42.0);
                cam.focus_player(player.position, player.rotation);
                (dim, Some(sel), cam)
            } else {
                let dim = normalize_dimension(config.dimension.as_deref());
                let sp = level_data.spawn;
                let sel = SelectionBox::from_corners(
                    dim.clone(),
                    [sp.x - 24, (sp.y - 8).max(-64), sp.z - 24],
                    [sp.x + 24, (sp.y + 40).min(320), sp.z + 24],
                );
                let mut cam = SelectorCamera::new(sel.center(), 48.0);
                cam.frame_box(&sel);
                (dim, Some(sel), cam)
            };

        let ipc = config
            .ipc_url
            .as_deref()
            .and_then(|url| IpcBridge::connect(url).ok());

        let mut assets = SelectorAssets::load_from_cache(config.cache_path.as_deref());
        let state = SelectorState::new(
            config,
            level_data,
            dimensions,
            players,
            initial_dim,
            initial_selection,
        );
        let initial_preview_flags = PreviewRemeshFlags::from_options(&state.meshing_options);
        let streamer = ChunkStreamer::spawn(
            state.config.world_dir.clone(),
            StreamerAssets {
                model_db: assets.model_db.clone(),
                atlas_map: assets.atlas_map.clone(),
                biome_resolver: assets.biome_resolver.clone(),
                colormaps: assets.colormaps.clone(),
                ctm_solver: assets.ctm_solver.clone(),
                painting_variants: assets.painting_variants.clone(),
                banner_baker: assets.banner_baker.take(),
                skin_cache_dir: state.config.skin_cache_dir.clone(),
                target_data_version: assets.target_data_version,
                preview_flags: initial_preview_flags,
            },
        );
        camera.set_mode(state.view_mode);

        let egui_ctx = egui::Context::default();
        ui::install_cjk_fallback_font(&egui_ctx);
        ui::theme::apply_theme(&egui_ctx, &state.config.theme, state.config.ui_scale);

        Ok(Self {
            state,
            camera,
            assets: Some(assets),
            streamer,
            ipc,
            window: None,
            renderer: None,
            egui_ctx,
            egui_state: None,
            viewport_rect: egui::Rect::NOTHING,
            modifiers: ModifiersState::default(),
            pressed_keys: HashSet::new(),
            cursor_pos: (0.0, 0.0),
            last_cursor_pos: None,
            nav_drag: NavDragMode::None,
            orbit_anchor: None,
            pending_ortho_orbit_pivot: None,
            zoom_drag_ndc: (0.0, 0.0),
            last_scroll_depth: None,
            start_time: Instant::now(),
            last_frame_time: Instant::now(),
            last_draft_emit: Instant::now(),
            last_preview_flags: initial_preview_flags,
        })
    }

    fn scale_factor(&self) -> f32 {
        self.window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0)
            .max(1.0)
    }

    /// Returns `true` when the mouse pointer is over any `egui` UI region (docked top/bottom/side
    /// panels, scroll areas, popups, dropdown menus, or floating windows), guaranteeing that UI
    /// scrolling and clicks never leak into the 3D viewport camera or gizmos.
    fn is_cursor_over_ui(&self) -> bool {
        if self.egui_ctx.is_pointer_over_area() || self.egui_ctx.wants_pointer_input() {
            return true;
        }
        let ppp = self.egui_ctx.pixels_per_point().max(1.0);
        !is_point_in_3d_viewport(self.cursor_pos, ppp, self.viewport_rect)
    }

    fn cursor_ndc(&self) -> Option<(f32, f32)> {
        let renderer = self.renderer.as_ref()?;
        let (w, h) = renderer.size();
        if w == 0 || h == 0 {
            return None;
        }
        let ndc_x = (self.cursor_pos.0 / w as f32) * 2.0 - 1.0;
        let ndc_y = 1.0 - (self.cursor_pos.1 / h as f32) * 2.0;
        Some((ndc_x, ndc_y))
    }

    fn current_ray(&self) -> Option<state::gizmo::Ray> {
        let renderer = self.renderer.as_ref()?;
        let (ndc_x, ndc_y) = self.cursor_ndc()?;
        Some(self.camera.screen_to_ray(ndc_x, ndc_y, renderer.aspect()))
    }

    /// Picks the exact 3D world-space surface point under the mouse cursor (Blender `ED_view3d_autodist`).
    /// Reads the GPU `Depth32Float` buffer first (exact across Near models, LOD tiers, caves, Nether,
    /// and Y-Clip caps up to 8192 blocks), falling back to CPU heightmap raymarch (e.g. translucent water).
    fn pick_cursor_surface_world(&self) -> Option<Vec3> {
        if let Some(ref renderer) = self.renderer {
            if let Some(pos) = renderer.pick_world_pos_from_depth(
                self.cursor_pos.0,
                self.cursor_pos.1,
                self.scale_factor(),
            ) {
                return Some(pos);
            }
        }
        let ray = self.current_ray()?;
        let y_clip = self.state.y_clip_enabled.then_some(self.state.y_clip_max);
        self.streamer
            .raycast_surface(ray, 512.0, y_clip)
            .map(|[x, y, z]| Vec3::new(x as f32 + 0.5, y as f32 + 1.0, z as f32 + 0.5))
    }

    /// Applies Auto-Depth + Zoom-to-Mouse zoom around the current cursor position.
    fn zoom_at_cursor(&mut self, factor: f32) {
        let now = Instant::now();
        let move_thresh = 4.0 * self.scale_factor();
        let reuse_depth = self.last_scroll_depth.is_some_and(|((lx, ly), ts)| {
            let dx = self.cursor_pos.0 - lx;
            let dy = self.cursor_pos.1 - ly;
            (dx * dx + dy * dy).sqrt() <= move_thresh && now.duration_since(ts).as_millis() < 400
        });
        if !reuse_depth {
            if let Some(pivot) = self.pick_cursor_surface_world() {
                self.camera.retarget_depth_along_view(pivot);
            }
        }
        self.last_scroll_depth = Some((self.cursor_pos, now));

        let (ndc_x, ndc_y) = self.cursor_ndc().unwrap_or((0.0, 0.0));
        let aspect = self
            .renderer
            .as_ref()
            .map(|r| r.aspect())
            .unwrap_or(16.0 / 9.0);
        self.camera.zoom_at_ndc(factor, ndc_x, ndc_y, aspect);
    }

    /// Picks the closest interactive viewport gizmo handle (World Anchor or Selection Box).
    /// When the user is actively editing a container's World Anchor, gives a small screen-space
    /// tie-break advantage to the Anchor Gizmo so grabbing it near the box center feels effortless.
    fn pick_current_gizmos(&self) -> (Option<GizmoHandle>, Option<AnchorHandle>) {
        let Some(renderer) = self.renderer.as_ref() else {
            return (None, None);
        };
        let (w, h) = renderer.size();
        if w == 0 || h == 0 {
            return (None, None);
        }
        let mouse = Vec2::new(self.cursor_pos.0, self.cursor_pos.1);
        let scale = self.scale_factor();
        let top_ortho = self.state.view_mode == ViewMode::TopDownOrtho;

        let box_hit = self.state.effective_selection().and_then(|sel| {
            pick_gizmo_handle_with_dist(
                mouse,
                w as f32,
                h as f32,
                scale,
                &self.camera,
                sel,
                top_ortho,
            )
        });
        let anchor_hit = if self.state.show_anchor_gizmo || self.state.anchor.editing {
            self.state.effective_anchor_mc().and_then(|pos| {
                pick_anchor_handle_with_dist(
                    mouse,
                    w as f32,
                    h as f32,
                    scale,
                    &self.camera,
                    Vec3::from_array(pos),
                    top_ortho,
                )
            })
        } else {
            None
        };

        match (box_hit, anchor_hit) {
            (Some((bh, bd)), Some((ah, ad))) => {
                let anchor_bias = if self.state.anchor.editing {
                    6.0 * scale
                } else {
                    2.0 * scale
                };
                if ad <= bd + anchor_bias {
                    (None, Some(ah))
                } else {
                    (Some(bh), None)
                }
            }
            (Some((bh, _)), None) => (Some(bh), None),
            (None, Some((ah, _))) => (None, Some(ah)),
            (None, None) => (None, None),
        }
    }

    /// Samples a loaded tile heightmap at `(world_x, world_z)`, clamping to `y_clip_max` when active.
    fn sample_loaded_surface_y(&self, world_x: i32, world_z: i32) -> Option<i32> {
        let tx = world_x.div_euclid(TILE_BLOCKS);
        let tz = world_z.div_euclid(TILE_BLOCKS);
        let mut y = self
            .streamer
            .heightmaps
            .get(&(tx, tz))?
            .sample(world_x, world_z)?;
        if self.state.y_clip_enabled {
            y = y.min(self.state.y_clip_max);
        }
        Some(y)
    }

    /// Picks the terrain surface block at the center of the 3D viewport (excluding UI panels).
    fn pick_viewport_center_block(&self) -> Option<[i32; 3]> {
        let renderer = self.renderer.as_ref()?;
        let (w, h) = renderer.size();
        if w == 0 || h == 0 {
            return None;
        }
        let scale = self.scale_factor();
        let (center_x, center_y) = if self.viewport_rect.is_positive() {
            let ppp = self.egui_ctx.pixels_per_point().max(1.0);
            let c = self.viewport_rect.center();
            (c.x * ppp, c.y * ppp)
        } else {
            let panel_w_px = 268.0 * scale;
            (
                ((w as f32 - panel_w_px).max(w as f32 * 0.5)) * 0.5,
                (h as f32) * 0.5,
            )
        };
        if let Some(pos) = renderer.pick_world_pos_from_depth(center_x, center_y, scale) {
            return Some([
                pos.x.floor() as i32,
                (pos.y - 0.05).floor() as i32,
                pos.z.floor() as i32,
            ]);
        }
        let ndc_x = (center_x / w as f32) * 2.0 - 1.0;
        let ndc_y = 1.0 - (center_y / h as f32) * 2.0;
        let ray = self.camera.screen_to_ray(ndc_x, ndc_y, renderer.aspect());
        let y_clip = self.state.y_clip_enabled.then_some(self.state.y_clip_max);
        self.streamer.raycast_surface(ray, 512.0, y_clip)
    }

    /// Creates the default 49×49×49 preset box (matching initial world open) grounded on visible
    /// terrain — never buried underground or flattened to a 1-block sheet.
    fn create_default_preset(&mut self, prefer_cursor: bool) {
        let mut anchor = if prefer_cursor {
            self.state.hovered_block.or_else(|| {
                (!self.egui_ctx.is_pointer_over_area())
                    .then(|| self.pick_cursor_surface_world())
                    .flatten()
                    .map(|p| {
                        [
                            p.x.floor() as i32,
                            (p.y - 0.05).floor() as i32,
                            p.z.floor() as i32,
                        ]
                    })
            })
        } else {
            None
        };

        if anchor.is_none() {
            anchor = self.pick_viewport_center_block();
        }
        if anchor.is_none() {
            let tx = self.camera.target.x.floor() as i32;
            let tz = self.camera.target.z.floor() as i32;
            if let Some(sy) = self.sample_loaded_surface_y(tx, tz) {
                anchor = Some([tx, sy, tz]);
            }
        }
        let mut base = anchor.unwrap_or_else(|| {
            if let Some(player) = self
                .state
                .players
                .iter()
                .find(|p| p.dimension == self.state.dimension)
                .or_else(|| self.state.players.first())
            {
                [
                    player.position[0].floor() as i32,
                    player.position[1].floor() as i32,
                    player.position[2].floor() as i32,
                ]
            } else {
                let sp = self.state.level_data.spawn;
                [sp.x, sp.y, sp.z]
            }
        });
        if self.state.y_clip_enabled {
            base[1] = base[1].min(self.state.y_clip_max);
        }
        self.state.create_default_preset_box(base);
    }

    fn focus_active_selection(&mut self) {
        if let Some(ref sel) = self.state.selection {
            self.camera.animate_frame_box(sel);
        } else if let Some(player) = self.state.players.first().cloned() {
            self.camera
                .animate_focus_player(player.position, player.rotation);
        } else {
            let sp = self.state.level_data.spawn;
            self.camera
                .animate_focus(Vec3::new(sp.x as f32, sp.y as f32, sp.z as f32), 48.0);
        }
    }

    fn handle_ui_action(&mut self, action: UiAction) {
        match action {
            UiAction::None => {}
            UiAction::Apply => {
                if let Some(ref mut sel) = self.state.selection {
                    sel.dimension = self.state.dimension.clone();
                    sel.normalize();
                    let target_id = self.state.bound_target_id.clone();
                    let meshing_options = self.state.meshing_options.clone().normalized();
                    if let Some(ref ipc) = self.ipc {
                        self.state.host_busy = true;
                        ipc.send(SelectorMessage::Apply {
                            target_id,
                            dimension: sel.dimension.clone(),
                            min: sel.min,
                            max: sel.max,
                            meshing_options,
                        });
                    } else if let Ok(line) = serde_json::to_string(sel) {
                        println!("{line}");
                    }
                }
            }
            UiAction::ApplyAndClose => {
                if let Some(ref mut sel) = self.state.selection {
                    sel.dimension = self.state.dimension.clone();
                    sel.normalize();
                    let target_id = self.state.bound_target_id.clone();
                    let meshing_options = self.state.meshing_options.clone().normalized();
                    if let Some(ref ipc) = self.ipc {
                        ipc.send(SelectorMessage::ApplyAndClose {
                            target_id,
                            dimension: sel.dimension.clone(),
                            min: sel.min,
                            max: sel.max,
                            meshing_options,
                        });
                        ipc.close();
                    } else if let Ok(line) = serde_json::to_string(sel) {
                        println!("{line}");
                    }
                    self.state.should_close = true;
                }
            }
            UiAction::Cancel => {
                if let Some(ref ipc) = self.ipc {
                    ipc.send(SelectorMessage::Cancel);
                    ipc.close();
                }
                self.state.should_close = true;
            }
            UiAction::ClearSelection => {
                self.state.clear_selection();
            }
            UiAction::CreatePresetBox => {
                self.create_default_preset(false);
            }
            UiAction::FocusBox => {
                self.focus_active_selection();
            }
            UiAction::FocusPlayer(idx) => {
                if let Some(player) = self.state.players.get(idx).cloned() {
                    self.state.switch_dimension(player.dimension.clone());
                    self.camera
                        .animate_focus_player(player.position, player.rotation);
                }
            }
            UiAction::FocusSpawn => {
                let sp = self.state.level_data.spawn;
                self.camera
                    .animate_focus(Vec3::new(sp.x as f32, sp.y as f32, sp.z as f32), 48.0);
            }
            UiAction::SetViewMode(mode) => {
                self.camera.animate_to_mode(mode);
            }
            UiAction::LoadYefira => {
                if let Some(yef) = load_yefira_selection(&self.state.config.world_dir) {
                    let sel =
                        SelectionBox::from_corners(yef.dimension, yef.min_coord, yef.max_coord);
                    self.camera.animate_frame_box(&sel);
                    self.state.set_selection(sel);
                }
            }
            UiAction::SelectTarget(target_id) => {
                let prev_id = self.state.bound_target_id.clone();
                if let Some(sel) = self.state.select_target(target_id) {
                    self.camera.animate_frame_box(&sel);
                }
                if self.state.bound_target_id != prev_id {
                    if let Some(ref ipc) = self.ipc {
                        ipc.send(SelectorMessage::TargetSelected {
                            target_id: self.state.bound_target_id.clone(),
                        });
                    }
                }
            }
            UiAction::LoadTargetBounds => {
                if let Some(sel) = self.state.load_bound_target_bounds() {
                    self.camera.animate_frame_box(&sel);
                }
            }
            UiAction::CommitAnchor => {
                if let (Some(target_id), Some(anchor_mc)) = (
                    self.state.bound_target_id.clone(),
                    self.state.effective_anchor_mc(),
                ) {
                    let compensate = self.state.compensate_in_place;
                    self.state.active_anchor_drag = None;
                    self.state.anchor.locked_anchor = Some(anchor_mc);
                    self.state.anchor.editing = false;
                    self.state.anchor.preview_anchor = None;
                    self.state.meshing_options.origin_mode = "manual".to_string();
                    self.state.meshing_options.origin_anchor = anchor_mc;
                    self.state.sync_emitted_draft_baseline();
                    if let Some(ref ipc) = self.ipc {
                        ipc.send(SelectorMessage::CommitAnchor {
                            target_id,
                            anchor_mc,
                            compensate_in_place: compensate,
                        });
                    }
                }
            }
            UiAction::CancelAnchorEdit => {
                self.state.cancel_anchor_edit();
            }
        }
    }

    fn tick_frame(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = (now - self.last_frame_time).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame_time = now;

        // 0. Advance Blender-style SmoothView / startup inertial camera transitions.
        self.camera.update_transition(dt);
        self.state.view_mode = self.camera.mode;

        // 1. Poll IPC messages from Blender host.
        if let Some(ref ipc) = self.ipc {
            for msg in ipc.poll_messages() {
                match msg {
                    HostMessage::SyncStatus { busy, message } => {
                        self.state.host_busy = busy;
                        self.state.status_message = message;
                    }
                    HostMessage::StateSync {
                        revision,
                        targets,
                        active_target_id,
                    } => {
                        self.state
                            .apply_host_state_sync(revision, targets, active_target_id);
                    }
                    HostMessage::Close => {
                        self.state.should_close = true;
                    }
                }
            }
        }

        // 2. RMB + WASD/QE free-fly camera navigation.
        if self.nav_drag == NavDragMode::Fly {
            let mut fwd = 0.0_f32;
            let mut right = 0.0_f32;
            let mut up = 0.0_f32;
            if self.pressed_keys.contains(&KeyCode::KeyW) {
                fwd += 1.0;
            }
            if self.pressed_keys.contains(&KeyCode::KeyS) {
                fwd -= 1.0;
            }
            if self.pressed_keys.contains(&KeyCode::KeyD) {
                right += 1.0;
            }
            if self.pressed_keys.contains(&KeyCode::KeyA) {
                right -= 1.0;
            }
            if self.pressed_keys.contains(&KeyCode::KeyE)
                || self.pressed_keys.contains(&KeyCode::Space)
            {
                up += 1.0;
            }
            if self.pressed_keys.contains(&KeyCode::KeyQ) {
                up -= 1.0;
            }
            let speed = if self.modifiers.shift_key() {
                120.0
            } else {
                42.0
            } * dt;
            if fwd != 0.0 || right != 0.0 || up != 0.0 {
                self.camera.fly_move(fwd, right, up, speed);
            }
        }

        // 3. Strict frustum-driven multi-LOD streaming & hysteresis LRU eviction.
        if self.state.dimension_dirty {
            self.state.dimension_dirty = false;
            if let Some(ref mut renderer) = self.renderer {
                renderer.voxel_pass.clear_tiles();
            }
        }
        let current_preview_flags = PreviewRemeshFlags::from_options(&self.state.meshing_options);
        if current_preview_flags != self.last_preview_flags {
            self.last_preview_flags = current_preview_flags;
            if let Some(ref mut renderer) = self.renderer {
                renderer.voxel_pass.clear_near_tiles();
            }
        }

        if let Some(ref mut renderer) = self.renderer {
            let aspect = renderer.aspect();
            let frustum = self.camera.frustum(aspect);
            let eye_pos = self.camera.eye_position();
            let top_down_ortho = self.state.view_mode == ViewMode::TopDownOrtho;
            let ortho_hh = self.camera.ortho_half_height();

            // Fully automatic viewport-driven horizon: expands to fill the entire window
            // (up to the 8192-block far plane) in both Top-Down Ortho and 3D Perspective.
            let effective_horizon = if top_down_ortho {
                (ortho_hh * aspect.max(1.0) + 128.0).min(8000.0)
            } else {
                (self.camera.distance * 3.0).clamp(1024.0, 6144.0)
            };
            let viewport_xz = self.camera.visible_xz_footprint(aspect, effective_horizon);

            let y_clip = self.state.y_clip_enabled.then_some(self.state.y_clip_max);
            self.streamer.update_view(StreamViewParams {
                dimension: self.state.dimension.clone(),
                frustum,
                viewport_xz,
                eye_pos,
                target_pos: self.camera.target,
                yaw: self.camera.yaw,
                pitch: self.camera.pitch,
                top_down_ortho,
                ortho_half_height: ortho_hh,
                y_clip,
                preview_flags: current_preview_flags,
            });

            // Upload up to 128 lightweight tiles/caps per frame so Y-Clip slider updates feel instant.
            let ready_tiles = self.streamer.poll_tiles(128);
            for tile in ready_tiles {
                for (tex_name, buf) in &tile.dynamic_atlases {
                    renderer.upsert_dynamic_texture(tex_name, buf);
                }
                if let Some(unknowns) = tile.unknown_states {
                    self.state
                        .unknown_blocks
                        .record_chunk(tile.tx, tile.tz, unknowns);
                }
                match tile.payload {
                    StreamedTilePayload::Lod { level, mesh } => {
                        renderer.upload_tile_lod(tile.tx, tile.tz, level, mesh);
                    }
                    StreamedTilePayload::Near(batches) => {
                        renderer.upload_tile_near(tile.tx, tile.tz, batches);
                    }
                    StreamedTilePayload::ClipCap { clip_y, mesh } => {
                        renderer.upload_tile_cap(tile.tx, tile.tz, clip_y, mesh);
                    }
                }
            }

            // Viewport-footprint LRU eviction: keeps visible tiles warm; gracefully downgrades
            // heavy Near tiles based on camera-eye 3D distance without void flashing.
            let near_keep_blocks = ((DETAIL_RADIUS_CHUNKS + 4) * 16) as f32;
            let evict = renderer.evict_tiles(
                &frustum,
                viewport_xz,
                eye_pos,
                self.camera.target,
                near_keep_blocks,
                top_down_ortho,
                ortho_hh,
            );
            if !evict.full_evicts.is_empty() || !evict.near_evicts.is_empty() {
                for &(ex, ez) in &evict.full_evicts {
                    self.state.unknown_blocks.remove_chunk(ex, ez);
                }
                self.streamer
                    .notify_evicted(&evict.full_evicts, &evict.near_evicts);
            }
            let (total, near) = renderer.voxel_pass.tile_counts();
            self.state.loaded_tile_count = total;
            self.state.near_tile_count = near;
        }

        // 4. Build egui UI frame & render.
        let (Some(window), Some(egui_state)) = (self.window.as_ref(), self.egui_state.as_mut())
        else {
            return;
        };
        let raw_input = egui_state.take_egui_input(window);
        let mut pending_action = UiAction::None;
        let mut next_viewport_rect = self.viewport_rect;
        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            pending_action = ui::draw_ui(ctx, &mut self.state, &self.camera);
            next_viewport_rect = ctx.available_rect();
        });
        self.viewport_rect = next_viewport_rect;
        egui_state.handle_platform_output(window, full_output.platform_output.clone());
        let pixels_per_point = egui_winit::egui::Context::pixels_per_point(&self.egui_ctx);

        if let Some(ref mut renderer) = self.renderer {
            let elapsed_secs = self.start_time.elapsed().as_secs_f32();
            match renderer.render_frame(
                &self.camera,
                &self.state,
                &self.egui_ctx,
                full_output,
                pixels_per_point,
                elapsed_secs,
            ) {
                Ok(()) => {}
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    let s = window.inner_size();
                    renderer.resize(s.width, s.height);
                }
                Err(_) => {}
            }
        }

        self.handle_ui_action(pending_action);

        // Push local control-plane draft changes back to host in real time (throttled during
        // continuous drags, immediate on discrete option clicks / drag completion).
        if !self.state.should_close {
            if let Some(ref ipc) = self.ipc {
                let is_dragging = self.state.active_drag.is_some()
                    || self.state.active_anchor_drag.is_some()
                    || self.state.box_create.is_some();
                let can_emit = !is_dragging || self.last_draft_emit.elapsed().as_millis() >= 33;
                if can_emit {
                    if let Some(draft_msg) = self.state.take_outgoing_draft_update() {
                        ipc.send(draft_msg);
                        self.last_draft_emit = Instant::now();
                    }
                }
            }
        }

        if self.state.should_close {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler for SelectorApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let title =
            self.state.config.window_title.clone().unwrap_or_else(|| {
                format!("MTK 3D Selector — {}", self.state.level_data.level_name)
            });

        icon::install_macos_dock_icon();
        let attrs = icon::apply_window_icon(
            WindowAttributes::default()
                .with_title(title)
                .with_inner_size(LogicalSize::new(1360.0, 860.0)),
        );
        let Ok(win) = event_loop.create_window(attrs) else {
            event_loop.exit();
            return;
        };
        let window = Arc::new(win);

        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        let atlas_textures = self
            .assets
            .as_ref()
            .map(|a| &a.atlas_textures)
            .cloned()
            .unwrap_or_default();
        match SelectorRenderer::new(window.clone(), &atlas_textures) {
            Ok(renderer) => {
                self.renderer = Some(renderer);
                self.assets = None;
                self.window = Some(window);
                self.egui_state = Some(egui_state);
                self.last_frame_time = Instant::now();
                self.camera.start_intro_settle();
            }
            Err(err) => {
                eprintln!("[mtk-selector] GPU initialization failed: {err}");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let active_viewport_drag = self.nav_drag != NavDragMode::None
            || self.state.active_drag.is_some()
            || self.state.active_anchor_drag.is_some()
            || self.state.box_create.is_some();

        let mut egui_consumed = false;
        if !active_viewport_drag {
            if let (Some(window), Some(egui_state)) =
                (self.window.as_ref(), self.egui_state.as_mut())
            {
                let resp = egui_state.on_window_event(window, &event);
                egui_consumed = resp.consumed;
            }
        }
        let ui_blocked = egui_consumed || self.is_cursor_over_ui();

        match event {
            WindowEvent::CloseRequested => {
                if let Some(ref ipc) = self.ipc {
                    ipc.send(SelectorMessage::Cancel);
                    ipc.close();
                }
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(ref mut renderer) = self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::Focused(false) => {
                self.nav_drag = NavDragMode::None;
                self.orbit_anchor = None;
                self.pending_ortho_orbit_pivot = None;
                self.last_scroll_depth = None;
                self.last_cursor_pos = None;
                self.pressed_keys.clear();
                self.state.cancel_active_gesture();
            }
            WindowEvent::CursorLeft { .. } => {
                if self.nav_drag == NavDragMode::None {
                    self.last_cursor_pos = None;
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
                if self.state.selection.is_some() || self.modifiers.shift_key() {
                    self.state.hovered_block = None;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let x = position.x as f32;
                let y = position.y as f32;
                let prev = self.last_cursor_pos.replace((x, y));
                self.cursor_pos = (x, y);

                let Some((px, py)) = prev else {
                    return;
                };
                let scale = self.scale_factor();
                let logical_dx = (x - px) / scale;
                let logical_dy = (y - py) / scale;

                if logical_dx.abs() > 240.0 || logical_dy.abs() > 240.0 {
                    return;
                }

                match self.nav_drag {
                    NavDragMode::Orbit => {
                        if self.camera.mode == ViewMode::TopDownOrtho {
                            let pivot = self.pending_ortho_orbit_pivot.take();
                            self.orbit_anchor =
                                Some(self.camera.enter_perspective_orbit_from_top_down(pivot));
                        }
                        if let Some(ref mut anchor) = self.orbit_anchor {
                            self.camera
                                .orbit_with_anchor(anchor, logical_dx, logical_dy);
                        } else {
                            self.camera.orbit(logical_dx, logical_dy);
                        }
                        self.state.view_mode = self.camera.mode;
                        return;
                    }
                    NavDragMode::Fly => {
                        self.camera.orbit(logical_dx, logical_dy);
                        self.state.view_mode = self.camera.mode;
                        return;
                    }
                    NavDragMode::Pan => {
                        let phys_h = self
                            .renderer
                            .as_ref()
                            .map(|r| r.size().1 as f32)
                            .unwrap_or(800.0);
                        let logical_h = phys_h / scale;
                        self.camera.pan(logical_dx, logical_dy, logical_h);
                        return;
                    }
                    NavDragMode::Zoom => {
                        let factor = (logical_dy * 0.008).exp();
                        let aspect = self
                            .renderer
                            .as_ref()
                            .map(|r| r.aspect())
                            .unwrap_or(16.0 / 9.0);
                        self.camera.zoom_at_ndc(
                            factor,
                            self.zoom_drag_ndc.0,
                            self.zoom_drag_ndc.1,
                            aspect,
                        );
                        return;
                    }
                    NavDragMode::None => {}
                }

                if let Some(ray) = self.current_ray() {
                    if let Some(ref drag) = self.state.active_anchor_drag {
                        if let Some(updated_anchor) = update_anchor_drag(drag, ray) {
                            self.state.set_live_anchor_mc(updated_anchor);
                        }
                    } else if let Some(ref drag) = self.state.active_drag {
                        if let Some(updated) = update_drag(drag, ray) {
                            self.state.drag_preview = Some(updated);
                        }
                    } else if let Some(ref mut bc) = self.state.box_create {
                        // Yefira-aligned 3D raycast to end block, with start-plane fallback when aiming at sky.
                        let y_clip = self.state.y_clip_enabled.then_some(self.state.y_clip_max);
                        if let Some(hit_block) = self.streamer.raycast_surface(ray, 512.0, y_clip) {
                            bc.current_block = hit_block;
                        } else if let Some(hit) =
                            ray_intersect_plane(ray, Vec3::new(0.0, bc.plane_y, 0.0), Vec3::Y)
                        {
                            bc.current_block = [
                                hit.x.floor() as i32,
                                bc.start_block[1],
                                hit.z.floor() as i32,
                            ];
                        }
                    } else if !ui_blocked {
                        let (box_h, anchor_h) = self.pick_current_gizmos();
                        self.state.hovered_handle = box_h;
                        self.state.hovered_anchor_handle = anchor_h;
                        let should_hover_block = self.state.hovered_handle.is_none()
                            && self.state.hovered_anchor_handle.is_none()
                            && self.state.selection.is_none()
                            && !self.modifiers.shift_key();
                        if should_hover_block {
                            let y_clip = self.state.y_clip_enabled.then_some(self.state.y_clip_max);
                            self.state.hovered_block =
                                self.streamer.raycast_surface(ray, 512.0, y_clip);
                        } else {
                            self.state.hovered_block = None;
                        }
                    } else {
                        self.state.hovered_handle = None;
                        self.state.hovered_anchor_handle = None;
                        self.state.hovered_block = None;
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed;
                match button {
                    MouseButton::Middle => {
                        if pressed && !ui_blocked {
                            self.camera.cancel_transition();
                            self.last_scroll_depth = None;
                            self.orbit_anchor = None;
                            self.pending_ortho_orbit_pivot = None;
                            self.last_cursor_pos = Some(self.cursor_pos);

                            if self.modifiers.control_key() || self.modifiers.super_key() {
                                if let Some(pivot) = self.pick_cursor_surface_world() {
                                    self.camera.retarget_depth_along_view(pivot);
                                }
                                self.zoom_drag_ndc = self.cursor_ndc().unwrap_or((0.0, 0.0));
                                self.nav_drag = NavDragMode::Zoom;
                            } else if self.modifiers.shift_key() {
                                if let Some(pivot) = self.pick_cursor_surface_world() {
                                    self.camera.retarget_depth_along_view(pivot);
                                }
                                self.nav_drag = NavDragMode::Pan;
                            } else {
                                let pivot = self.pick_cursor_surface_world();
                                if self.camera.mode == ViewMode::TopDownOrtho {
                                    self.pending_ortho_orbit_pivot = pivot;
                                } else {
                                    self.orbit_anchor = Some(self.camera.begin_orbit(pivot));
                                }
                                self.nav_drag = NavDragMode::Orbit;
                            }
                        } else if !pressed
                            && matches!(
                                self.nav_drag,
                                NavDragMode::Orbit | NavDragMode::Pan | NavDragMode::Zoom
                            )
                        {
                            self.nav_drag = NavDragMode::None;
                            self.orbit_anchor = None;
                            self.pending_ortho_orbit_pivot = None;
                        }
                    }
                    MouseButton::Right => {
                        if pressed {
                            // Yefira parity: RMB cancels any active box-create or gizmo drag anywhere.
                            if self.state.cancel_active_gesture() {
                                return;
                            }
                            if !ui_blocked {
                                self.camera.cancel_transition();
                                self.last_scroll_depth = None;
                                self.last_cursor_pos = Some(self.cursor_pos);
                                self.nav_drag = NavDragMode::Fly;
                            }
                        } else if !pressed && self.nav_drag == NavDragMode::Fly {
                            self.nav_drag = NavDragMode::None;
                        }
                    }
                    MouseButton::Left => {
                        if pressed && !ui_blocked {
                            // Guard against accidental LMB clicks during viewport navigation
                            // (e.g. Shift+MMB pan) or while holding the Shift pan modifier.
                            if !can_begin_lmb_viewport_action(
                                self.nav_drag,
                                self.modifiers.shift_key(),
                            ) {
                                return;
                            }
                            if let Some(ray) = self.current_ray() {
                                // 1. Gizmo handle picking (World Anchor or Selection Box).
                                let (box_h, anchor_h) = self.pick_current_gizmos();
                                if let Some(ah) = anchor_h {
                                    if let Some(init_pos) = self.state.effective_anchor_mc() {
                                        if let Some(drag) = begin_anchor_drag(
                                            ah,
                                            ray,
                                            init_pos,
                                            self.state.anchor.editing,
                                            self.state.anchor.snap_step,
                                        ) {
                                            self.state.active_anchor_drag = Some(drag);
                                            return;
                                        }
                                    }
                                }
                                if let Some(handle) = box_h {
                                    if let Some(ref sel) = self.state.selection {
                                        if let Some(drag) = begin_drag(handle, ray, sel) {
                                            self.state.drag_preview = Some(sel.clone());
                                            self.state.active_drag = Some(drag);
                                            return;
                                        }
                                    }
                                }

                                // 2. Exact Yefira parity (`GhostModeManager.java`): LMB drag only
                                //    creates a box when no selection exists (clear via `X` first).
                                if self.state.selection.is_none() {
                                    let y_clip =
                                        self.state.y_clip_enabled.then_some(self.state.y_clip_max);
                                    let fallback_y =
                                        (self.camera.target.y.floor() as i32).clamp(-64, 320);
                                    let start = self
                                        .streamer
                                        .raycast_surface(ray, 512.0, y_clip)
                                        .or_else(|| {
                                            ray_intersect_plane(
                                                ray,
                                                Vec3::new(0.0, fallback_y as f32, 0.0),
                                                Vec3::Y,
                                            )
                                            .map(|h| {
                                                [h.x.floor() as i32, fallback_y, h.z.floor() as i32]
                                            })
                                        });
                                    if let Some(sb) = start {
                                        self.state.box_create = Some(BoxCreateDrag {
                                            start_block: sb,
                                            current_block: sb,
                                            plane_y: sb[1] as f32,
                                        });
                                    }
                                }
                            }
                        } else if !pressed {
                            if self.state.active_anchor_drag.take().is_some() {
                                // Final anchor position already committed live to `state`; next tick flushes DraftUpdated.
                            } else if self.state.active_drag.take().is_some() {
                                if let Some(preview) = self.state.drag_preview.take() {
                                    self.state.set_selection(preview);
                                }
                            } else if let Some(bc) = self.state.box_create.take() {
                                let mut created = bc.preview_box(&self.state.dimension);
                                // Whenever dragging flat on the same Y level (3D Perspective or Top-Down Ortho),
                                // expand vertically by 16 blocks so we never create a 1-block flat sheet.
                                if created.min[1] == created.max[1] {
                                    let min_y = created.min[1].clamp(-64, 320 - 15);
                                    created.min[1] = min_y;
                                    created.max[1] = min_y + 15;
                                }
                                self.state.set_selection(created);
                            }
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::MouseWheel { delta, .. } if !ui_blocked => {
                if let Some(steps) =
                    normalize_wheel_steps(delta, self.scale_factor(), self.modifiers.shift_key())
                {
                    self.camera.cancel_transition();
                    let factor = WHEEL_ZOOM_FACTOR.powf(-steps);
                    self.zoom_at_cursor(factor);
                }
            }
            WindowEvent::PinchGesture { delta, .. } if !ui_blocked => {
                if delta.is_finite() && delta.abs() > 1e-5 {
                    self.camera.cancel_transition();
                    let factor = (-(delta as f32)).exp().clamp(0.75, 1.33);
                    self.zoom_at_cursor(factor);
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state: key_state,
                        repeat,
                        ..
                    },
                ..
            } => {
                if key_state == ElementState::Pressed {
                    self.pressed_keys.insert(code);
                    if !repeat && !self.egui_ctx.wants_keyboard_input() {
                        let cmd_or_ctrl =
                            self.modifiers.control_key() || self.modifiers.super_key();
                        match code {
                            KeyCode::KeyZ if cmd_or_ctrl && self.modifiers.shift_key() => {
                                self.state.redo();
                            }
                            KeyCode::KeyZ if cmd_or_ctrl => {
                                self.state.undo();
                            }
                            KeyCode::KeyY if cmd_or_ctrl => {
                                self.state.redo();
                            }
                            // Yefira shortcuts: X = Clear, C = Default Preset, V = Focus
                            KeyCode::KeyX if !cmd_or_ctrl => {
                                self.state.clear_selection();
                            }
                            KeyCode::KeyC if !cmd_or_ctrl => {
                                self.create_default_preset(true);
                            }
                            KeyCode::KeyV | KeyCode::KeyF | KeyCode::Home if !cmd_or_ctrl => {
                                self.focus_active_selection();
                            }
                            KeyCode::KeyT | KeyCode::Numpad7 if !cmd_or_ctrl => {
                                self.camera.toggle_top_down_smooth();
                            }
                            KeyCode::Escape => {
                                self.state.cancel_active_gesture();
                            }
                            _ => {}
                        }
                    }
                } else {
                    self.pressed_keys.remove(&code);
                }
            }
            WindowEvent::RedrawRequested => {
                self.tick_frame(event_loop);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    let args = CliArgs::parse();
    let config = match load_session_config(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[mtk-selector] {e}");
            std::process::exit(2);
        }
    };

    let mut app = match SelectorApp::new(config) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[mtk-selector] {e}");
            std::process::exit(1);
        }
    };

    let event_loop = match EventLoop::new() {
        Ok(el) => el,
        Err(e) => {
            eprintln!("[mtk-selector] Failed creating event loop: {e}");
            std::process::exit(1);
        }
    };
    event_loop.set_control_flow(ControlFlow::Poll);

    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("[mtk-selector] Event loop terminated with error: {e}");
        std::process::exit(1);
    }
}

/// Returns whether physical pixel coordinate `cursor_px` falls inside the central 3D viewport rect
/// (expressed in `egui` logical points via `pixels_per_point`).
#[inline]
fn is_point_in_3d_viewport(
    cursor_px: (f32, f32),
    pixels_per_point: f32,
    viewport_rect: egui::Rect,
) -> bool {
    if !viewport_rect.is_positive() {
        return true;
    }
    let ppp = pixels_per_point.max(1.0);
    let pt = egui::pos2(cursor_px.0 / ppp, cursor_px.1 / ppp);
    viewport_rect.contains(pt)
}

/// Returns whether a viewport LMB press is allowed to start a Gizmo drag or box-create gesture.
/// Blocked whenever a camera navigation drag is active or `Shift` (pan modifier) is held.
#[inline]
fn can_begin_lmb_viewport_action(nav_drag: NavDragMode, shift_held: bool) -> bool {
    nav_drag == NavDragMode::None && !shift_held
}

/// Normalizes a `winit` mouse-wheel / trackpad scroll event into consistent Blender zoom steps
/// (1.0 step = `WHEEL_ZOOM_FACTOR = 1.2x`, matching `GHOST_SystemCocoa.mm` + `view3d_navigate_view_zoom.cc`).
fn normalize_wheel_steps(
    delta: MouseScrollDelta,
    scale_factor: f32,
    shift_held: bool,
) -> Option<f32> {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => {
            // Blender `GHOST_SystemCocoa.mm` parity:
            // 1. On macOS, AppKit remaps Shift + vertical wheel into horizontal deltaX; map back.
            // 2. macOS injects non-linear scroll-wheel acceleration into `scrollingDeltaY`
            //    (0.1 on slow clicks up to 20+ on fast flicks). Normalize each discrete wheel
            //    event to a deterministic ±1.0 notch step (`event.deltaY > 0.0 ? 1 : -1`).
            let raw = if y.abs() > 1e-6 {
                y
            } else if shift_held && x.abs() > 1e-6 {
                x
            } else {
                return None;
            };
            Some(raw.signum())
        }
        MouseScrollDelta::PixelDelta(p) => {
            let scale = scale_factor.max(1.0);
            let raw_logical = if p.y.abs() > 1e-6 {
                (p.y as f32) / scale
            } else if shift_held && p.x.abs() > 1e-6 {
                (p.x as f32) / scale
            } else {
                return None;
            };
            // Smooth proportional zoom for trackpads / Magic Mouse / smooth-scroll drivers:
            // 60 logical px == 1 Blender notch (1.2x), clamped per event against velocity spikes.
            let steps = (raw_logical / 60.0).clamp(-1.5, 1.5);
            (steps.abs() > 1e-4).then_some(steps)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;

    #[test]
    fn shift_and_active_nav_block_accidental_lmb_actions() {
        assert!(can_begin_lmb_viewport_action(NavDragMode::None, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::None, true));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Pan, true));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Pan, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Orbit, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Zoom, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Fly, false));
    }

    #[test]
    fn viewport_hit_test_separates_3d_canvas_from_docked_ui_panels() {
        // 1360x860 logical window with 34pt top bar, 26pt status bar, and 268pt right side panel.
        let vp = egui::Rect::from_min_max(egui::pos2(0.0, 34.0), egui::pos2(1092.0, 834.0));
        // Retina 2x with 1.25x Blender ui_scale => pixels_per_point = 2.5
        let ppp = 2.5;
        // Center of 3D canvas: (500, 400) pt -> (1250, 1000) px
        assert!(is_point_in_3d_viewport((1250.0, 1000.0), ppp, vp));
        // Inside right side panel: (1150, 400) pt -> (2875, 1000) px
        assert!(!is_point_in_3d_viewport((2875.0, 1000.0), ppp, vp));
        // Inside top bar: (500, 20) pt -> (1250, 50) px
        assert!(!is_point_in_3d_viewport((1250.0, 50.0), ppp, vp));
        // Inside bottom status bar: (500, 850) pt -> (1250, 2125) px
        assert!(!is_point_in_3d_viewport((1250.0, 2125.0), ppp, vp));
    }

    #[test]
    fn macos_accelerated_line_deltas_normalize_to_fixed_blender_steps() {
        // Slow macOS mouse click (0.1) and fast accelerated flick (18.5) must both yield 1.0 step.
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, 0.1), 2.0, false),
            Some(1.0)
        );
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, 18.5), 2.0, false),
            Some(1.0)
        );
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, -12.0), 2.0, false),
            Some(-1.0)
        );
        // Zero delta produces None.
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, 0.0), 2.0, false),
            None
        );
        // macOS Shift+vertical scroll remapped to horizontal deltaX is recovered when Shift is held.
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.4, 0.0), 2.0, true),
            Some(1.0)
        );
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.4, 0.0), 2.0, false),
            None
        );
    }

    #[test]
    fn pixel_delta_trackpad_scroll_scales_by_dpi_and_clamps() {
        // 120 physical px at 2x Retina = 60 logical px = 1.0 step.
        let s = normalize_wheel_steps(
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 120.0)),
            2.0,
            false,
        )
        .expect("non-zero pixel delta");
        assert!((s - 1.0).abs() < 1e-4);

        // Extreme burst is clamped to 1.5 steps.
        let clamped = normalize_wheel_steps(
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 5000.0)),
            1.0,
            false,
        )
        .expect("clamped pixel delta");
        assert!((clamped - 1.5).abs() < 1e-4);
    }
}
