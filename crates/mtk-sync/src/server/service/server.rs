use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use glam::IVec3;
use interprocess::local_socket::traits::Listener as IpcListenerTrait;

use crate::discovery::{
    default_registry_dir, generate_endpoint_id, InstanceMetadata, InstanceRegistrationGuard,
};
use crate::protocol::{CancelReason, Packet, ProtocolError};
use crate::transport_ipc::{bind_ipc_listener, format_ipc_url};

use super::config::{generate_unique_server_uuid, ServerCommand, ServerConfig, ServerEvent};
use super::state::{
    lock_unpoisoned, AuthSettings, ClientHandle, PaletteState, SelectionContext, ServerInner,
};
use super::worker::{run_ipc_client_worker, run_ws_client_worker};

/// The Native Live Sync Server instance (WebSocket and/or local IPC).
pub struct LiveSyncServer {
    pub(super) inner: Arc<ServerInner>,
    /// Serializes `start_ws` / `stop_ws` / `stop` lifecycle transitions.
    lifecycle_lock: std::sync::Mutex<()>,
    /// Mutex so `stop` / `stop_ws` can take `&self`: JNI hands the server out as a shared `Arc`,
    /// and an in-flight call must be able to observe the stopped state without exclusive access.
    ws_listener_thread: std::sync::Mutex<Option<JoinHandle<()>>>,
    ipc_listener_thread: std::sync::Mutex<Option<JoinHandle<()>>>,
    ipc_registration: std::sync::Mutex<Option<InstanceRegistrationGuard>>,
}

fn spawn_ws_listener(
    inner: &Arc<ServerInner>,
    bind_address: &str,
) -> Result<(SocketAddr, JoinHandle<()>), ProtocolError> {
    let listener = TcpListener::bind(bind_address).map_err(|e| {
        ProtocolError::ServerError(format!(
            "Failed to bind WebSocket address '{bind_address}': {e}"
        ))
    })?;

    let local_addr = listener.local_addr().map_err(|e| {
        ProtocolError::ServerError(format!("Failed to query local listener address: {e}"))
    })?;

    listener.set_nonblocking(true).map_err(|e| {
        ProtocolError::ServerError(format!("Failed to set listener non-blocking: {e}"))
    })?;

    *lock_unpoisoned(&inner.local_addr) = Some(local_addr);
    inner.ws_running.store(true, Ordering::Relaxed);

    let inner_clone = Arc::clone(inner);
    let ws_thread = thread::spawn(move || {
        while inner_clone.is_ws_running() {
            match listener.accept() {
                Ok((stream, addr)) => {
                    let mut clients = lock_unpoisoned(&inner_clone.clients);
                    if clients.len() >= inner_clone.max_connections {
                        drop(stream);
                        continue;
                    }

                    let client_id = inner_clone.next_client_id.fetch_add(1, Ordering::Relaxed);
                    let (tx, rx) = crossbeam_channel::unbounded();
                    clients.insert(
                        client_id,
                        ClientHandle {
                            tx,
                            is_ipc: false,
                            supported_entities: Vec::new(),
                            supported_block_entities: Vec::new(),
                        },
                    );
                    drop(clients);

                    let worker_inner = inner_clone.clone();
                    thread::spawn(move || {
                        run_ws_client_worker(client_id, stream, addr, rx, worker_inner);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    });

    Ok((local_addr, ws_thread))
}

impl LiveSyncServer {
    /// Starts a new native Live Sync server (WebSocket and/or local IPC).
    pub fn start(mut config: ServerConfig) -> Result<Self, ProtocolError> {
        if config.bind_address.is_none() && !config.enable_ipc {
            return Err(ProtocolError::ServerError(
                "Neither bind_address nor enable_ipc is configured".to_string(),
            ));
        }

        if config.server_uuid == [0u8; 16] {
            config.server_uuid = generate_unique_server_uuid();
        }

        let inner = Arc::new(ServerInner::new(&config));
        let mut ws_listener_thread = None;
        let mut ws_bound_str: Option<String> = None;

        if let Some(ref bind_address) = config.bind_address {
            let (local_addr, handle) = spawn_ws_listener(&inner, bind_address)?;
            ws_bound_str = Some(local_addr.to_string());
            ws_listener_thread = Some(handle);
        }

        let mut ipc_listener_thread = None;
        let mut ipc_registration = None;
        if config.enable_ipc {
            let registry_dir = default_registry_dir();
            if let Err(err) = std::fs::create_dir_all(&registry_dir) {
                inner.running.store(false, Ordering::Relaxed);
                inner.ws_running.store(false, Ordering::Relaxed);
                if let Some(h) = ws_listener_thread {
                    let _ = h.join();
                }
                let _ = inner.event_tx.send(ServerEvent::Warning(err.to_string()));
                return Err(ProtocolError::ServerError(format!(
                    "Failed to create IPC registry directory: {err}"
                )));
            }

            let endpoint_id = config
                .ipc_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(crate::transport_ipc::sanitize_endpoint_id)
                .unwrap_or_else(|| generate_endpoint_id(&config.server_uuid));

            let ipc_listener = match bind_ipc_listener(&endpoint_id, &registry_dir) {
                Ok(l) => l,
                Err(err) => {
                    inner.running.store(false, Ordering::Relaxed);
                    inner.ws_running.store(false, Ordering::Relaxed);
                    if let Some(h) = ws_listener_thread {
                        let _ = h.join();
                    }
                    return Err(ProtocolError::ServerError(err));
                }
            };

            let ipc_url = format_ipc_url(&endpoint_id, &registry_dir, true);
            let metadata = config.instance_info.clone().unwrap_or_default();
            let requires_token = config.require_token_on_ipc
                && config
                    .auth_token
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty());

            let guard = match InstanceRegistrationGuard::create(
                &registry_dir,
                &endpoint_id,
                ipc_url.clone(),
                config.server_uuid,
                metadata,
                requires_token,
                ws_bound_str,
            ) {
                Ok(g) => g,
                Err(err) => {
                    inner.running.store(false, Ordering::Relaxed);
                    inner.ws_running.store(false, Ordering::Relaxed);
                    if let Some(h) = ws_listener_thread {
                        let _ = h.join();
                    }
                    return Err(ProtocolError::ServerError(err));
                }
            };

            *lock_unpoisoned(&inner.ipc_url) = Some(ipc_url.clone());
            inner.ipc_running.store(true, Ordering::Relaxed);
            ipc_registration = Some(guard);

            let inner_clone = inner.clone();
            let ipc_thread = thread::spawn(move || {
                while inner_clone.is_ipc_running() {
                    match ipc_listener.accept() {
                        Ok(stream) => {
                            let mut clients = lock_unpoisoned(&inner_clone.clients);
                            if clients.len() >= inner_clone.max_connections {
                                drop(stream);
                                continue;
                            }

                            let client_id =
                                inner_clone.next_client_id.fetch_add(1, Ordering::Relaxed);
                            let (tx, rx) = crossbeam_channel::unbounded();
                            clients.insert(
                                client_id,
                                ClientHandle {
                                    tx,
                                    is_ipc: true,
                                    supported_entities: Vec::new(),
                                    supported_block_entities: Vec::new(),
                                },
                            );
                            drop(clients);

                            let worker_inner = inner_clone.clone();
                            let peer_label = ipc_url.clone();
                            thread::spawn(move || {
                                run_ipc_client_worker(
                                    client_id,
                                    stream,
                                    peer_label,
                                    rx,
                                    worker_inner,
                                );
                            });
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                }
            });
            ipc_listener_thread = Some(ipc_thread);
        }

        Ok(Self {
            inner,
            lifecycle_lock: std::sync::Mutex::new(()),
            ws_listener_thread: std::sync::Mutex::new(ws_listener_thread),
            ipc_listener_thread: std::sync::Mutex::new(ipc_listener_thread),
            ipc_registration: std::sync::Mutex::new(ipc_registration),
        })
    }

    /// Starts or rebinds the WebSocket listener on an already running server without disturbing IPC.
    pub fn start_ws(&self, bind_address: &str) -> Result<(), ProtocolError> {
        let _lifecycle = lock_unpoisoned(&self.lifecycle_lock);
        if !self.is_running() {
            return Err(ProtocolError::ServerError(
                "Server is not running".to_string(),
            ));
        }
        self.stop_ws_locked();
        let (local_addr, handle) = spawn_ws_listener(&self.inner, bind_address)?;
        *lock_unpoisoned(&self.ws_listener_thread) = Some(handle);
        let mut guard = lock_unpoisoned(&self.ipc_registration);
        if let Some(reg) = guard.as_mut() {
            if let Err(err) = reg.update_ws_bind_address(Some(local_addr.to_string())) {
                self.warn(err);
            }
        }
        Ok(())
    }

    /// Stops only the WebSocket listener and WS client sessions while keeping local IPC intact.
    pub fn stop_ws(&self) {
        let _lifecycle = lock_unpoisoned(&self.lifecycle_lock);
        self.stop_ws_locked();
    }

    fn stop_ws_locked(&self) {
        self.inner.ws_running.store(false, Ordering::Relaxed);
        {
            let mut clients = lock_unpoisoned(&self.inner.clients);
            clients.retain(|_, client| {
                if !client.is_ipc {
                    let _ = client.tx.send(ServerCommand::Close);
                    false
                } else {
                    true
                }
            });
        }
        if let Some(handle) = lock_unpoisoned(&self.ws_listener_thread).take() {
            let _ = handle.join();
        }
        *lock_unpoisoned(&self.inner.local_addr) = None;
        let mut guard = lock_unpoisoned(&self.ipc_registration);
        if let Some(reg) = guard.as_mut() {
            if let Err(err) = reg.update_ws_bind_address(None) {
                self.warn(err);
            }
        }
    }

    /// Updates authentication settings dynamically without restarting IPC or WS listeners.
    pub fn update_auth(
        &self,
        auth_token: Option<String>,
        allow_loopback_without_token: bool,
        require_token_on_ipc: bool,
    ) {
        let normalized = auth_token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let requires_ipc_token = require_token_on_ipc && normalized.is_some();
        *lock_unpoisoned(&self.inner.auth) = AuthSettings {
            auth_token: normalized,
            allow_loopback_without_token,
            require_token_on_ipc,
        };
        let mut guard = lock_unpoisoned(&self.ipc_registration);
        if let Some(reg) = guard.as_mut() {
            if let Err(err) = reg.update_requires_token(requires_ipc_token) {
                self.warn(err);
            }
        }
    }

    /// Stops the server, closes all client connections, and terminates listeners.
    pub fn stop(&self) {
        let _lifecycle = lock_unpoisoned(&self.lifecycle_lock);
        self.inner.running.store(false, Ordering::Relaxed);
        self.inner.ipc_running.store(false, Ordering::Relaxed);
        self.inner.ws_running.store(false, Ordering::Relaxed);

        {
            let mut clients = lock_unpoisoned(&self.inner.clients);
            for client in clients.values() {
                let _ = client.tx.send(ServerCommand::Close);
            }
            clients.clear();
        }

        self.inner.epoch.fetch_add(1, Ordering::Relaxed);
        self.inner.sequence.store(0, Ordering::Relaxed);
        *lock_unpoisoned(&self.inner.palette) = PaletteState::default();
        *lock_unpoisoned(&self.inner.selection) = None;
        lock_unpoisoned(&self.inner.entity_map_refs).clear();
        lock_unpoisoned(&self.inner.map_hashes).clear();

        if let Some(handle) = lock_unpoisoned(&self.ws_listener_thread).take() {
            let _ = handle.join();
        }
        if let Some(handle) = lock_unpoisoned(&self.ipc_listener_thread).take() {
            let _ = handle.join();
        }

        // Drop IPC registration after listener exits so the socket file is safely unlinked.
        let _ = lock_unpoisoned(&self.ipc_registration).take();
        *lock_unpoisoned(&self.inner.local_addr) = None;
        *lock_unpoisoned(&self.inner.ipc_url) = None;
    }

    /// Returns whether the server is actively running.
    pub fn is_running(&self) -> bool {
        self.inner.is_running()
    }

    /// Returns whether the local IPC transport is currently active.
    pub fn is_ipc_running(&self) -> bool {
        self.inner.is_ipc_running()
    }

    /// Returns whether the WebSocket transport is currently active.
    pub fn is_ws_running(&self) -> bool {
        self.inner.is_ws_running()
    }

    /// Returns the assigned server instance UUID.
    pub fn server_uuid(&self) -> [u8; 16] {
        self.inner.server_uuid
    }

    /// Returns the number of currently connected clients.
    pub fn client_count(&self) -> usize {
        lock_unpoisoned(&self.inner.clients).len()
    }

    /// Returns the number of currently connected local IPC clients.
    pub fn ipc_client_count(&self) -> usize {
        lock_unpoisoned(&self.inner.clients)
            .values()
            .filter(|c| c.is_ipc)
            .count()
    }

    /// Returns the number of currently connected WebSocket clients.
    pub fn ws_client_count(&self) -> usize {
        lock_unpoisoned(&self.inner.clients)
            .values()
            .filter(|c| !c.is_ipc)
            .count()
    }

    /// Returns the bound local WebSocket socket address, if WebSocket is enabled.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        *lock_unpoisoned(&self.inner.local_addr)
    }

    /// Returns the local IPC URL (e.g. `ipc://mtk-sync-...`), if IPC is enabled.
    pub fn ipc_url(&self) -> Option<String> {
        lock_unpoisoned(&self.inner.ipc_url).clone()
    }

    /// Updates descriptive metadata published in the local IPC discovery manifest.
    pub fn update_instance_metadata(&self, metadata: InstanceMetadata) {
        let mut guard = lock_unpoisoned(&self.ipc_registration);
        if let Some(reg) = guard.as_mut() {
            if let Err(err) = reg.update_metadata(metadata) {
                self.warn(err);
            }
        }
    }

    /// Sets the active selection bounding box.
    pub fn set_selection(&self, min_pos: IVec3, size: IVec3, dimension: String) {
        let mut sel = lock_unpoisoned(&self.inner.selection);
        if let Some(existing) = sel.as_ref() {
            if existing.min_pos == min_pos
                && existing.size == size
                && existing.dimension == dimension
            {
                return;
            }
        }
        *sel = Some(SelectionContext {
            min_pos,
            size,
            dimension,
            state_hash: 0,
        });
        self.inner.sequence.fetch_add(1, Ordering::Relaxed);
    }

    /// Clears the active selection bounding box and broadcasts a Cancel frame.
    pub fn clear_selection(&self) {
        let mut sel = lock_unpoisoned(&self.inner.selection);
        *sel = None;
        let epoch = self.inner.epoch.load(Ordering::Relaxed);
        let cancel_pkt = Packet::Cancel {
            epoch,
            snapshot_uuid: [0u8; 16],
            reason: CancelReason::SelectionChanged,
        };
        if let Err(err) = self.broadcast_packet(&cancel_pkt) {
            self.warn(format!("failed to encode Cancel packet: {err}"));
        }
    }

    /// Reports a non-fatal server-side problem to the host event stream.
    fn warn(&self, message: String) {
        let _ = self.inner.event_tx.send(ServerEvent::Warning(message));
    }
}

impl Drop for LiveSyncServer {
    fn drop(&mut self) {
        self.stop();
    }
}
