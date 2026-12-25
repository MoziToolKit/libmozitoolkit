//! Unified multi-window `mtk-gui` host runtime with per-window panic fault isolation,
//! deduplicated foreground activation, shared GPU/asset pools, and host-IPC disconnect shutdown.

use std::any::Any;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crossbeam_channel::{unbounded, Sender};
use mtk_ipc::LocalIpcClient;
use serde::{Deserialize, Serialize};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::icon::{apply_window_icon, bring_window_to_front, install_macos_dock_icon};
use crate::viewport::{SharedAssetHub, SharedGpuContext, WindowViewport};

/// Control-plane commands sent from the Python host supervisor (`libmtk_gui`) to `mtk-gui host`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostCommand {
    OpenWindow {
        window_id: String,
        tool: String,
        #[serde(default)]
        dedup_key: String,
        config: serde_json::Value,
    },
    FocusWindow {
        window_id: String,
    },
    UpdateWindow {
        window_id: String,
        config: serde_json::Value,
        #[serde(default)]
        focus: bool,
    },
    WindowMessage {
        window_id: String,
        payload: serde_json::Value,
    },
    CloseWindow {
        window_id: String,
    },
    Shutdown,
}

/// Control-plane events sent from `mtk-gui host` back to the Python host supervisor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostEvent {
    HostReady {
        pid: u32,
    },
    WindowOpened {
        window_id: String,
        #[serde(default)]
        dedup_key: String,
        reused: bool,
    },
    WindowMessage {
        window_id: String,
        payload: serde_json::Value,
    },
    WindowClosed {
        window_id: String,
        reason: String,
    },
    WindowFaulted {
        window_id: String,
        error: String,
        #[serde(default)]
        recovery_snapshot: Option<serde_json::Value>,
    },
    RecoverySnapshot {
        window_id: String,
        snapshot: serde_json::Value,
    },
}

/// Per-frame side-channel collected from a [`GuiToolWindow`] and flushed by [`HostApp`].
#[derive(Debug, Default)]
pub struct WindowOutbox {
    pub messages: Vec<serde_json::Value>,
    pub recovery_snapshot: Option<serde_json::Value>,
    pub new_title: Option<String>,
}

impl WindowOutbox {
    /// Queues a tool-specific JSON event routed to the matching host-side session handle.
    pub fn send_json(&mut self, msg: serde_json::Value) {
        self.messages.push(msg);
    }

    /// Updates the host-cached crash-recovery snapshot for this logical window.
    pub fn emit_recovery_snapshot(&mut self, snap: serde_json::Value) {
        self.recovery_snapshot = Some(snap);
    }

    /// Requests updating the native OS window title.
    pub fn set_window_title(&mut self, title: String) {
        self.new_title = Some(title);
    }
}

/// Uniform lifecycle trait implemented by every tool hosted inside `mtk-gui` (selector, editors, etc.).
pub trait GuiToolWindow {
    fn window_title(&self) -> String;
    fn initial_size(&self) -> (f64, f64);
    fn attach_gpu(&mut self, window: Arc<Window>, viewport: WindowViewport) -> Result<(), String>;
    /// Returns `true` when the window requests closing (e.g. OS close button).
    fn on_window_event(&mut self, event: &WindowEvent, out: &mut WindowOutbox) -> bool;
    fn on_host_message(&mut self, payload: serde_json::Value, out: &mut WindowOutbox);
    fn on_update_config(
        &mut self,
        config: serde_json::Value,
        out: &mut WindowOutbox,
    ) -> Result<(), String>;
    /// Advances simulation/streaming and renders one frame. Returns `Ok(true)` when closing cleanly.
    fn tick_and_render(&mut self, out: &mut WindowOutbox) -> Result<bool, String>;
    fn export_recovery_snapshot(&self) -> Option<serde_json::Value>;
    fn on_closing(&mut self, out: &mut WindowOutbox);
}

/// Factory function instantiating a concrete [`GuiToolWindow`] from a sub-tool name and JSON config.
pub type ToolFactory = Box<
    dyn Fn(&str, serde_json::Value, Arc<SharedAssetHub>) -> Result<Box<dyn GuiToolWindow>, String>,
>;

#[derive(Debug)]
enum HostUserEvent {
    Command(HostCommand),
    HostDisconnected,
}

struct WindowSlot {
    window_id: String,
    dedup_key: String,
    window: Arc<Window>,
    tool: Box<dyn GuiToolWindow>,
    last_snapshot: Option<serde_json::Value>,
}

fn format_panic_payload(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// Executes a single window callback inside `catch_unwind` so a panic only faults that window.
fn run_isolated_window_op<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f))
        .map_err(|p| format!("window panicked: {}", format_panic_payload(p)))
}

struct HostApp {
    factory: ToolFactory,
    asset_hub: Arc<SharedAssetHub>,
    gpu: Option<Arc<SharedGpuContext>>,
    windows: HashMap<WindowId, WindowSlot>,
    winit_id_by_logical_id: HashMap<String, WindowId>,
    logical_id_by_dedup_key: HashMap<String, String>,
    is_resumed: bool,
    has_ever_opened_window: bool,
    pending_commands: Vec<HostCommand>,
    event_tx: Option<Sender<HostEvent>>,
}

impl HostApp {
    fn new(
        factory: ToolFactory,
        initial_commands: Vec<HostCommand>,
        event_tx: Option<Sender<HostEvent>>,
    ) -> Self {
        Self {
            factory,
            asset_hub: SharedAssetHub::new(),
            gpu: None,
            windows: HashMap::new(),
            winit_id_by_logical_id: HashMap::new(),
            logical_id_by_dedup_key: HashMap::new(),
            is_resumed: false,
            has_ever_opened_window: false,
            pending_commands: initial_commands,
            event_tx,
        }
    }

    fn emit_host_event(&self, evt: HostEvent) {
        if let Some(ref tx) = self.event_tx {
            let _ = tx.send(evt);
        }
    }

    fn flush_outbox(
        event_tx: Option<&Sender<HostEvent>>,
        slot: &mut WindowSlot,
        out: WindowOutbox,
    ) {
        if let Some(title) = out.new_title {
            slot.window.set_title(&title);
        }
        if let Some(snap) = out.recovery_snapshot {
            slot.last_snapshot = Some(snap.clone());
            if let Some(tx) = event_tx {
                let _ = tx.send(HostEvent::RecoverySnapshot {
                    window_id: slot.window_id.clone(),
                    snapshot: snap,
                });
            }
        }
        if let Some(tx) = event_tx {
            for payload in out.messages {
                let _ = tx.send(HostEvent::WindowMessage {
                    window_id: slot.window_id.clone(),
                    payload,
                });
            }
        }
    }

    fn remove_window_slot(&mut self, winit_id: WindowId) -> Option<WindowSlot> {
        let slot = self.windows.remove(&winit_id)?;
        self.winit_id_by_logical_id.remove(&slot.window_id);
        if !slot.dedup_key.is_empty()
            && self
                .logical_id_by_dedup_key
                .get(&slot.dedup_key)
                .map(String::as_str)
                == Some(slot.window_id.as_str())
        {
            self.logical_id_by_dedup_key.remove(&slot.dedup_key);
        }
        Some(slot)
    }

    fn close_window_clean(
        &mut self,
        winit_id: WindowId,
        reason: &str,
        event_loop: &ActiveEventLoop,
    ) {
        if let Some(mut slot) = self.remove_window_slot(winit_id) {
            let mut out = WindowOutbox::default();
            let _ = run_isolated_window_op(|| slot.tool.on_closing(&mut out));
            Self::flush_outbox(self.event_tx.as_ref(), &mut slot, out);
            let window_id = slot.window_id.clone();
            drop(slot);
            self.emit_host_event(HostEvent::WindowClosed {
                window_id,
                reason: reason.to_string(),
            });
        }
        self.maybe_exit_when_idle(event_loop);
    }

    fn fault_window(&mut self, winit_id: WindowId, error: String, event_loop: &ActiveEventLoop) {
        if let Some(slot) = self.remove_window_slot(winit_id) {
            eprintln!(
                "[mtk-gui] isolating fault in window {}: {error}",
                slot.window_id
            );
            let snap = run_isolated_window_op(|| slot.tool.export_recovery_snapshot())
                .ok()
                .flatten()
                .or(slot.last_snapshot);
            let window_id = slot.window_id;
            self.emit_host_event(HostEvent::WindowFaulted {
                window_id,
                error,
                recovery_snapshot: snap,
            });
        }
        self.maybe_exit_when_idle(event_loop);
    }

    fn maybe_exit_when_idle(&self, event_loop: &ActiveEventLoop) {
        if self.has_ever_opened_window && self.windows.is_empty() {
            event_loop.exit();
        } else if self.windows.is_empty() {
            event_loop.set_control_flow(ControlFlow::Wait);
        } else {
            event_loop.set_control_flow(ControlFlow::Poll);
        }
    }

    fn handle_command(&mut self, cmd: HostCommand, event_loop: &ActiveEventLoop) {
        match cmd {
            HostCommand::OpenWindow {
                window_id,
                tool,
                dedup_key,
                config,
            } => self.handle_open_window(window_id, tool, dedup_key, config, event_loop),
            HostCommand::FocusWindow { window_id } => {
                if let Some(&wid) = self.winit_id_by_logical_id.get(&window_id) {
                    if let Some(slot) = self.windows.get(&wid) {
                        bring_window_to_front(&slot.window);
                    }
                }
            }
            HostCommand::UpdateWindow {
                window_id,
                config,
                focus,
            } => {
                if let Some(&wid) = self.winit_id_by_logical_id.get(&window_id) {
                    let mut out = WindowOutbox::default();
                    let result = if let Some(slot) = self.windows.get_mut(&wid) {
                        if focus {
                            bring_window_to_front(&slot.window);
                        }
                        run_isolated_window_op(|| slot.tool.on_update_config(config, &mut out))
                    } else {
                        return;
                    };
                    match result {
                        Ok(Ok(())) => {
                            if let Some(slot) = self.windows.get_mut(&wid) {
                                let win = Arc::clone(&slot.window);
                                Self::flush_outbox(self.event_tx.as_ref(), slot, out);
                                win.request_redraw();
                            }
                        }
                        Ok(Err(err)) | Err(err) => {
                            eprintln!("[mtk-gui] update_window failed for {window_id}: {err}");
                        }
                    }
                }
            }
            HostCommand::WindowMessage { window_id, payload } => {
                if let Some(&wid) = self.winit_id_by_logical_id.get(&window_id) {
                    let mut out = WindowOutbox::default();
                    let res = if let Some(slot) = self.windows.get_mut(&wid) {
                        run_isolated_window_op(|| slot.tool.on_host_message(payload, &mut out))
                    } else {
                        return;
                    };
                    match res {
                        Ok(()) => {
                            if let Some(slot) = self.windows.get_mut(&wid) {
                                Self::flush_outbox(self.event_tx.as_ref(), slot, out);
                            }
                        }
                        Err(err) => self.fault_window(wid, err, event_loop),
                    }
                }
            }
            HostCommand::CloseWindow { window_id } => {
                if let Some(&wid) = self.winit_id_by_logical_id.get(&window_id) {
                    self.close_window_clean(wid, "host_closed", event_loop);
                }
            }
            HostCommand::Shutdown => {
                let all_ids: Vec<WindowId> = self.windows.keys().copied().collect();
                for wid in all_ids {
                    self.close_window_clean(wid, "shutdown", event_loop);
                }
                event_loop.exit();
            }
        }
    }

    fn handle_open_window(
        &mut self,
        window_id: String,
        tool_name: String,
        dedup_key: String,
        config: serde_json::Value,
        event_loop: &ActiveEventLoop,
    ) {
        // Defense-in-depth deduplication: reuse existing window matching `dedup_key`.
        if !dedup_key.is_empty() {
            if let Some(existing_logical) = self.logical_id_by_dedup_key.get(&dedup_key).cloned() {
                if let Some(&wid) = self.winit_id_by_logical_id.get(&existing_logical) {
                    let mut out = WindowOutbox::default();
                    let res = if let Some(slot) = self.windows.get_mut(&wid) {
                        bring_window_to_front(&slot.window);
                        run_isolated_window_op(|| slot.tool.on_update_config(config, &mut out))
                    } else {
                        Ok(Ok(()))
                    };
                    if let Ok(Ok(())) = res {
                        if let Some(slot) = self.windows.get_mut(&wid) {
                            let win = Arc::clone(&slot.window);
                            Self::flush_outbox(self.event_tx.as_ref(), slot, out);
                            win.request_redraw();
                        }
                    } else if let Ok(Err(err)) | Err(err) = res {
                        eprintln!("[mtk-gui] reuse update failed for {existing_logical}: {err}");
                    }
                    self.emit_host_event(HostEvent::WindowOpened {
                        window_id: existing_logical,
                        dedup_key,
                        reused: true,
                    });
                    return;
                }
            }
        }

        // Construct tool inside panic isolation so a bad config never kills sibling windows.
        let hub = Arc::clone(&self.asset_hub);
        let factory = &self.factory;
        let built = match run_isolated_window_op(|| factory(&tool_name, config, hub)) {
            Ok(Ok(t)) => t,
            Ok(Err(err)) | Err(err) => {
                eprintln!("[mtk-gui] failed constructing window {window_id} ({tool_name}): {err}");
                self.emit_host_event(HostEvent::WindowFaulted {
                    window_id,
                    error: err,
                    recovery_snapshot: None,
                });
                self.maybe_exit_when_idle(event_loop);
                return;
            }
        };

        let mut tool = built;
        let (title, (init_w, init_h)) =
            match run_isolated_window_op(|| (tool.window_title(), tool.initial_size())) {
                Ok(v) => v,
                Err(err) => {
                    self.emit_host_event(HostEvent::WindowFaulted {
                        window_id,
                        error: err,
                        recovery_snapshot: None,
                    });
                    self.maybe_exit_when_idle(event_loop);
                    return;
                }
            };

        install_macos_dock_icon();
        let attrs = apply_window_icon(
            WindowAttributes::default()
                .with_title(title)
                .with_inner_size(LogicalSize::new(init_w, init_h)),
        );
        let win = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                self.emit_host_event(HostEvent::WindowFaulted {
                    window_id,
                    error: format!("Failed creating OS window: {err}"),
                    recovery_snapshot: None,
                });
                self.maybe_exit_when_idle(event_loop);
                return;
            }
        };
        let winit_id = win.id();

        let viewport_res = match self.gpu {
            Some(ref shared) => shared.create_window_viewport(Arc::clone(&win)),
            None => SharedGpuContext::new_for_window(
                Arc::clone(&win),
                "mtk_gui_shared_device",
                Arc::clone(&self.asset_hub),
            )
            .map(|(shared, vp)| {
                self.gpu = Some(shared);
                vp
            }),
        };
        let viewport = match viewport_res {
            Ok(vp) => vp,
            Err(err) => {
                self.emit_host_event(HostEvent::WindowFaulted {
                    window_id,
                    error: format!("GPU initialization failed: {err}"),
                    recovery_snapshot: None,
                });
                self.maybe_exit_when_idle(event_loop);
                return;
            }
        };

        let attach_res = run_isolated_window_op(|| tool.attach_gpu(Arc::clone(&win), viewport));
        match attach_res {
            Ok(Ok(())) => {}
            Ok(Err(err)) | Err(err) => {
                self.emit_host_event(HostEvent::WindowFaulted {
                    window_id,
                    error: err,
                    recovery_snapshot: None,
                });
                self.maybe_exit_when_idle(event_loop);
                return;
            }
        }

        bring_window_to_front(&win);
        win.request_redraw();

        let init_snap = run_isolated_window_op(|| tool.export_recovery_snapshot())
            .ok()
            .flatten();

        if !dedup_key.is_empty() {
            self.logical_id_by_dedup_key
                .insert(dedup_key.clone(), window_id.clone());
        }
        self.winit_id_by_logical_id
            .insert(window_id.clone(), winit_id);
        self.windows.insert(
            winit_id,
            WindowSlot {
                window_id: window_id.clone(),
                dedup_key: dedup_key.clone(),
                window: win,
                tool,
                last_snapshot: init_snap,
            },
        );
        self.has_ever_opened_window = true;
        event_loop.set_control_flow(ControlFlow::Poll);

        self.emit_host_event(HostEvent::WindowOpened {
            window_id,
            dedup_key,
            reused: false,
        });
    }
}

impl ApplicationHandler<HostUserEvent> for HostApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.is_resumed = true;
        let queued = std::mem::take(&mut self.pending_commands);
        for cmd in queued {
            self.handle_command(cmd, event_loop);
        }
        self.maybe_exit_when_idle(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: HostUserEvent) {
        match event {
            HostUserEvent::Command(cmd) => {
                if !self.is_resumed {
                    self.pending_commands.push(cmd);
                } else {
                    self.handle_command(cmd, event_loop);
                }
            }
            HostUserEvent::HostDisconnected => {
                let all_ids: Vec<WindowId> = self.windows.keys().copied().collect();
                for wid in all_ids {
                    self.close_window_clean(wid, "host_disconnected", event_loop);
                }
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if matches!(event, WindowEvent::RedrawRequested) {
            let mut out = WindowOutbox::default();
            let res = if let Some(slot) = self.windows.get_mut(&window_id) {
                run_isolated_window_op(|| slot.tool.tick_and_render(&mut out))
            } else {
                return;
            };
            match res {
                Ok(Ok(should_close)) => {
                    if let Some(slot) = self.windows.get_mut(&window_id) {
                        Self::flush_outbox(self.event_tx.as_ref(), slot, out);
                    }
                    if should_close {
                        self.close_window_clean(window_id, "closed", event_loop);
                    }
                }
                Ok(Err(err)) | Err(err) => self.fault_window(window_id, err, event_loop),
            }
            return;
        }

        let mut out = WindowOutbox::default();
        let res = if let Some(slot) = self.windows.get_mut(&window_id) {
            run_isolated_window_op(|| slot.tool.on_window_event(&event, &mut out))
        } else {
            return;
        };
        match res {
            Ok(should_close) => {
                if let Some(slot) = self.windows.get_mut(&window_id) {
                    Self::flush_outbox(self.event_tx.as_ref(), slot, out);
                }
                if should_close {
                    self.close_window_clean(window_id, "user_closed", event_loop);
                }
            }
            Err(err) => self.fault_window(window_id, err, event_loop),
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        for slot in self.windows.values() {
            slot.window.request_redraw();
        }
    }
}

/// Runs the unified multi-window `mtk-gui` host daemon attached to `control_ipc_url`.
pub fn run_host_daemon(control_ipc_url: &str, factory: ToolFactory) -> Result<(), String> {
    let client = LocalIpcClient::connect(control_ipc_url)?;
    let event_loop = EventLoop::<HostUserEvent>::with_user_event()
        .build()
        .map_err(|e| format!("Failed creating event loop: {e}"))?;
    let proxy: EventLoopProxy<HostUserEvent> = event_loop.create_proxy();

    let (evt_tx, evt_rx) = unbounded::<HostEvent>();
    let _ = evt_tx.send(HostEvent::HostReady {
        pid: std::process::id(),
    });

    let running = Arc::new(AtomicBool::new(true));
    let running_bg = Arc::clone(&running);
    let ipc_thread = thread::Builder::new()
        .name("mtk-gui-host-ipc".to_string())
        .spawn(move || {
            while running_bg.load(Ordering::Acquire) {
                let mut did_work = false;
                while let Ok(evt) = evt_rx.try_recv() {
                    did_work = true;
                    if let Ok(bytes) = serde_json::to_vec(&evt) {
                        let _ = client.send_bytes(bytes);
                    }
                }
                for frame in client.poll_bytes() {
                    did_work = true;
                    if let Ok(cmd) = serde_json::from_slice::<HostCommand>(&frame) {
                        if proxy.send_event(HostUserEvent::Command(cmd)).is_err() {
                            client.close();
                            return;
                        }
                    }
                }
                if !client.is_connected() {
                    let _ = proxy.send_event(HostUserEvent::HostDisconnected);
                    client.close();
                    return;
                }
                if !did_work {
                    thread::sleep(Duration::from_millis(2));
                }
            }
            // Best-effort final flush before shutdown.
            while let Ok(evt) = evt_rx.try_recv() {
                if let Ok(bytes) = serde_json::to_vec(&evt) {
                    let _ = client.send_bytes(bytes);
                }
            }
            client.close();
        })
        .map_err(|e| format!("Failed spawning host IPC thread: {e}"))?;

    let mut app = HostApp::new(factory, Vec::new(), Some(evt_tx));
    event_loop.set_control_flow(ControlFlow::Wait);
    let run_res = event_loop
        .run_app(&mut app)
        .map_err(|e| format!("Host event loop terminated with error: {e}"));

    running.store(false, Ordering::Release);
    let _ = ipc_thread.join();
    run_res
}

/// Runs a single standalone tool window using the exact same [`HostApp`] event loop.
pub fn run_standalone_window(
    tool: &str,
    config: serde_json::Value,
    factory: ToolFactory,
) -> Result<(), String> {
    let event_loop = EventLoop::<HostUserEvent>::with_user_event()
        .build()
        .map_err(|e| format!("Failed creating event loop: {e}"))?;
    let initial = vec![HostCommand::OpenWindow {
        window_id: "standalone-1".to_string(),
        tool: tool.to_string(),
        dedup_key: String::new(),
        config,
    }];
    let mut app = HostApp::new(factory, initial, None);
    event_loop.set_control_flow(ControlFlow::Wait);
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("Event loop terminated with error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_protocol_roundtrips_json() {
        let cmd = HostCommand::OpenWindow {
            window_id: "win-1".to_string(),
            tool: "selector".to_string(),
            dedup_key: "selector:/tmp/world".to_string(),
            config: serde_json::json!({ "world_dir": "/tmp/world" }),
        };
        let raw = serde_json::to_string(&cmd).expect("serialize command");
        let parsed: HostCommand = serde_json::from_str(&raw).expect("deserialize command");
        assert_eq!(parsed, cmd);

        let evt = HostEvent::WindowFaulted {
            window_id: "win-1".to_string(),
            error: "boom".to_string(),
            recovery_snapshot: Some(serde_json::json!({ "dimension": "overworld" })),
        };
        let raw_evt = serde_json::to_string(&evt).expect("serialize event");
        let parsed_evt: HostEvent = serde_json::from_str(&raw_evt).expect("deserialize event");
        assert_eq!(parsed_evt, evt);
    }

    #[test]
    fn isolated_window_op_catches_panic_without_propagating() {
        let err = run_isolated_window_op(|| -> i32 { panic!("simulated editor panic") })
            .expect_err("panic must be caught");
        assert!(err.contains("simulated editor panic"), "unexpected: {err}");
        assert_eq!(run_isolated_window_op(|| 42), Ok(42));
    }
}
