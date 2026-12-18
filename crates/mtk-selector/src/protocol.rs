//! Launch session configuration, Blender theme palette, and JSONL IPC protocol.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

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

    /// Yefira-aligned preset cube anchored at `base` and extending upward (`SelectionBox.presetAbove`).
    pub fn preset_above(dimension: impl Into<String>, base: [i32; 3], size: i32) -> Self {
        let sz = size.max(1);
        let half = (sz - 1) / 2;
        let min_y = base[1].clamp(-64, 320);
        let max_y = (min_y + sz - 1).min(320);
        let p1 = [base[0] - half, min_y, base[2] - half];
        let p2 = [p1[0] + sz - 1, max_y, p1[2] + sz - 1];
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

/// One Blender save-container target linked to the same Minecraft world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetContainer {
    /// Immutable container UUID (`mozi_save_uuid` / `mtk:container_id`).
    pub id: String,
    /// Current Blender object display name (`obj.name`).
    pub name: String,
    /// Last synced dimension (`overworld`, `the_nether`, `the_end`, ...).
    pub dimension: String,
    /// Last synced inclusive min block coordinates.
    pub min: [i32; 3],
    /// Last synced inclusive max block coordinates.
    pub max: [i32; 3],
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
    pub ipc_addr: Option<String>,
    pub window_title: Option<String>,
    /// Optional path to an external JSON translation catalog supplied by the host.
    pub translation_file: Option<PathBuf>,
    pub ui_scale: f32,
    pub theme: ThemePalette,
    pub enable_animated_textures: bool,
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
            ipc_addr: None,
            window_title: None,
            translation_file: None,
            ui_scale: 1.0,
            theme: ThemePalette::default(),
            enable_animated_textures: false,
            targets: Vec::new(),
            active_target_id: None,
        }
    }
}

/// Messages sent from `mtk-selector` to the host (e.g. Blender).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SelectorMessage {
    Apply {
        #[serde(default)]
        target_id: Option<String>,
        dimension: String,
        min: [i32; 3],
        max: [i32; 3],
    },
    ApplyAndClose {
        #[serde(default)]
        target_id: Option<String>,
        dimension: String,
        min: [i32; 3],
        max: [i32; 3],
    },
    Cancel,
}

/// Optional status messages pushed from the host back to `mtk-selector`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    SyncStatus {
        busy: bool,
        message: String,
    },
    TargetsUpdated {
        targets: Vec<TargetContainer>,
        #[serde(default)]
        active_target_id: Option<String>,
    },
    Close,
}

/// Non-blocking JSONL-over-TCP IPC bridge to the host process.
pub struct IpcBridge {
    tx_out: Sender<SelectorMessage>,
    rx_in: Receiver<HostMessage>,
}

impl IpcBridge {
    /// Connects to a host loopback TCP IPC endpoint (`127.0.0.1:<port>`).
    pub fn connect(addr: &str) -> Result<Self, String> {
        let stream =
            TcpStream::connect(addr).map_err(|e| format!("Failed connecting IPC {addr}: {e}"))?;
        let _ = stream.set_nodelay(true);
        let read_stream = stream
            .try_clone()
            .map_err(|e| format!("Failed cloning IPC stream: {e}"))?;

        let (tx_out, rx_out) = mpsc::channel::<SelectorMessage>();
        let (tx_in, rx_in) = mpsc::channel::<HostMessage>();

        // Writer thread: flushes outgoing JSONL events cleanly without stalling UI.
        thread::Builder::new()
            .name("mtk-selector-ipc-tx".to_string())
            .spawn(move || {
                let mut writer = stream;
                while let Ok(msg) = rx_out.recv() {
                    if let Ok(mut line) = serde_json::to_string(&msg) {
                        line.push('\n');
                        if writer.write_all(line.as_bytes()).is_err() {
                            break;
                        }
                        let _ = writer.flush();
                    }
                    if matches!(
                        msg,
                        SelectorMessage::ApplyAndClose { .. } | SelectorMessage::Cancel
                    ) {
                        break;
                    }
                }
            })
            .map_err(|e| format!("Failed spawning IPC writer thread: {e}"))?;

        // Reader thread: receives optional sync status messages from Blender.
        thread::Builder::new()
            .name("mtk-selector-ipc-rx".to_string())
            .spawn(move || {
                let reader = BufReader::new(read_stream);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(msg) = serde_json::from_str::<HostMessage>(trimmed) {
                        if tx_in.send(msg).is_err() {
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed spawning IPC reader thread: {e}"))?;

        Ok(Self { tx_out, rx_in })
    }

    /// Sends a message to the host (non-blocking).
    pub fn send(&self, msg: SelectorMessage) {
        let _ = self.tx_out.send(msg);
    }

    /// Drains any pending host status messages.
    pub fn poll_messages(&self) -> Vec<HostMessage> {
        let mut out = Vec::new();
        while let Ok(msg) = self.rx_in.try_recv() {
            out.push(msg);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn selection_box_normalizes_and_computes_volume() {
        let b = SelectionBox::from_corners("overworld", [10, 80, -5], [-2, 60, 4]);
        assert_eq!(b.min, [-2, 60, -5]);
        assert_eq!(b.max, [10, 80, 4]);
        assert_eq!(b.size(), [13, 21, 10]);
        assert_eq!(b.volume(), 2730);
        assert!(!b.is_oversized());

        // Yefira `SelectionBox.presetAbove(base, 16)` parity: half = (16 - 1) / 2 = 7.
        let p = SelectionBox::preset_above("overworld", [100, 64, -50], 16);
        assert_eq!(p.min, [93, 64, -57]);
        assert_eq!(p.max, [108, 79, -42]);
        assert_eq!(p.size(), [16, 16, 16]);
    }

    #[test]
    fn session_config_and_theme_roundtrip_json() {
        let cfg = SessionConfig {
            world_dir: PathBuf::from("/tmp/world"),
            cache_path: Some(PathBuf::from("/tmp/cache.mtkcache")),
            skin_cache_dir: Some(PathBuf::from("/tmp/skins")),
            dimension: Some("the_nether".to_string()),
            initial_selection: Some([-16, 32, -16, 16, 96, 16]),
            ipc_addr: Some("127.0.0.1:12345".to_string()),
            window_title: Some("MTK Selector".to_string()),
            translation_file: Some(PathBuf::from("/tmp/zh_HANS.json")),
            ui_scale: 1.25,
            theme: ThemePalette::default(),
            enable_animated_textures: true,
            targets: vec![TargetContainer {
                id: "save-uuid-1".to_string(),
                name: "Castle_Save".to_string(),
                dimension: "overworld".to_string(),
                min: [-16, 32, -16],
                max: [16, 96, 16],
            }],
            active_target_id: Some("save-uuid-1".to_string()),
        };
        let raw = serde_json::to_string(&cfg).expect("serialize");
        let parsed: SessionConfig = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(parsed.dimension.as_deref(), Some("the_nether"));
        assert_eq!(parsed.skin_cache_dir, Some(PathBuf::from("/tmp/skins")));
        assert!(parsed.enable_animated_textures);
        assert_eq!(parsed.initial_selection, Some([-16, 32, -16, 16, 96, 16]));
        assert_eq!(
            parsed.translation_file,
            Some(PathBuf::from("/tmp/zh_HANS.json"))
        );
        assert_eq!(parsed.targets.len(), 1);
        assert_eq!(parsed.active_target_id.as_deref(), Some("save-uuid-1"));
        assert_eq!(parsed.theme, ThemePalette::default());
    }

    #[test]
    fn ipc_bridge_exchanges_jsonl_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(sock.try_clone().expect("clone"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("read");
            let msg: SelectorMessage = serde_json::from_str(line.trim()).expect("parse");
            assert_eq!(
                msg,
                SelectorMessage::Apply {
                    target_id: Some("save-uuid-1".to_string()),
                    dimension: "overworld".to_string(),
                    min: [0, 60, 0],
                    max: [15, 75, 15],
                }
            );
            let reply = serde_json::to_string(&HostMessage::SyncStatus {
                busy: false,
                message: "Synced".to_string(),
            })
            .expect("reply");
            writeln!(sock, "{reply}").expect("write");
            sock.flush().expect("flush");
        });

        let bridge = IpcBridge::connect(&addr).expect("connect");
        bridge.send(SelectorMessage::Apply {
            target_id: Some("save-uuid-1".to_string()),
            dimension: "overworld".to_string(),
            min: [0, 60, 0],
            max: [15, 75, 15],
        });

        let mut received = Vec::new();
        for _ in 0..50 {
            received.extend(bridge.poll_messages());
            if !received.is_empty() {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            received,
            vec![HostMessage::SyncStatus {
                busy: false,
                message: "Synced".to_string(),
            }]
        );
        server.join().expect("server join");
    }
}
