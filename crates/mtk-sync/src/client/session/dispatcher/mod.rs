//! # Sync Session Dispatcher and State Machine (RFC v3.1 Section 5)
//!
//! Event-driven background worker thread managing handshake negotiation,
//! progressive baseline chunk assembly, snapshot barrier staging, gap detection,
//! and parallel Rayon world meshing.

mod packet_handler;

pub(crate) use packet_handler::handle_packet;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use mtk_voxel::VoxelWorld;

use super::state::{SessionState, SyncLifecycle};
use super::watchdog::{check_baseline_watchdog, send_resync_request};
use crate::client::{ClientCommand, ClientMessage};
use crate::protocol::*;
use crate::SyncEvent;

/// Acquires the session state mutex, transparently recovering from a poisoned lock
/// (a single malformed packet must never permanently wedge the session).
pub(crate) fn lock_state(
    state: &Arc<Mutex<SessionState>>,
) -> std::sync::MutexGuard<'_, SessionState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Acquires the voxel world write lock, recovering from poison instead of panicking.
pub(crate) fn lock_world_write(
    world: &Arc<RwLock<VoxelWorld>>,
) -> std::sync::RwLockWriteGuard<'_, VoxelWorld> {
    world.write().unwrap_or_else(|e| e.into_inner())
}

/// Ensures the host always observes a terminal status even if the worker thread
/// exits unexpectedly (panic / channel close), so the UI can never stay stuck on
/// a stale "CONNECTED" state.
struct WorkerExitGuard {
    running: Arc<AtomicBool>,
    is_connected: Arc<AtomicBool>,
    status_lock: Arc<RwLock<String>>,
    event_sender: Sender<SyncEvent>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        if self.running.swap(false, Ordering::SeqCst) {
            self.is_connected.store(false, Ordering::SeqCst);
            {
                let mut guard = self.status_lock.write().unwrap_or_else(|e| e.into_inner());
                *guard = "DISCONNECTED".to_string();
            }
            let _ = self
                .event_sender
                .send(SyncEvent::StatusChange("DISCONNECTED".to_string()));
        }
    }
}

/// Background worker loop processing incoming network messages and driving the sync state machine.
pub(crate) fn event_worker_loop(
    msg_receiver: Receiver<ClientMessage>,
    cmd_sender: Sender<ClientCommand>,
    world: Arc<RwLock<VoxelWorld>>,
    event_sender: Sender<SyncEvent>,
    running: Arc<AtomicBool>,
    is_connected: Arc<AtomicBool>,
    status_lock: Arc<RwLock<String>>,
    generation_atomic: Arc<AtomicU64>,
    state_lock: Arc<Mutex<SessionState>>,
    initial_hello: Packet,
) {
    let _exit_guard = WorkerExitGuard {
        running: running.clone(),
        is_connected: is_connected.clone(),
        status_lock: status_lock.clone(),
        event_sender: event_sender.clone(),
    };

    while running.load(Ordering::Relaxed) {
        match msg_receiver.recv_timeout(Duration::from_millis(15)) {
            Ok(msg) => {
                let should_continue = dispatch_single_client_message(
                    msg,
                    &state_lock,
                    &status_lock,
                    &is_connected,
                    &running,
                    &world,
                    &cmd_sender,
                    &event_sender,
                    &generation_atomic,
                    &initial_hello,
                );
                if !should_continue {
                    break;
                }

                // Drain all immediately available queued messages from the network channel
                // before evaluating debounced remeshing (ensures companion DeltaBlockEntity packets
                // are applied in the same cycle as DeltaOp).
                while let Ok(next_msg) = msg_receiver.try_recv() {
                    let cont = dispatch_single_client_message(
                        next_msg,
                        &state_lock,
                        &status_lock,
                        &is_connected,
                        &running,
                        &world,
                        &cmd_sender,
                        &event_sender,
                        &generation_atomic,
                        &initial_hello,
                    );
                    if !cont {
                        break;
                    }
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut state = lock_state(&state_lock);
            check_baseline_watchdog(&mut state, &cmd_sender, &event_sender);
            check_debounced_remesh(&mut state, &world, &event_sender, &generation_atomic);
        }));
        if outcome.is_err() {
            let mut state = lock_state(&state_lock);
            state.awaiting_baseline();
            let _ = event_sender.send(SyncEvent::Error(
                "Internal sync error during remeshing".to_string(),
            ));
        }
    }
}

/// Dispatches a single client message, updating session state or routing network frames.
/// Returns false if the connection was terminated.
#[allow(clippy::too_many_arguments)]
fn dispatch_single_client_message(
    msg: ClientMessage,
    state_lock: &Arc<Mutex<SessionState>>,
    status_lock: &Arc<RwLock<String>>,
    is_connected: &Arc<AtomicBool>,
    running: &Arc<AtomicBool>,
    world: &Arc<RwLock<VoxelWorld>>,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
    generation_atomic: &Arc<AtomicU64>,
    initial_hello: &Packet,
) -> bool {
    match msg {
        ClientMessage::Status(status) => {
            let conn = status == "CONNECTED";
            is_connected.store(conn, Ordering::SeqCst);
            {
                let mut guard = status_lock.write().unwrap_or_else(|e| e.into_inner());
                *guard = status.clone();
            }
            let _ = event_sender.send(SyncEvent::StatusChange(status));

            if conn {
                let hello_pkt = {
                    let mut state = lock_state(state_lock);
                    state.lifecycle = SyncLifecycle::Negotiating;
                    state.last_progress_at = Instant::now();
                    super::hello::reconnect_hello(initial_hello, &state)
                };
                // Every worker start supplies a HELLO carrying the session auth token.
                if let Err(err) = crate::client::transport::queue_packet(cmd_sender, &hello_pkt) {
                    let _ = event_sender
                        .send(SyncEvent::Warning(format!("failed to encode HELLO: {err}")));
                }
            }
            true
        }
        ClientMessage::Warning(message) => {
            let _ = event_sender.send(SyncEvent::Warning(message));
            true
        }
        ClientMessage::ConnectionLost => {
            is_connected.store(false, Ordering::SeqCst);
            {
                let mut state = lock_state(state_lock);
                state.awaiting_baseline();
                state.lifecycle = SyncLifecycle::Connecting;
            }
            true
        }
        ClientMessage::Disconnected => {
            is_connected.store(false, Ordering::SeqCst);
            {
                let mut guard = status_lock.write().unwrap_or_else(|e| e.into_inner());
                *guard = "DISCONNECTED".to_string();
            }
            running.store(false, Ordering::SeqCst);
            {
                let mut state = lock_state(state_lock);
                state.awaiting_baseline();
                state.lifecycle = SyncLifecycle::Disconnected;
            }
            let _ = event_sender.send(SyncEvent::StatusChange("DISCONNECTED".to_string()));
            false
        }
        ClientMessage::SkinDownloaded(_key) => {
            let mut w = lock_world_write(world);
            if w.ensure_dynamic_entities_resolved() {
                let mut state = lock_state(state_lock);
                state.pending_dirty_rebuild = true;
                if state.dirty_since.is_none() {
                    state.dirty_since = Some(Instant::now());
                }
                state.last_delta_at = Some(Instant::now());
            }
            true
        }
        ClientMessage::PacketReceived { packet, bytes } => {
            let mut state = lock_state(state_lock);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handle_packet(
                    packet,
                    bytes,
                    &mut state,
                    world,
                    cmd_sender,
                    event_sender,
                    generation_atomic,
                );
            }));
            if outcome.is_err() {
                state.awaiting_baseline();
                let _ = event_sender.send(SyncEvent::Error(
                    "Internal sync error while processing a packet".to_string(),
                ));
                send_resync_request(
                    &mut state,
                    cmd_sender,
                    event_sender,
                    ResyncReason::ChunkCorrupted,
                    "Internal sync error; requesting a fresh snapshot...",
                );
            }
            true
        }
    }
}

/// Checks and performs debounced incremental dirty remeshing.
#[doc(hidden)]
pub fn check_debounced_remesh(
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    event_sender: &Sender<SyncEvent>,
    generation_atomic: &Arc<AtomicU64>,
) {
    if !state.pending_dirty_rebuild || state.lifecycle != SyncLifecycle::Live {
        return;
    }

    let now = Instant::now();
    let quiet_elapsed = state
        .last_delta_at
        .map(|t| now.duration_since(t))
        .unwrap_or(Duration::from_millis(100));
    let dirty_elapsed = state
        .dirty_since
        .map(|t| now.duration_since(t))
        .unwrap_or(Duration::from_millis(100));

    // True debounce window: wait for 30ms of channel silence after the latest delta packet
    // (allows companion DELTA_BLOCK_ENTITY packets and consecutive rapid block edits to settle).
    // If continuous editing lasts > 100ms, flush to maintain interactive visual feedback.
    let is_quiet = quiet_elapsed >= Duration::from_millis(30);
    let max_deadline_hit = dirty_elapsed >= Duration::from_millis(100);

    let min_mesh_interval_passed = state
        .last_mesh_time
        .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(50));

    if (is_quiet || max_deadline_hit) && min_mesh_interval_passed {
        state.pending_dirty_rebuild = false;
        state.dirty_since = None;
        state.last_mesh_time = Some(now);

        let rc = state.region_chunks.load(Ordering::Relaxed);
        let mut w = lock_world_write(world);
        if rc >= 1 {
            if let Ok(regions) = w.rebuild_dirty_regions(rc) {
                if !regions.is_empty() {
                    let gen = generation_atomic.fetch_add(1, Ordering::SeqCst) + 1;
                    let profile = w.last_profile.clone();
                    let _ = event_sender.send(SyncEvent::RegionMeshesReady {
                        region_chunks: rc,
                        regions,
                        is_full_sync: false,
                        generation: gen,
                        profile,
                    });
                }
            }
        } else {
            let _ = w.rebuild_dirty_in_place();
            if let Some(wm) = w.get_world_mesh().cloned() {
                let gen = generation_atomic.fetch_add(1, Ordering::SeqCst) + 1;
                let profile = w.last_profile.clone();
                let _ = event_sender.send(SyncEvent::WorldMeshReady {
                    mesh: wm,
                    generation: gen,
                    profile,
                });
            }
        }
    }
}

#[cfg(test)]
#[path = "../dispatcher_tests.rs"]
mod tests;
