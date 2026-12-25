// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! `mtk-gui selector` 3D Minecraft save region selector hosted as a [`GuiToolWindow`].

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use clap::Args;
use crossbeam_channel::{unbounded, Receiver};
use glam::{IVec3, Vec2, Vec3};
use mtk_gui_core::{
    apply_theme, can_begin_lmb_viewport_action, install_cjk_fallback_font, is_point_in_viewport,
    normalize_wheel_steps, AssetFileKey, GuiToolWindow, NavDragMode, SharedAssetHub,
    SharedGpuAtlas, Translations, ViewportRectPx, WindowOutbox, WindowViewport,
};
use mtk_save::{
    load_yefira_selection, normalize_dimension, resolve_world_directory, LevelData, PlayerLocation,
    SaveLoader, YefiraSelection,
};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::Window;

use crate::camera::{OrbitAnchor, SelectorCamera, WHEEL_ZOOM_FACTOR};
use crate::chunk_stream::{
    ChunkStreamer, PreviewRemeshFlags, SharedSelectorAssets, StreamViewParams, StreamedTilePayload,
    DETAIL_RADIUS_CHUNKS, TILE_BLOCKS,
};
use crate::protocol::{
    HostMessage, SelectionBox, SelectorMessage, SelectorRecoverySnapshot, SessionConfig,
};
use crate::render::SelectorRenderer;
use crate::state::gizmo::{
    begin_anchor_drag, begin_drag, pick_anchor_handle_with_dist, pick_gizmo_handle_with_dist,
    ray_intersect_plane, update_anchor_drag, update_drag, AnchorHandle, GizmoHandle,
};
use crate::state::{BoxCreateDrag, SelectorState, ViewMode, ViewportLoadingState};
use crate::ui::{self, UiAction};

/// Command-line arguments for the standalone `mtk-gui selector` subcommand.
#[derive(Args, Debug)]
pub struct SelectorCliArgs {
    /// Read SessionConfig JSON payload from a file path.
    #[arg(long)]
    pub session_file: Option<PathBuf>,
    /// Standalone mode: Minecraft world directory or level.dat path.
    #[arg(long)]
    pub world: Option<PathBuf>,
    /// Standalone mode: precompiled `.mtkcache` path.
    #[arg(long)]
    pub cache: Option<PathBuf>,
    /// Optional local player-skin cache directory (hits only; zero outbound network).
    #[arg(long)]
    pub skin_cache: Option<PathBuf>,
    /// Standalone mode: initial dimension (`overworld`, `the_nether`, `the_end`).
    #[arg(long)]
    pub dimension: Option<String>,
    /// Optional external JSON translation file (`{ "key": "translated text" }`).
    #[arg(long)]
    pub translation_file: Option<PathBuf>,
    /// Enable animated water/lava/fire textures in Near view (default: off for maximum throughput).
    #[arg(long)]
    pub animated_textures: bool,
}

/// Parses standalone CLI flags into a normalized `SessionConfig` JSON payload.
pub fn load_selector_cli_config(args: SelectorCliArgs) -> Result<serde_json::Value, String> {
    let mut cfg = if let Some(path) = args.session_file {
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
    if let Some(tr_file) = args.translation_file {
        cfg.translation_file = Some(tr_file);
    }
    if args.animated_textures {
        cfg.meshing_options.enable_animated_textures = true;
    }
    cfg.meshing_options = cfg.meshing_options.normalized();

    if cfg.world_dir.as_os_str().is_empty() {
        return Err("Missing world directory (--world or --session-file)".into());
    }
    if let Some(resolved) = resolve_world_directory(&cfg.world_dir) {
        cfg.world_dir = resolved;
    }
    serde_json::to_value(cfg).map_err(|e| format!("Failed serializing session config: {e}"))
}

fn normalize_session_config(mut cfg: SessionConfig) -> Result<SessionConfig, String> {
    cfg.meshing_options = cfg.meshing_options.normalized();
    if cfg.world_dir.as_os_str().is_empty() {
        return Err("Missing world_dir in selector SessionConfig".into());
    }
    if let Some(resolved) = resolve_world_directory(&cfg.world_dir) {
        cfg.world_dir = resolved;
    }
    Ok(cfg)
}

/// Instantiates a new [`SelectorWindow`] backed by the process-wide `asset_hub`.
pub fn create_selector_window(
    config: serde_json::Value,
    asset_hub: Arc<SharedAssetHub>,
) -> Result<Box<dyn GuiToolWindow>, String> {
    let parsed: SessionConfig = serde_json::from_value(config)
        .map_err(|e| format!("Invalid selector SessionConfig JSON: {e}"))?;
    let cfg = normalize_session_config(parsed)?;
    Ok(Box::new(SelectorWindow::new(cfg, asset_hub)?))
}

enum BootstrapEvent {
    Progress {
        gen: u64,
        fraction: f32,
        stage_key: &'static str,
        stage_fallback: &'static str,
        detail: String,
    },
    WorldMetaReady {
        gen: u64,
        level_data: LevelData,
        dimensions: Vec<String>,
        players: Vec<PlayerLocation>,
        yefira_sel: Option<YefiraSelection>,
    },
    AssetsReady {
        gen: u64,
        assets: Arc<SharedSelectorAssets>,
    },
    Error {
        gen: u64,
        message: String,
    },
}

struct SelectorWindow {
    state: SelectorState,
    camera: SelectorCamera,
    asset_hub: Arc<SharedAssetHub>,
    assets: Option<Arc<SharedSelectorAssets>>,
    bootstrap_rx: Receiver<BootstrapEvent>,
    bootstrap_tx: crossbeam_channel::Sender<BootstrapEvent>,
    load_generation: u64,
    in_flight_asset_load: bool,
    has_explicit_initial_focus: bool,
    streamer_started_at: Option<Instant>,
    last_launch_dim: Option<String>,
    last_launch_sel: Option<[i32; 6]>,
    streamer: Option<ChunkStreamer>,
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
    last_recovery_emit: Instant,
    last_emitted_recovery: Option<SelectorRecoverySnapshot>,
    last_preview_flags: PreviewRemeshFlags,
    /// Set when `attach_gpu` finishes so we can play the initial landing transition once (skipped on recovery).
    play_intro_settle: bool,
}

impl SelectorWindow {
    /// Creates a new selector window immediately without blocking on `level.dat` or `.mtkcache`.
    /// Heavy I/O, parallel PNG decoding, and GPU atlas upload run asynchronously after Frame 1.
    fn new(config: SessionConfig, asset_hub: Arc<SharedAssetHub>) -> Result<Self, String> {
        let world_name = config
            .world_dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Minecraft World")
            .to_string();
        let recovery = config.recovery_snapshot.clone();
        let last_launch_dim = config.dimension.clone();
        let last_launch_sel = config.initial_selection;
        let has_explicit_initial_focus = recovery.is_some()
            || config.initial_selection.is_some()
            || config.active_target_id.is_some();

        let (initial_dim, initial_selection, mut camera) = if let Some(ref snap) = recovery {
            let dim = normalize_dimension(Some(snap.dimension.as_str()));
            let sel = snap.selection.clone().map(|mut s| {
                s.normalize();
                s
            });
            let mut cam =
                SelectorCamera::new(Vec3::from_array(snap.camera_target), snap.camera_distance);
            cam.restore_pose(
                Vec3::from_array(snap.camera_target),
                snap.camera_distance,
                snap.camera_yaw,
                snap.camera_pitch,
                snap.top_down_ortho,
            );
            (dim, sel, cam)
        } else if let Some([x0, y0, z0, x1, y1, z1]) = config.initial_selection {
            let dim = normalize_dimension(config.dimension.as_deref());
            let sel = SelectionBox::from_corners(dim.clone(), [x0, y0, z0], [x1, y1, z1]);
            let mut cam = SelectorCamera::new(sel.center(), 48.0);
            cam.frame_box(&sel);
            (dim, Some(sel), cam)
        } else {
            let dim = normalize_dimension(config.dimension.as_deref());
            let cam = SelectorCamera::new(Vec3::new(0.0, 64.0, 0.0), 48.0);
            (dim, None, cam)
        };

        let placeholder_level = LevelData {
            level_name: world_name.clone(),
            version_name: String::new(),
            data_version: 0,
            spawn: IVec3::new(0, 64, 0),
            player: None,
            time: 0,
            day_time: 0,
            hardcore: false,
            game_type: 0,
        };
        let placeholder_dims = vec![initial_dim.clone()];
        let mut state = SelectorState::new(
            config,
            placeholder_level,
            placeholder_dims,
            Vec::new(),
            initial_dim,
            initial_selection,
        );
        if let Some(ref snap) = recovery {
            state.bound_target_id = snap
                .bound_target_id
                .clone()
                .filter(|id| state.targets.iter().any(|t| t.id == *id));
            state.meshing_options = snap.meshing_options.clone().normalized();
            state.anchor = snap.anchor.clone().normalized();
            state.y_clip_enabled = snap.y_clip_enabled;
            state.y_clip_max = snap.y_clip_max;
            state.view_mode = camera.mode;
            state.sync_emitted_draft_baseline();
        } else {
            camera.set_mode(state.view_mode);
        }
        state.loading = Some(ViewportLoadingState {
            fraction: 0.05,
            stage_key: "loading.world_meta",
            stage_fallback: "Reading world metadata…",
            detail: world_name,
            error: None,
        });

        let initial_preview_flags = PreviewRemeshFlags::from_options(&state.meshing_options);

        let egui_ctx = egui::Context::default();
        install_cjk_fallback_font(&egui_ctx);
        apply_theme(&egui_ctx, &state.config.theme, state.config.ui_scale);

        let (bootstrap_tx, bootstrap_rx) = unbounded::<BootstrapEvent>();
        let load_generation = 1_u64;
        {
            let tx = bootstrap_tx.clone();
            let world_dir = state.config.world_dir.clone();
            let cache_path = state.config.cache_path.clone();
            let hub = Arc::clone(&asset_hub);
            let _ = thread::Builder::new()
                .name("mtk-gui-selector-bootstrap".to_string())
                .spawn(move || {
                    let level_data = match SaveLoader::read_level_data(&world_dir) {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = tx.send(BootstrapEvent::Error {
                                gen: load_generation,
                                message: format!("Failed reading level.dat: {e}"),
                            });
                            return;
                        }
                    };
                    let dimensions = SaveLoader::discover_dimensions(&world_dir);
                    let players = SaveLoader::read_player_locations(&world_dir);
                    let yefira_sel = load_yefira_selection(&world_dir);
                    let _ = tx.send(BootstrapEvent::WorldMetaReady {
                        gen: load_generation,
                        level_data,
                        dimensions,
                        players,
                        yefira_sel,
                    });

                    let assets = SharedSelectorAssets::load_or_reuse_with_progress(
                        cache_path.as_deref(),
                        &hub,
                        |prog| {
                            let _ = tx.send(BootstrapEvent::Progress {
                                gen: load_generation,
                                fraction: prog.fraction,
                                stage_key: prog.stage_key,
                                stage_fallback: prog.stage_fallback,
                                detail: prog.detail,
                            });
                        },
                    );
                    let _ = tx.send(BootstrapEvent::AssetsReady {
                        gen: load_generation,
                        assets,
                    });
                });
        }

        let now = Instant::now();
        Ok(Self {
            state,
            camera,
            asset_hub,
            assets: None,
            bootstrap_rx,
            bootstrap_tx,
            load_generation,
            in_flight_asset_load: true,
            has_explicit_initial_focus,
            streamer_started_at: None,
            last_launch_dim,
            last_launch_sel,
            streamer: None,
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
            start_time: now,
            last_frame_time: now,
            last_draft_emit: now,
            last_recovery_emit: now,
            last_emitted_recovery: None,
            last_preview_flags: initial_preview_flags,
            play_intro_settle: recovery.is_none(),
        })
    }

    fn build_recovery_snapshot(&self) -> SelectorRecoverySnapshot {
        SelectorRecoverySnapshot {
            dimension: self.state.dimension.clone(),
            selection: self.state.effective_selection().cloned(),
            bound_target_id: self.state.bound_target_id.clone(),
            meshing_options: self.state.meshing_options.clone().normalized(),
            anchor: self.state.anchor.clone().normalized(),
            camera_target: self.camera.target.to_array(),
            camera_distance: self.camera.distance,
            camera_yaw: self.camera.yaw,
            camera_pitch: self.camera.pitch,
            top_down_ortho: self.camera.mode == ViewMode::TopDownOrtho,
            y_clip_enabled: self.state.y_clip_enabled,
            y_clip_max: self.state.y_clip_max,
        }
    }

    fn emit_selector_message(out: &mut WindowOutbox, msg: SelectorMessage) {
        if let Ok(val) = serde_json::to_value(msg) {
            out.send_json(val);
        }
    }

    fn apply_reloaded_assets(&mut self, new_assets: Arc<SharedSelectorAssets>) {
        if let Some(ref mut loading) = self.state.loading {
            loading.fraction = loading.fraction.max(0.90);
            loading.stage_key = "loading.gpu_upload";
            loading.stage_fallback = "Uploading GPU textures…";
            loading.detail.clear();
        }
        self.assets = Some(Arc::clone(&new_assets));
        if let Some(ref mut renderer) = self.renderer {
            let static_atlas = renderer
                .viewport()
                .gpu()
                .get_or_upload_atlas(new_assets.asset_key.as_ref(), || {
                    new_assets.take_or_decode_atlas_rgba()
                });
            renderer.replace_static_atlas(static_atlas);
        }
        let flags = PreviewRemeshFlags::from_options(&self.state.meshing_options);
        self.last_preview_flags = flags;
        let streamer_assets =
            new_assets.to_streamer_assets(self.state.config.skin_cache_dir.clone(), flags);
        if let Some(ref mut streamer) = self.streamer {
            streamer.reload_assets(streamer_assets);
            self.state.status_message = "Assets reloaded".to_string();
        } else {
            self.streamer = Some(ChunkStreamer::spawn(
                self.state.config.world_dir.clone(),
                streamer_assets,
            ));
        }
        self.streamer_started_at = Some(Instant::now());
        if let Some(ref mut loading) = self.state.loading {
            loading.fraction = loading.fraction.max(0.96);
            loading.stage_key = "loading.chunks";
            loading.stage_fallback = "Streaming visible chunks…";
            loading.detail.clear();
        }
        if self.play_intro_settle {
            self.camera.start_intro_settle();
            self.play_intro_settle = false;
        }
        self.state.unknown_blocks.clear();
    }

    fn drain_bootstrap_events(&mut self, out: &mut WindowOutbox) {
        while let Ok(evt) = self.bootstrap_rx.try_recv() {
            match evt {
                BootstrapEvent::Progress {
                    gen,
                    fraction,
                    stage_key,
                    stage_fallback,
                    detail,
                } if gen == self.load_generation => {
                    let prev_frac = self.state.loading.as_ref().map_or(0.0, |l| l.fraction);
                    self.state.loading = Some(ViewportLoadingState {
                        fraction: fraction.clamp(prev_frac, 0.99),
                        stage_key,
                        stage_fallback,
                        detail,
                        error: None,
                    });
                }
                BootstrapEvent::WorldMetaReady {
                    gen,
                    level_data,
                    dimensions,
                    players,
                    yefira_sel,
                } if gen == self.load_generation => {
                    let spawn = level_data.spawn;
                    self.state
                        .apply_loaded_world_metadata(level_data, dimensions, players);
                    if self.state.config.window_title.is_none() {
                        out.set_window_title(self.window_title());
                    }
                    if !self.has_explicit_initial_focus && self.state.selection.is_none() {
                        if let Some(yef) = yefira_sel {
                            let dim = yef.dimension;
                            let sel = SelectionBox::from_corners(
                                dim.clone(),
                                yef.min_coord,
                                yef.max_coord,
                            );
                            self.state.dimension = dim;
                            self.state.selection = Some(sel.clone());
                            self.camera.frame_box(&sel);
                        } else if let Some(player) = self.state.players.first().cloned() {
                            let dim = self
                                .last_launch_dim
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
                            self.state.dimension = dim;
                            self.state.selection = Some(sel);
                            self.camera.focus_player(player.position, player.rotation);
                        } else {
                            let dim = normalize_dimension(self.last_launch_dim.as_deref());
                            let sel = SelectionBox::from_corners(
                                dim.clone(),
                                [spawn.x - 24, (spawn.y - 8).max(-64), spawn.z - 24],
                                [spawn.x + 24, (spawn.y + 40).min(320), spawn.z + 24],
                            );
                            self.state.dimension = dim;
                            self.state.selection = Some(sel.clone());
                            self.camera.frame_box(&sel);
                        }
                        self.state.sync_emitted_draft_baseline();
                    }
                    if let Some(ref mut loading) = self.state.loading {
                        loading.fraction = loading.fraction.max(0.18);
                        loading.stage_key = "loading.assets_models";
                        loading.stage_fallback = "Loading block models & atlases…";
                        loading.detail.clear();
                    }
                }
                BootstrapEvent::AssetsReady { gen, assets } if gen == self.load_generation => {
                    self.in_flight_asset_load = false;
                    self.apply_reloaded_assets(assets);
                }
                BootstrapEvent::Error { gen, message } if gen == self.load_generation => {
                    self.in_flight_asset_load = false;
                    self.state.loading = Some(ViewportLoadingState {
                        fraction: 0.0,
                        stage_key: "loading.error_title",
                        stage_fallback: "Failed to load world",
                        detail: message,
                        error: Some("load_failed".to_string()),
                    });
                }
                _ => {}
            }
        }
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
        !is_point_in_viewport(self.cursor_pos, ppp, self.viewport_rect)
    }

    /// Computes the exact physical pixel rectangle of the docked 3D viewport (excluding top bar,
    /// bottom status bar, and right sidebar when open).
    fn viewport_px(&self) -> ViewportRectPx {
        let Some(renderer) = self.renderer.as_ref() else {
            return ViewportRectPx::full(1, 1);
        };
        let (w, h) = renderer.size();
        let ppp = self.egui_ctx.pixels_per_point().max(1.0);
        ViewportRectPx::from_egui_rect(self.viewport_rect, ppp, w, h)
    }

    fn cursor_ndc(&self) -> Option<(f32, f32)> {
        let renderer = self.renderer.as_ref()?;
        let (w, h) = renderer.size();
        if w == 0 || h == 0 {
            return None;
        }
        Some(
            self.viewport_px()
                .pixel_to_ndc(self.cursor_pos.0, self.cursor_pos.1),
        )
    }

    fn current_ray(&self) -> Option<crate::state::gizmo::Ray> {
        self.renderer.as_ref()?;
        let (ndc_x, ndc_y) = self.cursor_ndc()?;
        Some(
            self.camera
                .screen_to_ray(ndc_x, ndc_y, self.viewport_px().aspect()),
        )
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
            .as_ref()?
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
        let aspect = if self.renderer.is_some() {
            self.viewport_px().aspect()
        } else {
            16.0 / 9.0
        };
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
        let vp = self.viewport_px();
        let mouse = Vec2::new(
            self.cursor_pos.0 - vp.x as f32,
            self.cursor_pos.1 - vp.y as f32,
        );
        let scale = self.scale_factor();
        let top_ortho = self.state.view_mode == ViewMode::TopDownOrtho;

        let box_hit = self.state.effective_selection().and_then(|sel| {
            pick_gizmo_handle_with_dist(
                mouse,
                vp.width as f32,
                vp.height as f32,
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
                    vp.width as f32,
                    vp.height as f32,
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
            .as_ref()?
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
        let vp = self.viewport_px();
        let center_x = vp.x as f32 + vp.width as f32 * 0.5;
        let center_y = vp.y as f32 + vp.height as f32 * 0.5;
        if let Some(pos) = renderer.pick_world_pos_from_depth(center_x, center_y, scale) {
            return Some([
                pos.x.floor() as i32,
                (pos.y - 0.05).floor() as i32,
                pos.z.floor() as i32,
            ]);
        }
        let ray = self.camera.screen_to_ray(0.0, 0.0, vp.aspect());
        let y_clip = self.state.y_clip_enabled.then_some(self.state.y_clip_max);
        self.streamer.as_ref()?.raycast_surface(ray, 512.0, y_clip)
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

    fn handle_ui_action(&mut self, action: UiAction, out: &mut WindowOutbox) {
        match action {
            UiAction::None => {}
            UiAction::Apply => {
                if let Some(ref mut sel) = self.state.selection {
                    sel.dimension = self.state.dimension.clone();
                    sel.normalize();
                    let target_id = self.state.bound_target_id.clone();
                    let meshing_options = self.state.meshing_options.clone().normalized();
                    self.state.host_busy = true;
                    Self::emit_selector_message(
                        out,
                        SelectorMessage::Apply {
                            target_id,
                            dimension: sel.dimension.clone(),
                            min: sel.min,
                            max: sel.max,
                            meshing_options,
                        },
                    );
                    if let Ok(line) = serde_json::to_string(sel) {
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
                    Self::emit_selector_message(
                        out,
                        SelectorMessage::ApplyAndClose {
                            target_id,
                            dimension: sel.dimension.clone(),
                            min: sel.min,
                            max: sel.max,
                            meshing_options,
                        },
                    );
                    if let Ok(line) = serde_json::to_string(sel) {
                        println!("{line}");
                    }
                    self.state.should_close = true;
                }
            }
            UiAction::Cancel => {
                Self::emit_selector_message(out, SelectorMessage::Cancel);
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
                    Self::emit_selector_message(
                        out,
                        SelectorMessage::TargetSelected {
                            target_id: self.state.bound_target_id.clone(),
                        },
                    );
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
                    Self::emit_selector_message(
                        out,
                        SelectorMessage::CommitAnchor {
                            target_id,
                            anchor_mc,
                            compensate_in_place: compensate,
                        },
                    );
                }
            }
            UiAction::CancelAnchorEdit => {
                self.state.cancel_anchor_edit();
            }
        }
    }

    fn render_and_step(&mut self, out: &mut WindowOutbox) -> Result<bool, String> {
        let now = Instant::now();
        let dt = (now - self.last_frame_time).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame_time = now;

        // 0. Drain background world metadata & asset bootstrap / hot-reload events.
        self.drain_bootstrap_events(out);

        // 1. Advance Blender-style SmoothView / startup inertial camera transitions.
        self.camera.update_transition(dt);
        self.state.view_mode = self.camera.mode;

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

        let stream_aspect = self.viewport_px().aspect();
        if let Some(ref mut renderer) = self.renderer {
            let aspect = stream_aspect;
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
            if let Some(ref mut streamer) = self.streamer {
                streamer.update_view(StreamViewParams {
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
                let ready_tiles = streamer.poll_tiles(128);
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
                if let Some(ref mut streamer) = self.streamer {
                    streamer.notify_evicted(&evict.full_evicts, &evict.near_evicts);
                }
            }
            let (total, near) = renderer.voxel_pass.tile_counts();
            self.state.loaded_tile_count = total;
            self.state.near_tile_count = near;

            // Fade out the viewport loading card once tiles arrive (or after a short timeout
            // for empty/ungenerated dimensions so the overlay never gets stuck).
            if self.streamer.is_some()
                && !self.in_flight_asset_load
                && self
                    .state
                    .loading
                    .as_ref()
                    .is_some_and(|l| l.error.is_none())
            {
                let timed_out = self
                    .streamer_started_at
                    .is_some_and(|t| t.elapsed() >= Duration::from_millis(700));
                if self.state.loaded_tile_count > 0 || timed_out {
                    self.state.loading = None;
                }
            }
        }

        // 4. Build egui UI frame & render.
        let (Some(window), Some(egui_state)) = (self.window.as_ref(), self.egui_state.as_mut())
        else {
            return Ok(self.state.should_close);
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
        let render_vp = self.viewport_px();

        if let Some(ref mut renderer) = self.renderer {
            let elapsed_secs = self.start_time.elapsed().as_secs_f32();
            match renderer.render_frame(
                &self.camera,
                &self.state,
                render_vp,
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

        self.handle_ui_action(pending_action, out);

        // Push local control-plane draft changes back to host in real time (throttled during
        // continuous drags, immediate on discrete option clicks / drag completion).
        if !self.state.should_close {
            let is_dragging = self.state.active_drag.is_some()
                || self.state.active_anchor_drag.is_some()
                || self.state.box_create.is_some();
            let can_emit = !is_dragging || self.last_draft_emit.elapsed().as_millis() >= 33;
            if can_emit {
                if let Some(draft_msg) = self.state.take_outgoing_draft_update() {
                    Self::emit_selector_message(out, draft_msg);
                    self.last_draft_emit = Instant::now();
                }
            }

            // Emit throttled recovery snapshot so a hard host crash preserves camera & edit state.
            if self.last_recovery_emit.elapsed() >= Duration::from_millis(500) {
                let snap = self.build_recovery_snapshot();
                if self.last_emitted_recovery.as_ref() != Some(&snap) {
                    if let Ok(val) = serde_json::to_value(&snap) {
                        out.emit_recovery_snapshot(val);
                    }
                    self.last_emitted_recovery = Some(snap);
                }
                self.last_recovery_emit = Instant::now();
            }
        }

        Ok(self.state.should_close)
    }
}

impl GuiToolWindow for SelectorWindow {
    fn window_title(&self) -> String {
        self.state
            .config
            .window_title
            .clone()
            .unwrap_or_else(|| format!("MTK 3D Selector — {}", self.state.level_data.level_name))
    }

    fn initial_size(&self) -> (f64, f64) {
        (1360.0, 860.0)
    }

    fn attach_gpu(&mut self, window: Arc<Window>, viewport: WindowViewport) -> Result<(), String> {
        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        // Never block window creation decoding/uploading atlas PNGs; reuse only if already on GPU.
        let initial_atlas = self
            .state
            .config
            .cache_path
            .as_deref()
            .and_then(AssetFileKey::from_path)
            .and_then(|k| viewport.gpu().asset_hub().get_gpu_atlas(&k))
            .unwrap_or_else(SharedGpuAtlas::empty);
        let renderer = SelectorRenderer::new(viewport, initial_atlas)?;
        self.renderer = Some(renderer);
        self.window = Some(window);
        self.egui_state = Some(egui_state);
        self.last_frame_time = Instant::now();
        Ok(())
    }

    fn on_host_message(&mut self, payload: serde_json::Value, _out: &mut WindowOutbox) {
        let Ok(msg) = serde_json::from_value::<HostMessage>(payload) else {
            return;
        };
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

    fn on_update_config(
        &mut self,
        raw_config: serde_json::Value,
        out: &mut WindowOutbox,
    ) -> Result<(), String> {
        let parsed: SessionConfig = serde_json::from_value(raw_config)
            .map_err(|e| format!("Invalid selector update config JSON: {e}"))?;
        let cfg = normalize_session_config(parsed)?;

        // 1. Live theme / UI scale / language / title updates (no window restart).
        if cfg.theme != self.state.config.theme
            || (cfg.ui_scale - self.state.config.ui_scale).abs() > 1e-4
        {
            self.state.config.theme = cfg.theme.clone();
            self.state.config.ui_scale = cfg.ui_scale;
            apply_theme(
                &self.egui_ctx,
                &self.state.config.theme,
                self.state.config.ui_scale,
            );
        }
        if cfg.translation_file != self.state.config.translation_file {
            self.state.config.translation_file = cfg.translation_file.clone();
            self.state.tr = self
                .state
                .config
                .translation_file
                .as_deref()
                .map(Translations::load_file)
                .unwrap_or_default();
        }
        if cfg.window_title != self.state.config.window_title {
            self.state.config.window_title = cfg.window_title.clone();
            out.set_window_title(self.window_title());
        }

        // 2. Reconcile targets & explicit target switch (preserves camera unless target changed).
        let prev_target = self.state.bound_target_id.clone();
        self.state.config.meshing_options = cfg.meshing_options.clone();
        self.state
            .apply_host_state_sync(0, cfg.targets, cfg.active_target_id.clone());
        if cfg.active_target_id.is_some() && cfg.active_target_id != prev_target {
            if let Some(ref sel) = self.state.selection {
                self.camera.animate_frame_box(sel);
            }
        } else if cfg.active_target_id.is_none()
            && self.state.active_drag.is_none()
            && self.state.active_anchor_drag.is_none()
            && self.state.box_create.is_none()
            && (cfg.initial_selection != self.last_launch_sel
                || cfg.dimension != self.last_launch_dim)
        {
            if let Some([x0, y0, z0, x1, y1, z1]) = cfg.initial_selection {
                let dim = normalize_dimension(cfg.dimension.as_deref());
                let sel = SelectionBox::from_corners(dim, [x0, y0, z0], [x1, y1, z1]);
                self.camera.animate_frame_box(&sel);
                self.state.set_selection(sel);
            } else if let Some(ref dim) = cfg.dimension {
                self.state.switch_dimension(normalize_dimension(Some(dim)));
            }
        }
        self.last_launch_dim = cfg.dimension;
        self.last_launch_sel = cfg.initial_selection;

        // 3. Hot-reload assets in-place when `.mtkcache` path/size/mtime or skin cache changed.
        let next_key = cfg.cache_path.as_deref().and_then(AssetFileKey::from_path);
        let current_key = self.assets.as_ref().and_then(|a| a.asset_key.as_ref());
        let cache_changed =
            next_key.as_ref() != current_key || cfg.cache_path != self.state.config.cache_path;
        let skin_changed = cfg.skin_cache_dir != self.state.config.skin_cache_dir;
        if cache_changed || skin_changed {
            self.state.config.cache_path = cfg.cache_path.clone();
            self.state.config.skin_cache_dir = cfg.skin_cache_dir.clone();
            if cache_changed {
                self.load_generation = self.load_generation.saturating_add(1);
                if let Some(ref k) = next_key {
                    if let Some(hit) = self.asset_hub.get_cpu::<SharedSelectorAssets>(k) {
                        self.in_flight_asset_load = false;
                        self.apply_reloaded_assets(hit);
                        return Ok(());
                    }
                }
                let gen = self.load_generation;
                let tx = self.bootstrap_tx.clone();
                let hub = Arc::clone(&self.asset_hub);
                let path = cfg.cache_path.clone();
                self.in_flight_asset_load = true;
                self.state.loading = Some(ViewportLoadingState {
                    fraction: 0.10,
                    stage_key: "loading.reloading_assets",
                    stage_fallback: "Reloading asset pack…",
                    detail: String::new(),
                    error: None,
                });
                let _ = thread::Builder::new()
                    .name("mtk-gui-selector-asset-reload".to_string())
                    .spawn(move || {
                        let loaded = SharedSelectorAssets::load_or_reuse_with_progress(
                            path.as_deref(),
                            &hub,
                            |prog| {
                                let _ = tx.send(BootstrapEvent::Progress {
                                    gen,
                                    fraction: prog.fraction,
                                    stage_key: prog.stage_key,
                                    stage_fallback: prog.stage_fallback,
                                    detail: prog.detail,
                                });
                            },
                        );
                        let _ = tx.send(BootstrapEvent::AssetsReady {
                            gen,
                            assets: loaded,
                        });
                    });
            } else if let (Some(ref mut streamer), Some(ref assets)) =
                (&mut self.streamer, &self.assets)
            {
                let flags = PreviewRemeshFlags::from_options(&self.state.meshing_options);
                streamer.reload_assets(
                    assets.to_streamer_assets(self.state.config.skin_cache_dir.clone(), flags),
                );
            }
        }
        Ok(())
    }

    fn tick_and_render(&mut self, out: &mut WindowOutbox) -> Result<bool, String> {
        self.render_and_step(out)
    }

    fn export_recovery_snapshot(&self) -> Option<serde_json::Value> {
        serde_json::to_value(self.build_recovery_snapshot()).ok()
    }

    fn on_closing(&mut self, out: &mut WindowOutbox) {
        if let Ok(val) = serde_json::to_value(self.build_recovery_snapshot()) {
            out.emit_recovery_snapshot(val);
        }
    }

    fn on_window_event(&mut self, event: &WindowEvent, out: &mut WindowOutbox) -> bool {
        let active_viewport_drag = self.nav_drag != NavDragMode::None
            || self.state.active_drag.is_some()
            || self.state.active_anchor_drag.is_some()
            || self.state.box_create.is_some();

        let mut egui_consumed = false;
        if !active_viewport_drag {
            if let (Some(window), Some(egui_state)) =
                (self.window.as_ref(), self.egui_state.as_mut())
            {
                let resp = egui_state.on_window_event(window, event);
                egui_consumed = resp.consumed;
            }
        }
        let ui_blocked = egui_consumed || self.is_cursor_over_ui();

        match event {
            WindowEvent::CloseRequested => {
                Self::emit_selector_message(out, SelectorMessage::Cancel);
                return true;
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
                    return false;
                };
                let scale = self.scale_factor();
                let logical_dx = (x - px) / scale;
                let logical_dy = (y - py) / scale;

                if logical_dx.abs() > 240.0 || logical_dy.abs() > 240.0 {
                    return false;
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
                        return false;
                    }
                    NavDragMode::Fly => {
                        self.camera.orbit(logical_dx, logical_dy);
                        self.state.view_mode = self.camera.mode;
                        return false;
                    }
                    NavDragMode::Pan => {
                        let logical_h = (self.viewport_px().height as f32) / scale;
                        self.camera.pan(logical_dx, logical_dy, logical_h);
                        return false;
                    }
                    NavDragMode::Zoom => {
                        let factor = (logical_dy * 0.008).exp();
                        let aspect = if self.renderer.is_some() {
                            self.viewport_px().aspect()
                        } else {
                            16.0 / 9.0
                        };
                        self.camera.zoom_at_ndc(
                            factor,
                            self.zoom_drag_ndc.0,
                            self.zoom_drag_ndc.1,
                            aspect,
                        );
                        return false;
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
                        if let Some(hit_block) = self
                            .streamer
                            .as_ref()
                            .and_then(|s| s.raycast_surface(ray, 512.0, y_clip))
                        {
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
                            self.state.hovered_block = self
                                .streamer
                                .as_ref()
                                .and_then(|s| s.raycast_surface(ray, 512.0, y_clip));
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
                let pressed = *state == ElementState::Pressed;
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
                                return false;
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
                                return false;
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
                                            return false;
                                        }
                                    }
                                }
                                if let Some(handle) = box_h {
                                    if let Some(ref sel) = self.state.selection {
                                        if let Some(drag) = begin_drag(handle, ray, sel) {
                                            self.state.drag_preview = Some(sel.clone());
                                            self.state.active_drag = Some(drag);
                                            return false;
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
                                        .as_ref()
                                        .and_then(|s| s.raycast_surface(ray, 512.0, y_clip))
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
                    normalize_wheel_steps(*delta, self.scale_factor(), self.modifiers.shift_key())
                {
                    self.camera.cancel_transition();
                    let factor = WHEEL_ZOOM_FACTOR.powf(-steps);
                    self.zoom_at_cursor(factor);
                }
            }
            WindowEvent::PinchGesture { delta, .. } if !ui_blocked => {
                if delta.is_finite() && delta.abs() > 1e-5 {
                    self.camera.cancel_transition();
                    let factor = (-(*delta as f32)).exp().clamp(0.75, 1.33);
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
                if *key_state == ElementState::Pressed {
                    self.pressed_keys.insert(*code);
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
                            KeyCode::KeyN if !cmd_or_ctrl && !self.modifiers.alt_key() => {
                                self.state.sidebar_open = !self.state.sidebar_open;
                            }
                            KeyCode::Escape => {
                                self.state.cancel_active_gesture();
                            }
                            _ => {}
                        }
                    }
                } else {
                    self.pressed_keys.remove(code);
                }
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_selector_window_returns_immediately_with_loading_state() {
        let cfg = serde_json::json!({
            "world_dir": "/tmp/nonexistent-mtk-instant-window-test",
            "cache_path": "/tmp/nonexistent-mtk-cache.mtkcache",
            "dimension": "overworld",
            "initial_selection": [0, 60, 0, 15, 75, 15],
        });
        let hub = SharedAssetHub::new();
        let win = create_selector_window(cfg, hub).expect("window creation must be non-blocking");
        assert!(win
            .window_title()
            .contains("nonexistent-mtk-instant-window-test"));
        assert_eq!(win.initial_size(), (1360.0, 860.0));
        let snap = win
            .export_recovery_snapshot()
            .expect("recovery snapshot available immediately");
        assert_eq!(snap["dimension"], "overworld");
        assert_eq!(snap["selection"]["min"], serde_json::json!([0, 60, 0]));
    }
}
