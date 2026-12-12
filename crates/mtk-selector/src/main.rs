//! `mtk-selector` standalone native 3D Minecraft save region selector.

mod camera;
mod chunk_stream;
mod lod_mesher;
mod lod_palette;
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

use camera::SelectorCamera;
use chunk_stream::{
    ChunkStreamer, SelectorAssets, StreamViewParams, StreamedTilePayload, MAX_DETAIL_RADIUS_CHUNKS,
    MAX_RENDER_RADIUS_CHUNKS,
};
use protocol::{HostMessage, IpcBridge, SelectionBox, SelectorMessage, SessionConfig};
use render::SelectorRenderer;
use state::gizmo::{begin_drag, pick_gizmo_handle, ray_intersect_plane, update_drag};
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
    /// Standalone mode: initial dimension (`overworld`, `the_nether`, `the_end`).
    #[arg(long)]
    dimension: Option<String>,
    /// Optional host loopback TCP IPC endpoint (`127.0.0.1:<port>`).
    #[arg(long)]
    ipc: Option<String>,
    /// Chunk streaming LOD radius around camera focus (4..=64).
    #[arg(long)]
    radius: Option<i32>,
    /// Near-detail (LOD 0 full model + atlas) radius around camera focus (2..=16).
    #[arg(long)]
    detail_radius: Option<i32>,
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
    if let Some(dim) = args.dimension {
        cfg.dimension = Some(dim);
    }
    if let Some(ipc) = args.ipc {
        cfg.ipc_addr = Some(ipc);
    }
    if let Some(rad) = args.radius {
        cfg.render_radius_chunks = rad.clamp(4, MAX_RENDER_RADIUS_CHUNKS);
    }
    if let Some(drad) = args.detail_radius {
        cfg.detail_radius_chunks = drad.clamp(2, MAX_DETAIL_RADIUS_CHUNKS);
    }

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
    modifiers: ModifiersState,
    pressed_keys: HashSet<KeyCode>,
    cursor_pos: (f32, f32),
    last_cursor_pos: Option<(f32, f32)>,
    nav_drag: NavDragMode,
    last_frame_time: Instant,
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
            .ipc_addr
            .as_deref()
            .and_then(|addr| IpcBridge::connect(addr).ok());

        let assets = SelectorAssets::load_from_cache(config.cache_path.as_deref());
        let streamer = ChunkStreamer::spawn(
            config.world_dir.clone(),
            assets.model_db.clone(),
            assets.atlas_map.clone(),
            assets.biome_resolver.clone(),
            assets.colormaps.clone(),
            assets.target_data_version,
        );

        let state = SelectorState::new(
            config,
            level_data,
            dimensions,
            players,
            initial_dim,
            initial_selection,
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
            modifiers: ModifiersState::default(),
            pressed_keys: HashSet::new(),
            cursor_pos: (0.0, 0.0),
            last_cursor_pos: None,
            nav_drag: NavDragMode::None,
            last_frame_time: Instant::now(),
        })
    }

    fn scale_factor(&self) -> f32 {
        self.window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0)
            .max(1.0)
    }

    fn current_ray(&self) -> Option<state::gizmo::Ray> {
        let renderer = self.renderer.as_ref()?;
        let (w, h) = renderer.size();
        if w == 0 || h == 0 {
            return None;
        }
        let ndc_x = (self.cursor_pos.0 / w as f32) * 2.0 - 1.0;
        let ndc_y = 1.0 - (self.cursor_pos.1 / h as f32) * 2.0;
        Some(self.camera.screen_to_ray(ndc_x, ndc_y, renderer.aspect()))
    }

    fn pick_current_gizmo(&self) -> Option<state::gizmo::GizmoHandle> {
        let sel = self.state.effective_selection()?;
        let renderer = self.renderer.as_ref()?;
        let (w, h) = renderer.size();
        if w == 0 || h == 0 {
            return None;
        }
        pick_gizmo_handle(
            Vec2::new(self.cursor_pos.0, self.cursor_pos.1),
            w as f32,
            h as f32,
            self.scale_factor(),
            &self.camera,
            sel,
            self.state.view_mode == ViewMode::TopDownOrtho,
        )
    }

    fn create_preset_at_cursor_or_pivot(&mut self) {
        let base = self.state.hovered_block.unwrap_or([
            self.camera.target.x.floor() as i32,
            (self.camera.target.y.floor() as i32).clamp(-64, 304),
            self.camera.target.z.floor() as i32,
        ]);
        self.state.create_preset_box(base, 16);
    }

    fn focus_active_selection(&mut self) {
        if let Some(ref sel) = self.state.selection {
            self.camera.frame_box(sel);
        } else if let Some(player) = self.state.players.first().cloned() {
            self.camera.focus_player(player.position, player.rotation);
            self.state.view_mode = self.camera.mode;
        } else {
            let sp = self.state.level_data.spawn;
            self.camera.target = Vec3::new(sp.x as f32, sp.y as f32, sp.z as f32);
            self.camera.distance = 48.0;
        }
    }

    fn handle_ui_action(&mut self, action: UiAction) {
        match action {
            UiAction::None => {}
            UiAction::Apply => {
                if let Some(ref mut sel) = self.state.selection {
                    sel.dimension = self.state.dimension.clone();
                    sel.normalize();
                    if let Some(ref ipc) = self.ipc {
                        self.state.host_busy = true;
                        ipc.send(SelectorMessage::Apply {
                            dimension: sel.dimension.clone(),
                            min: sel.min,
                            max: sel.max,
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
                    if let Some(ref ipc) = self.ipc {
                        ipc.send(SelectorMessage::ApplyAndClose {
                            dimension: sel.dimension.clone(),
                            min: sel.min,
                            max: sel.max,
                        });
                    } else if let Ok(line) = serde_json::to_string(sel) {
                        println!("{line}");
                    }
                    self.state.should_close = true;
                }
            }
            UiAction::Cancel => {
                if let Some(ref ipc) = self.ipc {
                    ipc.send(SelectorMessage::Cancel);
                }
                self.state.should_close = true;
            }
            UiAction::ClearSelection => {
                self.state.clear_selection();
            }
            UiAction::CreatePresetBox => {
                self.create_preset_at_cursor_or_pivot();
            }
            UiAction::FocusBox => {
                self.focus_active_selection();
            }
            UiAction::FocusPlayer(idx) => {
                if let Some(player) = self.state.players.get(idx).cloned() {
                    self.state.switch_dimension(player.dimension.clone());
                    self.camera.focus_player(player.position, player.rotation);
                    self.state.view_mode = self.camera.mode;
                }
            }
            UiAction::FocusSpawn => {
                let sp = self.state.level_data.spawn;
                self.camera.target = Vec3::new(sp.x as f32, sp.y as f32, sp.z as f32);
                self.camera.distance = 48.0;
            }
            UiAction::SetViewMode(mode) => {
                self.state.view_mode = mode;
                self.camera.set_mode(mode);
            }
            UiAction::LoadYefira => {
                if let Some(yef) = load_yefira_selection(&self.state.config.world_dir) {
                    let sel =
                        SelectionBox::from_corners(yef.dimension, yef.min_coord, yef.max_coord);
                    self.camera.frame_box(&sel);
                    self.state.set_selection(sel);
                }
            }
        }
    }

    fn tick_frame(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = (now - self.last_frame_time).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame_time = now;

        // 1. Poll IPC messages from Blender host.
        if let Some(ref ipc) = self.ipc {
            for msg in ipc.poll_messages() {
                match msg {
                    HostMessage::SyncStatus { busy, message } => {
                        self.state.host_busy = busy;
                        self.state.status_message = message;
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

        if let Some(ref mut renderer) = self.renderer {
            let aspect = renderer.aspect();
            let frustum = self.camera.frustum(aspect);
            let eye_pos = self.camera.eye_position();
            let horizon_chunks = self
                .state
                .config
                .render_radius_chunks
                .clamp(16, MAX_RENDER_RADIUS_CHUNKS);
            let detail_chunks = self
                .state
                .config
                .detail_radius_chunks
                .clamp(2, MAX_DETAIL_RADIUS_CHUNKS);
            let top_down_ortho = self.state.view_mode == ViewMode::TopDownOrtho;
            let ortho_hh = self.camera.ortho_half_height();

            // Window-viewport-driven footprint: fills the entire visible window automatically
            // (expanding with zoom in both Ortho and 3D) up to the horizon cap.
            let max_cap_blocks = (MAX_RENDER_RADIUS_CHUNKS * 16) as f32;
            let horizon_blocks = (horizon_chunks * 16) as f32;
            let effective_horizon = if top_down_ortho {
                (ortho_hh * aspect.max(1.0) + 128.0)
                    .max(horizon_blocks)
                    .min(max_cap_blocks)
            } else {
                (self.camera.distance * 2.2)
                    .max(horizon_blocks)
                    .min(max_cap_blocks)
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
                radius_chunks: horizon_chunks,
                detail_radius_chunks: detail_chunks,
                top_down_ortho,
                ortho_half_height: ortho_hh,
                y_clip,
            });

            // Upload up to 128 lightweight tiles/caps per frame so Y-Clip slider updates feel instant.
            let ready_tiles = self.streamer.poll_tiles(128);
            for tile in ready_tiles {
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
            let near_keep_blocks = ((detail_chunks + 4) * 16) as f32;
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
        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            pending_action = ui::draw_ui(ctx, &mut self.state, &self.camera);
        });
        egui_state.handle_platform_output(window, full_output.platform_output.clone());
        let pixels_per_point = egui_winit::egui::Context::pixels_per_point(&self.egui_ctx);

        if let Some(ref mut renderer) = self.renderer {
            match renderer.render_frame(
                &self.camera,
                &self.state,
                &self.egui_ctx,
                full_output,
                pixels_per_point,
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

        let attrs = WindowAttributes::default()
            .with_title(title)
            .with_inner_size(LogicalSize::new(1360.0, 860.0));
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

        match event {
            WindowEvent::CloseRequested => {
                if let Some(ref ipc) = self.ipc {
                    ipc.send(SelectorMessage::Cancel);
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
                self.last_cursor_pos = None;
                self.pressed_keys.clear();
            }
            WindowEvent::CursorLeft { .. } => {
                if self.nav_drag == NavDragMode::None {
                    self.last_cursor_pos = None;
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
                if self.state.selection.is_some() && !self.modifiers.shift_key() {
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
                    NavDragMode::Orbit | NavDragMode::Fly => {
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
                        self.camera.zoom_drag(logical_dy);
                        return;
                    }
                    NavDragMode::None => {}
                }

                if let Some(ray) = self.current_ray() {
                    if let Some(ref drag) = self.state.active_drag {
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
                    } else if !egui_consumed {
                        self.state.hovered_handle = self.pick_current_gizmo();
                        let should_hover_block = self.state.hovered_handle.is_none()
                            && (self.state.selection.is_none() || self.modifiers.shift_key());
                        if should_hover_block {
                            let y_clip = self.state.y_clip_enabled.then_some(self.state.y_clip_max);
                            self.state.hovered_block =
                                self.streamer.raycast_surface(ray, 512.0, y_clip);
                        } else {
                            self.state.hovered_block = None;
                        }
                    } else {
                        self.state.hovered_handle = None;
                        self.state.hovered_block = None;
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed;
                match button {
                    MouseButton::Middle => {
                        if pressed && !egui_consumed {
                            self.last_cursor_pos = Some(self.cursor_pos);
                            self.nav_drag =
                                if self.modifiers.control_key() || self.modifiers.super_key() {
                                    NavDragMode::Zoom
                                } else if self.modifiers.shift_key() {
                                    NavDragMode::Pan
                                } else {
                                    NavDragMode::Orbit
                                };
                        } else if !pressed
                            && matches!(
                                self.nav_drag,
                                NavDragMode::Orbit | NavDragMode::Pan | NavDragMode::Zoom
                            )
                        {
                            self.nav_drag = NavDragMode::None;
                        }
                    }
                    MouseButton::Right => {
                        if pressed && !egui_consumed {
                            // Yefira parity: RMB cancels active box-create or gizmo drag first!
                            if self.state.cancel_active_gesture() {
                                return;
                            }
                            self.last_cursor_pos = Some(self.cursor_pos);
                            self.nav_drag = NavDragMode::Fly;
                        } else if !pressed && self.nav_drag == NavDragMode::Fly {
                            self.nav_drag = NavDragMode::None;
                        }
                    }
                    MouseButton::Left => {
                        if pressed && !egui_consumed {
                            if let Some(ray) = self.current_ray() {
                                // 1. Gizmo handle picking has priority whenever a selection exists (unless Shift forces redraw).
                                if !self.modifiers.shift_key() {
                                    if let Some(handle) = self.pick_current_gizmo() {
                                        if let Some(ref sel) = self.state.selection {
                                            if let Some(drag) = begin_drag(handle, ray, sel) {
                                                self.state.drag_preview = Some(sel.clone());
                                                self.state.active_drag = Some(drag);
                                                return;
                                            }
                                        }
                                    }
                                }

                                // 2. Yefira parity: plain LMB drag creates a box when no selection exists;
                                //    Shift+LMB drag redraws a box even when a selection already exists.
                                if self.state.selection.is_none() || self.modifiers.shift_key() {
                                    let y_clip =
                                        self.state.y_clip_enabled.then_some(self.state.y_clip_max);
                                    let fallback_y = self
                                        .state
                                        .selection
                                        .as_ref()
                                        .map(|s| s.min[1])
                                        .unwrap_or_else(|| {
                                            (self.camera.target.y.floor() as i32).clamp(-64, 320)
                                        });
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
                            if self.state.active_drag.take().is_some() {
                                if let Some(preview) = self.state.drag_preview.take() {
                                    self.state.set_selection(preview);
                                }
                            } else if let Some(bc) = self.state.box_create.take() {
                                let mut created = bc.preview_box(&self.state.dimension);
                                // If dragging flat on the same Y level in top-down ortho, keep previous Y range if redrawing.
                                if created.min[1] == created.max[1]
                                    && self.state.view_mode == ViewMode::TopDownOrtho
                                {
                                    if let Some(ref prev) = self.state.selection {
                                        created.min[1] = prev.min[1];
                                        created.max[1] = prev.max[1];
                                    } else {
                                        created.max[1] = (created.min[1] + 15).min(320);
                                    }
                                }
                                self.state.set_selection(created);
                            }
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::MouseWheel { delta, .. } if !egui_consumed => {
                let scroll = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y as f32) / (25.0 * self.scale_factor()),
                };
                self.camera.zoom(scroll);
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
                            // Yefira shortcuts: X = Clear, C = 16x16x16 Preset, V = Focus
                            KeyCode::KeyX if !cmd_or_ctrl => {
                                self.state.clear_selection();
                            }
                            KeyCode::KeyC if !cmd_or_ctrl => {
                                self.create_preset_at_cursor_or_pivot();
                            }
                            KeyCode::KeyV | KeyCode::KeyF | KeyCode::Home if !cmd_or_ctrl => {
                                self.focus_active_selection();
                            }
                            KeyCode::KeyT | KeyCode::Numpad7 if !cmd_or_ctrl => {
                                let next = self.camera.toggle_top_down();
                                self.state.view_mode = next;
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
