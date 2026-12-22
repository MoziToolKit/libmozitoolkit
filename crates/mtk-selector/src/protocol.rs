//! Launch session configuration, Blender theme palette, and zero-network local IPC protocol.

use std::path::PathBuf;

use mtk_ipc::LocalIpcClient;
use serde::{Deserialize, Serialize};

/// Inclusive 3D block selection bounds in Minecraft world coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionBox {
    pub dimension: String,
    pub min: [i32; 3],
    pub max: [i32; 3],
}

impl SelectionBox {
    /// Creates a normalized selection box ensuring `min[i] <= max[i]`.
    pub fn from_corners(dimension: impl Into<String>, a: [i32; 3], b: [i32; 3]) -> Self {
        Self {
            dimension: dimension.into(),
            min: [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
            max: [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
        }
    }

    /// Default 49×49×49 preset box matching initial world open (`[-24..+24, -8..+40, -24..+24]`),
    /// clamped cleanly within Minecraft world height `[-64..=320]` so it is never flattened.
    pub fn preset_default(dimension: impl Into<String>, anchor: [i32; 3]) -> Self {
        const HALF_XZ: i32 = 24;
        const BELOW_Y: i32 = 8;
        const HEIGHT_SPAN: i32 = 48; // inclusive 49 blocks (-8..=+40)
        let min_y = (anchor[1] - BELOW_Y).clamp(-64, 320 - HEIGHT_SPAN);
        let max_y = min_y + HEIGHT_SPAN;
        let p1 = [anchor[0] - HALF_XZ, min_y, anchor[2] - HALF_XZ];
        let p2 = [anchor[0] + HALF_XZ, max_y, anchor[2] + HALF_XZ];
        Self::from_corners(dimension, p1, p2)
    }

    /// Normalizes bounds in place so `min <= max` along every axis.
    pub fn normalize(&mut self) {
        for i in 0..3 {
            if self.min[i] > self.max[i] {
                std::mem::swap(&mut self.min[i], &mut self.max[i]);
            }
        }
    }

    /// Inclusive block dimensions `[size_x, size_y, size_z]`.
    #[inline]
    pub fn size(&self) -> [i32; 3] {
        [
            (self.max[0] - self.min[0]).saturating_add(1).max(1),
            (self.max[1] - self.min[1]).saturating_add(1).max(1),
            (self.max[2] - self.min[2]).saturating_add(1).max(1),
        ]
    }

    /// Total enclosed block volume.
    #[inline]
    pub fn volume(&self) -> u64 {
        let [dx, dy, dz] = self.size();
        (dx as u64)
            .saturating_mul(dy as u64)
            .saturating_mul(dz as u64)
    }

    /// Continuous world-space AABB minimum `[x, y, z]`.
    #[inline]
    pub fn aabb_min(&self) -> glam::Vec3 {
        glam::Vec3::new(self.min[0] as f32, self.min[1] as f32, self.min[2] as f32)
    }

    /// Continuous world-space AABB maximum `[x + 1, y + 1, z + 1]`.
    #[inline]
    pub fn aabb_max(&self) -> glam::Vec3 {
        glam::Vec3::new(
            (self.max[0] + 1) as f32,
            (self.max[1] + 1) as f32,
            (self.max[2] + 1) as f32,
        )
    }

    /// World-space center of the continuous selection AABB.
    #[inline]
    pub fn center(&self) -> glam::Vec3 {
        (self.aabb_min() + self.aabb_max()) * 0.5
    }

    /// Returns `true` when the selection exceeds soft safety limits (default 2M blocks or 512 side).
    #[inline]
    pub fn is_oversized(&self) -> bool {
        let [dx, dy, dz] = self.size();
        self.volume() > 2_000_000 || dx > 512 || dy > 512 || dz > 512
    }
}

/// Theme colors extracted from Blender `preferences.themes[0]` (sRGB `[0.0..=1.0]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub viewport_bg_high: [f32; 4],
    pub viewport_bg_low: [f32; 4],
    pub grid: [f32; 4],
    pub selection_outline: [f32; 4],
    pub selection_active: [f32; 4],
    pub axis_x: [f32; 4],
    pub axis_y: [f32; 4],
    pub axis_z: [f32; 4],
    pub panel_bg: [f32; 4],
    pub panel_header: [f32; 4],
    pub topbar_bg: Option<[f32; 4]>,
    pub statusbar_bg: Option<[f32; 4]>,
    pub window_bg: Option<[f32; 4]>,
    pub input_bg: Option<[f32; 4]>,
    pub panel_outline: Option<[f32; 4]>,
    pub widget_bg: [f32; 4],
    pub widget_bg_active: [f32; 4],
    pub widget_outline: [f32; 4],
    pub text: [f32; 4],
    pub text_active: [f32; 4],
    pub accent: [f32; 4],
    pub error: [f32; 4],
    pub warning: [f32; 4],
}

impl Default for ThemePalette {
    /// Built-in Blender Dark fallback palette for standalone CLI launches.
    fn default() -> Self {
        Self {
            is_dark: true,
            viewport_bg_high: [0.239, 0.239, 0.239, 1.0],
            viewport_bg_low: [0.157, 0.157, 0.157, 1.0],
            grid: [0.329, 0.329, 0.329, 0.50],
            selection_outline: [0.929, 0.341, 0.0, 1.0],
            selection_active: [1.0, 0.627, 0.157, 1.0],
            axis_x: [0.96, 0.21, 0.32, 1.0],
            axis_y: [0.44, 0.78, 0.18, 1.0],
            axis_z: [0.18, 0.52, 0.96, 1.0],
            panel_bg: [0.188, 0.188, 0.188, 0.94],
            panel_header: [0.157, 0.157, 0.157, 0.96],
            topbar_bg: None,
            statusbar_bg: None,
            window_bg: None,
            input_bg: None,
            panel_outline: None,
            widget_bg: [0.329, 0.329, 0.329, 1.0],
            widget_bg_active: [0.278, 0.447, 0.702, 1.0],
            widget_outline: [0.239, 0.239, 0.239, 1.0],
            text: [0.902, 0.902, 0.902, 1.0],
            text_active: [1.0, 1.0, 1.0, 1.0],
            accent: [0.278, 0.447, 0.702, 1.0],
            error: [0.85, 0.18, 0.22, 1.0],
            warning: [0.90, 0.60, 0.12, 1.0],
        }
    }
}

impl ThemePalette {
    #[inline]
    pub fn topbar_bg(&self) -> [f32; 4] {
        self.topbar_bg.unwrap_or(self.panel_header)
    }

    #[inline]
    pub fn statusbar_bg(&self) -> [f32; 4] {
        self.statusbar_bg.unwrap_or(self.panel_header)
    }

    #[inline]
    pub fn window_bg(&self) -> [f32; 4] {
        self.window_bg.unwrap_or(self.panel_bg)
    }

    #[inline]
    pub fn input_bg(&self) -> [f32; 4] {
        self.input_bg.unwrap_or(self.panel_header)
    }

    #[inline]
    pub fn panel_outline(&self) -> [f32; 4] {
        self.panel_outline.unwrap_or(self.widget_outline)
    }
}

/// Canonical per-container meshing & shading options shared 1:1 with `MoziToolKit/bridge/meshing_options.py`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeshingOptions {
    /// Vertex welding strategy: `"manifold"` | `"per_vertex"` | `"none"`.
    pub weld_mode: String,
    /// Macro-chunk region partition size in chunks (`0` = Unified single mesh, `1`/`2`/`4`/`8`/`16`).
    pub region_chunks: i32,
    pub enable_ao: bool,
    pub mesh_fluids: bool,
    /// Creation-time origin mode: `"bottom_center"` | `"manual"` | `"world_origin"`.
    pub origin_mode: String,
    /// Explicit Minecraft world anchor `[x, y, z]` used when `origin_mode == "manual"` (or
    /// displaying a locked existing container's `mtk:anchor_world`).
    pub origin_anchor: [f32; 3],
    pub enable_ctm: bool,
    pub enable_animated_textures: bool,
    pub smooth_biome_blend: bool,
    pub enable_greedy_meshing: bool,
}

impl Default for MeshingOptions {
    fn default() -> Self {
        Self {
            weld_mode: "manifold".to_string(),
            region_chunks: 4,
            enable_ao: true,
            mesh_fluids: true,
            origin_mode: "bottom_center".to_string(),
            origin_anchor: [0.0, 0.0, 0.0],
            enable_ctm: true,
            enable_animated_textures: true,
            smooth_biome_blend: true,
            enable_greedy_meshing: true,
        }
    }
}

impl MeshingOptions {
    pub const VALID_WELD_MODES: [&'static str; 3] = ["manifold", "per_vertex", "none"];
    pub const VALID_REGION_CHUNKS: [i32; 6] = [0, 1, 2, 4, 8, 16];
    pub const VALID_ORIGIN_MODES: [&'static str; 3] = ["bottom_center", "manual", "world_origin"];

    /// Sanitizes enum-like fields to canonical values.
    pub fn normalized(mut self) -> Self {
        if !Self::VALID_WELD_MODES.contains(&self.weld_mode.as_str()) {
            self.weld_mode = "manifold".to_string();
        }
        if !Self::VALID_REGION_CHUNKS.contains(&self.region_chunks) {
            self.region_chunks = 4;
        }
        if !Self::VALID_ORIGIN_MODES.contains(&self.origin_mode.as_str()) {
            self.origin_mode = "bottom_center".to_string();
        }
        for c in &mut self.origin_anchor {
            if !c.is_finite() {
                *c = 0.0;
            }
        }
        self
    }

    /// Computes `(regions_x, regions_z, total_regions)` for `selection` matching `mtk-save::region_range`.
    /// Returns `None` when `region_chunks == 0` (Unified single mesh).
    pub fn region_grid_counts(&self, selection: &SelectionBox) -> Option<(i32, i32, usize)> {
        if self.region_chunks <= 0 {
            return None;
        }
        let step = self.region_chunks * 16;
        let min_rx = selection.min[0].div_euclid(step);
        let max_rx = selection.max[0].div_euclid(step);
        let min_rz = selection.min[2].div_euclid(step);
        let max_rz = selection.max[2].div_euclid(step);
        let rx_cnt = (max_rx - min_rx + 1).max(1);
        let rz_cnt = (max_rz - min_rz + 1).max(1);
        let total = (rx_cnt as usize).saturating_mul(rz_cnt as usize);
        Some((rx_cnt, rz_cnt, total))
    }
}

/// Live world-anchor state synced bidirectionally between host (Blender) and `mtk-selector`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnchorSyncState {
    /// Locked container world anchor (`mtk:anchor_world`), if already committed on the host.
    pub locked_anchor: Option<[f32; 3]>,
    /// True while interactive anchor edit preview mode (e.g. Blender `[MTK Anchor]` Empty) is active.
    pub editing: bool,
    /// Live preview anchor coordinates in Minecraft world space while editing.
    pub preview_anchor: Option<[f32; 3]>,
    /// Active grid snap step (`0.0` = free, `0.5`, `1.0`).
    pub snap_step: f32,
}

impl Default for AnchorSyncState {
    fn default() -> Self {
        Self {
            locked_anchor: None,
            editing: false,
            preview_anchor: None,
            snap_step: 1.0,
        }
    }
}

impl AnchorSyncState {
    pub fn normalized(mut self) -> Self {
        if let Some(ref mut a) = self.locked_anchor {
            for c in a {
                if !c.is_finite() {
                    *c = 0.0;
                }
            }
        }
        if let Some(ref mut a) = self.preview_anchor {
            for c in a {
                if !c.is_finite() {
                    *c = 0.0;
                }
            }
        }
        if !self.snap_step.is_finite() || self.snap_step < 0.0 {
            self.snap_step = 1.0;
        }
        self
    }
}

/// One Blender save-container target linked to the same Minecraft world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetContainer {
    /// Immutable container UUID (`mozi_save_uuid` / `mtk:container_id`).
    pub id: String,
    /// Current Blender object display name (`obj.name`).
    pub name: String,
    /// Active dimension (`overworld`, `the_nether`, `the_end`, ...).
    pub dimension: String,
    /// Active inclusive min block coordinates.
    pub min: [i32; 3],
    /// Active inclusive max block coordinates.
    pub max: [i32; 3],
    /// Per-container meshing & shading configuration stored on this Blender container.
    #[serde(default)]
    pub meshing_options: MeshingOptions,
    /// Live world-anchor state (locked `mtk:anchor_world` + active helper preview).
    #[serde(default)]
    pub anchor: AnchorSyncState,
}

/// Launch session payload passed via `--session-stdin`, `--session-file`, or CLI flags.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionConfig {
    pub world_dir: PathBuf,
    pub cache_path: Option<PathBuf>,
    pub skin_cache_dir: Option<PathBuf>,
    pub dimension: Option<String>,
    pub initial_selection: Option<[i32; 6]>,
    /// Local OS IPC endpoint URL (`ipc://...`, UDS on macOS/Linux, Named Pipe on Windows).
    pub ipc_url: Option<String>,
    pub window_title: Option<String>,
    /// Optional path to an external JSON translation catalog supplied by the host.
    pub translation_file: Option<PathBuf>,
    pub ui_scale: f32,
    pub theme: ThemePalette,
    /// Default meshing & shading options for newly created containers (seeded from host preferences).
    pub meshing_options: MeshingOptions,
    /// Existing Blender containers bound to this world available for in-place updates.
    pub targets: Vec<TargetContainer>,
    /// Optional container ID initially bound when launching from an existing Blender container.
    pub active_target_id: Option<String>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            world_dir: PathBuf::new(),
            cache_path: None,
            skin_cache_dir: None,
            dimension: None,
            initial_selection: None,
            ipc_url: None,
            window_title: None,
            translation_file: None,
            ui_scale: 1.0,
            theme: ThemePalette::default(),
            meshing_options: MeshingOptions::default(),
            targets: Vec::new(),
            active_target_id: None,
        }
    }
}

/// Control-plane messages sent from `mtk-selector` to the host (e.g. Blender).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SelectorMessage {
    /// Live bidirectional control-plane draft sync (does NOT trigger expensive `.mca` remeshing).
    DraftUpdated {
        revision: u64,
        #[serde(default)]
        target_id: Option<String>,
        dimension: String,
        #[serde(default)]
        min: Option<[i32; 3]>,
        #[serde(default)]
        max: Option<[i32; 3]>,
        #[serde(default)]
        meshing_options: MeshingOptions,
        #[serde(default)]
        anchor: AnchorSyncState,
    },
    /// User switched the active Target Container binding in `mtk-selector`.
    TargetSelected {
        #[serde(default)]
        target_id: Option<String>,
    },
    /// Explicit lightweight anchor commit: applies `anchor_mc` as the container's local origin
    /// (`mtk:anchor_world`) in-place without re-reading `.mca` files.
    CommitAnchor {
        target_id: String,
        anchor_mc: [f32; 3],
        #[serde(default = "default_true")]
        compensate_in_place: bool,
    },
    /// Explicit heavy commit: import/refresh target container geometry and keep selector open.
    Apply {
        #[serde(default)]
        target_id: Option<String>,
        dimension: String,
        min: [i32; 3],
        max: [i32; 3],
        #[serde(default)]
        meshing_options: MeshingOptions,
    },
    /// Explicit heavy commit: import/refresh target container geometry and exit selector.
    ApplyAndClose {
        #[serde(default)]
        target_id: Option<String>,
        dimension: String,
        min: [i32; 3],
        max: [i32; 3],
        #[serde(default)]
        meshing_options: MeshingOptions,
    },
    Cancel,
}

fn default_true() -> bool {
    true
}

/// Control-plane messages pushed from the host back to `mtk-selector`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    SyncStatus {
        busy: bool,
        message: String,
    },
    /// Authoritative real-time state sync pushed from host (targets, meshing options, draft bounds, anchor).
    StateSync {
        #[serde(default)]
        revision: u64,
        targets: Vec<TargetContainer>,
        #[serde(default)]
        active_target_id: Option<String>,
    },
    Close,
}

/// Non-blocking zero-network local IPC bridge backed by `mtk_ipc::LocalIpcClient`.
pub struct IpcBridge {
    client: LocalIpcClient,
}

impl IpcBridge {
    /// Connects to a host OS local IPC endpoint (`ipc://...`).
    pub fn connect(ipc_url: &str) -> Result<Self, String> {
        let client = LocalIpcClient::connect(ipc_url)?;
        Ok(Self { client })
    }

    /// Sends a typed control message to the host (non-blocking).
    pub fn send(&self, msg: SelectorMessage) {
        if let Ok(bytes) = serde_json::to_vec(&msg) {
            let _ = self.client.send_bytes(bytes);
        }
    }

    /// Drains any pending host control messages.
    pub fn poll_messages(&self) -> Vec<HostMessage> {
        let mut out = Vec::new();
        for frame in self.client.poll_bytes() {
            if let Ok(msg) = serde_json::from_slice::<HostMessage>(&frame) {
                out.push(msg);
            }
        }
        out
    }

    /// Flushes queued outbound frames and closes the local IPC channel cleanly.
    pub fn close(&self) {
        self.client.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtk_ipc::LocalIpcServer;
    use std::time::{Duration, Instant};

    #[test]
    fn selection_box_normalizes_and_computes_volume() {
        let b = SelectionBox::from_corners("overworld", [10, 80, -5], [-2, 60, 4]);
        assert_eq!(b.min, [-2, 60, -5]);
        assert_eq!(b.max, [10, 80, 4]);
        assert_eq!(b.size(), [13, 21, 10]);
        assert_eq!(b.volume(), 2730);
        assert!(!b.is_oversized());

        let p = SelectionBox::preset_default("overworld", [100, 64, -50]);
        assert_eq!(p.min, [76, 56, -74]);
        assert_eq!(p.max, [124, 104, -26]);
        assert_eq!(p.size(), [49, 49, 49]);

        let top = SelectionBox::preset_default("overworld", [0, 318, 0]);
        assert_eq!(top.min[1], 272);
        assert_eq!(top.max[1], 320);
        assert_eq!(top.size(), [49, 49, 49]);

        let opts = MeshingOptions {
            region_chunks: 4,
            ..Default::default()
        };
        assert_eq!(opts.region_grid_counts(&p), Some((1, 2, 2)));
        assert_eq!(
            MeshingOptions {
                region_chunks: 0,
                ..Default::default()
            }
            .region_grid_counts(&p),
            None
        );
    }

    #[test]
    fn session_config_and_theme_roundtrip_json() {
        let custom_opts = MeshingOptions {
            weld_mode: "per_vertex".to_string(),
            region_chunks: 2,
            enable_ao: false,
            mesh_fluids: true,
            origin_mode: "manual".to_string(),
            origin_anchor: [12.5, 64.0, -8.0],
            enable_ctm: false,
            enable_animated_textures: true,
            smooth_biome_blend: false,
            enable_greedy_meshing: true,
        };
        let custom_anchor = AnchorSyncState {
            locked_anchor: Some([12.5, 64.0, -8.0]),
            editing: true,
            preview_anchor: Some([14.0, 65.0, -6.0]),
            snap_step: 0.5,
        };
        let cfg = SessionConfig {
            world_dir: PathBuf::from("/tmp/world"),
            cache_path: Some(PathBuf::from("/tmp/cache.mtkcache")),
            skin_cache_dir: Some(PathBuf::from("/tmp/skins")),
            dimension: Some("the_nether".to_string()),
            initial_selection: Some([-16, 32, -16, 16, 96, 16]),
            ipc_url: Some("ipc:///tmp/mtk-selector-test.sock".to_string()),
            window_title: Some("MTK Selector".to_string()),
            translation_file: Some(PathBuf::from("/tmp/zh_HANS.json")),
            ui_scale: 1.25,
            theme: ThemePalette::default(),
            meshing_options: custom_opts.clone(),
            targets: vec![TargetContainer {
                id: "save-uuid-1".to_string(),
                name: "Castle_Save".to_string(),
                dimension: "overworld".to_string(),
                min: [-16, 32, -16],
                max: [16, 96, 16],
                meshing_options: custom_opts.clone(),
                anchor: custom_anchor.clone(),
            }],
            active_target_id: Some("save-uuid-1".to_string()),
        };
        let raw = serde_json::to_string(&cfg).expect("serialize");
        let parsed: SessionConfig = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(parsed.dimension.as_deref(), Some("the_nether"));
        assert_eq!(
            parsed.ipc_url.as_deref(),
            Some("ipc:///tmp/mtk-selector-test.sock")
        );
        assert_eq!(parsed.skin_cache_dir, Some(PathBuf::from("/tmp/skins")));
        assert_eq!(parsed.meshing_options, custom_opts);
        assert_eq!(parsed.initial_selection, Some([-16, 32, -16, 16, 96, 16]));
        assert_eq!(
            parsed.translation_file,
            Some(PathBuf::from("/tmp/zh_HANS.json"))
        );
        assert_eq!(parsed.targets.len(), 1);
        assert_eq!(parsed.targets[0].meshing_options, custom_opts);
        assert_eq!(parsed.targets[0].anchor, custom_anchor);
        assert_eq!(parsed.active_target_id.as_deref(), Some("save-uuid-1"));
        assert_eq!(parsed.theme, ThemePalette::default());
    }

    #[test]
    fn ipc_bridge_exchanges_framed_local_ipc_messages() {
        let server = LocalIpcServer::bind("selector-proto", None).expect("bind server");
        let bridge = IpcBridge::connect(server.url()).expect("connect");

        let expected_opts = MeshingOptions {
            region_chunks: 8,
            enable_ctm: false,
            ..Default::default()
        };
        bridge.send(SelectorMessage::DraftUpdated {
            revision: 3,
            target_id: Some("save-uuid-1".to_string()),
            dimension: "overworld".to_string(),
            min: Some([0, 60, 0]),
            max: Some([15, 75, 15]),
            meshing_options: expected_opts.clone(),
            anchor: AnchorSyncState::default(),
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut from_selector = Vec::new();
        while Instant::now() < deadline && from_selector.is_empty() {
            from_selector = server.poll_bytes();
            if from_selector.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(from_selector.len(), 1);
        let parsed: SelectorMessage =
            serde_json::from_slice(&from_selector[0]).expect("parse selector msg");
        assert_eq!(
            parsed,
            SelectorMessage::DraftUpdated {
                revision: 3,
                target_id: Some("save-uuid-1".to_string()),
                dimension: "overworld".to_string(),
                min: Some([0, 60, 0]),
                max: Some([15, 75, 15]),
                meshing_options: expected_opts,
                anchor: AnchorSyncState::default(),
            }
        );

        let reply = serde_json::to_vec(&HostMessage::SyncStatus {
            busy: false,
            message: "Synced".to_string(),
        })
        .expect("serialize reply");
        assert!(server.send_bytes(reply));

        let mut received = Vec::new();
        while Instant::now() < deadline && received.is_empty() {
            received = bridge.poll_messages();
            if received.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(
            received,
            vec![HostMessage::SyncStatus {
                busy: false,
                message: "Synced".to_string(),
            }]
        );

        bridge.close();
        server.close();
    }
}
