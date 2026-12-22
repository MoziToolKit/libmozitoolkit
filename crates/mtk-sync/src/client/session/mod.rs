//! # Live Sync Session Controller (RFC v3.1)
//!
//! Provides the primary high-level entrypoint for WebSocket connection,
//! event queue polling, VoxelWorld synchronization, and DNA mesh handoff.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender};
use mtk_core::MeshData;
use mtk_cull::FaceCuller;
use mtk_model::BakedModelDatabase;
use mtk_voxel::{MesherConfig, VoxelWorld};
use mtk_voxel_storage::{VoxelError, VoxelPointCloud, VoxelStorage};

use crate::client::{ClientCommand, SyncClient};
use crate::SyncEvent;

pub mod assembler;
pub use assembler::BaselineAssembler;
mod connection;
mod dispatcher;
mod handlers_baseline;
mod handlers_control;
mod handlers_delta;
mod handlers_entities;
mod hello;
mod staging;
mod state;
mod watchdog;

#[cfg(test)]
mod tests;

pub use dispatcher::check_debounced_remesh;
pub use state::SessionState;
pub use state::SyncLifecycle;

/// High-level Live Sync Session managing WebSocket streaming, VoxelWorld scene synchronization, and event queues.
pub struct LiveSyncSession {
    /// In-memory 3D Voxel World scene engine managing storage, meshing, and cache.
    pub world: Arc<RwLock<VoxelWorld>>,

    client: Option<SyncClient>,
    event_sender: Sender<SyncEvent>,
    event_receiver: Receiver<SyncEvent>,

    worker_running: Arc<AtomicBool>,
    is_connected: Arc<AtomicBool>,
    status: Arc<RwLock<String>>,
    worker_handle: Option<JoinHandle<()>>,
    generation: Arc<AtomicU64>,
    state: Arc<Mutex<SessionState>>,
    cmd_sender: Option<Sender<ClientCommand>>,
    /// Shared secret sent in every HELLO (RFC v3.1 §4.1, trimmed).
    auth_token: String,
    /// Active macro-chunk region granularity (`0` = Unified, `>= 1` = R x R chunks).
    region_chunks: Arc<AtomicI32>,
}

impl LiveSyncSession {
    /// Creates a new `LiveSyncSession` with an always-unified world mesh.
    pub fn new(
        config: Option<MesherConfig>,
        culler: Option<FaceCuller>,
        model_db: Option<Arc<BakedModelDatabase>>,
    ) -> Self {
        let (event_sender, event_receiver) = crossbeam_channel::unbounded::<SyncEvent>();
        // The live-sync client is a host: it owns the runtime block-entity textures (player-head
        // skins, banners) and injects them, because `mtk-voxel` must not.
        let mut world = VoxelWorld::new(config, culler, model_db);
        world.set_block_entity_textures(Some(Box::new(
            mtk_block_entity_textures::BlockEntityTextures::default(),
        )));

        let state = SessionState::new();
        let region_chunks = Arc::clone(&state.region_chunks);

        Self {
            world: Arc::new(RwLock::new(world)),
            client: None,
            event_sender,
            event_receiver,
            worker_running: Arc::new(AtomicBool::new(false)),
            is_connected: Arc::new(AtomicBool::new(false)),
            status: Arc::new(RwLock::new("DISCONNECTED".to_string())),
            worker_handle: None,
            generation: Arc::new(AtomicU64::new(1)),
            state: Arc::new(Mutex::new(state)),
            cmd_sender: None,
            auth_token: String::new(),
            region_chunks,
        }
    }

    /// Sets the active macro-chunk region granularity (`0` = Unified single mesh, `>= 1` = R x R chunks).
    pub fn set_region_chunks(&self, region_chunks: i32) {
        self.region_chunks
            .store(region_chunks.max(0), Ordering::Relaxed);
    }

    /// Returns the active macro-chunk region granularity (`0` = Unified single mesh).
    pub fn region_chunks(&self) -> i32 {
        self.region_chunks.load(Ordering::Relaxed)
    }

    /// Returns the configured origin anchor on the underlying `VoxelWorld`.
    pub fn origin_anchor(&self) -> mtk_voxel_storage::OriginAnchor {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.origin_anchor()
    }

    /// Resolves the active origin anchor in Minecraft world coordinates `[x, y, z]`.
    pub fn resolved_origin_anchor(&self) -> [f32; 3] {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.resolved_origin_anchor()
    }

    /// Updates the origin anchor on the underlying `VoxelWorld`.
    /// Returns `true` if the resolved anchor coordinate changed.
    pub fn set_origin_anchor(&self, anchor: mtk_voxel_storage::OriginAnchor) -> bool {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        w.set_origin_anchor(anchor)
    }

    /// Re-meshes all non-empty sections into the section cache without assembling a unified mesh.
    pub fn rebuild_sections_only(&self) -> usize {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        w.rebuild_sections_only(None).unwrap_or(0)
    }

    /// Clears cached section meshes so subsequent `start_region_stream` calls run in rolling mode.
    pub fn clear_section_mesh_cache(&self) {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        w.clear_section_mesh_cache();
    }

    /// Lists all active `(rx, rz)` region coordinates in the current Live Sync world.
    pub fn active_regions(
        &self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
    ) -> Result<Vec<(i32, i32)>, VoxelError> {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.active_regions(region_chunks, center_chunk)
    }

    /// Assembles a single `(rx, rz)` region mesh from the Live Sync section cache.
    pub fn assemble_region(
        &self,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> Result<Option<MeshData>, VoxelError> {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.assemble_region(rx, rz, region_chunks)
    }

    /// Extracts the companion `VoxelPointCloud` for a single `(rx, rz)` region.
    pub fn extract_region_point_cloud(
        &self,
        rx: i32,
        rz: i32,
        region_chunks: i32,
    ) -> Result<VoxelPointCloud, VoxelError> {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.extract_region_point_cloud(rx, rz, region_chunks)
    }

    /// Starts a bounded-backpressure progressive region stream over the current Live Sync world.
    pub fn start_region_stream(
        &self,
        region_chunks: i32,
        center_chunk: Option<(i32, i32)>,
        include_point_cloud: bool,
        buffer_capacity: usize,
    ) -> Result<mtk_voxel::RegionStreamTask, VoxelError> {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        w.start_region_stream(
            region_chunks,
            center_chunk,
            include_point_cloud,
            buffer_capacity,
        )
    }

    /// Sets the shared secret attached to every HELLO handshake (RFC v3.1 §4.1).
    ///
    /// The token is trimmed to match the Yefira configuration parser. An empty
    /// token is valid for loopback-only servers; token-protected servers reject
    /// the connection with `REJECTED("Authentication failed")`.
    pub fn set_auth_token(&mut self, token: impl Into<String>) {
        self.auth_token = token.into().trim().to_string();
    }

    /// Returns the currently configured HELLO auth token (trimmed).
    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    /// Sets or replaces the baked model database.
    pub fn set_model_db(&mut self, model_db: Option<Arc<BakedModelDatabase>>) {
        self.world
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_model_db(model_db);
    }

    /// Clears the cached section meshes and unified world mesh on the underlying VoxelWorld.
    pub fn clear_cache(&self) {
        self.world
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear_cache();
    }

    /// Sets or updates the active mesher configuration on the underlying VoxelWorld.
    pub fn set_config(&self, config: MesherConfig) {
        self.world
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_config(config);
    }

    /// Hot-reloads mesher configuration and model database on the underlying VoxelWorld.
    pub fn hot_reload(
        &self,
        config: Option<MesherConfig>,
        model_db: Option<Arc<BakedModelDatabase>>,
    ) {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        if let Some(cfg) = config {
            w.set_config(cfg);
        }
        if let Some(db) = model_db {
            w.set_model_db(Some(db));
        }
        w.clear_cache();
    }

    /// Returns whether the background sync session worker is actively running.
    pub fn is_active(&self) -> bool {
        self.worker_running.load(Ordering::SeqCst)
    }

    /// Returns whether the session is actively connected to the server.
    pub fn is_connected(&self) -> bool {
        self.is_connected.load(Ordering::SeqCst)
    }

    /// Returns the current connection status string ("CONNECTED", "CONNECTING...", "DISCONNECTED", etc.).
    pub fn status(&self) -> String {
        self.status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns current client generation ID.
    pub fn client_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Returns current session sequence number.
    pub fn current_sequence(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sequence
    }

    /// Returns current server epoch.
    pub fn current_epoch(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).epoch
    }

    /// Returns the last server-confirmed canonical world state hash.
    pub fn current_state_hash(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .current_state_hash
    }

    /// Returns the server instance UUID as a 32-character lowercase hex string.
    pub fn server_uuid_hex(&self) -> String {
        let uuid = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .server_uuid;
        uuid.iter().map(|b| format!("{:02x}", b)).collect()
    }

    /// Returns current session lifecycle.
    pub fn lifecycle(&self) -> SyncLifecycle {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .lifecycle
    }

    /// Meshes the entire active VoxelStorage volume and returns a unified `MeshData`.
    pub fn get_world_mesh(&self) -> MeshData {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        let _ = w.rebuild_all();
        w.get_world_mesh().cloned().unwrap_or_default()
    }

    /// Execution profile of the most recent rebuild operation, if any.
    pub fn last_profile(&self) -> Option<mtk_core::ExecutionProfile> {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.last_profile.clone()
    }

    /// Returns all active dynamic entity atlas chunk buffers owned as (chunk_id -> Vec<u8>).
    pub fn dynamic_entity_atlases(&self) -> std::collections::HashMap<u16, Vec<u8>> {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.dynamic_entity_atlases_owned()
    }

    /// Returns dynamic entity atlases if any dynamic entity chunk is referenced by the world geometry.
    pub fn dynamic_entity_atlases_if_used(
        &self,
    ) -> Option<std::collections::HashMap<u16, Vec<u8>>> {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        if w.has_dynamic_entity_chunks() {
            Some(w.dynamic_entity_atlases_owned())
        } else {
            None
        }
    }

    /// Returns dynamic entity slot allocations `key -> (chunk_id, slot_idx)`.
    pub fn dynamic_entity_slots(&self) -> std::collections::HashMap<String, (u16, u16)> {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.dynamic_entity_slots()
    }

    /// Returns dynamic entity atlases and slot mapping if any dynamic entity chunk is referenced by world geometry.
    pub fn dynamic_entity_atlases_and_slots_if_used(
        &self,
    ) -> (
        Option<std::collections::HashMap<u16, Vec<u8>>>,
        Option<std::collections::HashMap<String, (u16, u16)>>,
    ) {
        let w = self.world.read().unwrap_or_else(|e| e.into_inner());
        w.dynamic_entity_atlases_if_used()
    }

    /// Sets the on-disk cache directory for downloaded player skins.
    pub fn set_skin_cache_dir(&self, cache_dir: Option<std::path::PathBuf>) {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        w.set_skin_cache_dir(cache_dir);
    }

    /// Enables or disables outbound network requests for block-entity textures.
    pub fn set_allow_network(&self, allow_network: bool) {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        w.set_allow_network(allow_network);
    }

    /// Returns a snapshot clone of the in-memory voxel storage.
    pub fn get_storage(&self) -> VoxelStorage {
        self.world
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .storage
            .clone()
    }

    /// Restores voxel storage from an unculled point cloud without re-meshing.
    pub fn load_from_point_cloud(&self, point_cloud: &mtk_voxel_storage::VoxelPointCloud) {
        let mut w = self.world.write().unwrap_or_else(|e| e.into_inner());
        w.load_from_point_cloud(point_cloud);
    }

    /// Polls all pending synchronization events from the background Rust engine (non-blocking).
    pub fn poll_events(&self) -> Vec<SyncEvent> {
        let mut events = Vec::new();
        while let Ok(evt) = self.event_receiver.try_recv() {
            events.push(evt);
        }
        events
    }

    /// Polls events and collapses multiple `WorldMeshReady` payloads to the newest generation.
    ///
    /// Hosts that cannot render every intermediate mesh (Blender main-thread timers,
    /// C4D message pumps) should use this to avoid queue choke and wasted DNA copies.
    /// Non-mesh events keep their arrival order; the newest mesh is appended last.
    pub fn poll_events_coalesced(&self) -> Vec<SyncEvent> {
        let events = self.poll_events();
        let mut latest_mesh: Option<(u64, MeshData, Option<mtk_core::ExecutionProfile>)> = None;
        let mut coalesced_regions: Option<(
            i32,
            bool,
            u64,
            BTreeMap<(i32, i32), Option<MeshData>>,
            Option<mtk_core::ExecutionProfile>,
        )> = None;
        let mut out = Vec::with_capacity(events.len());
        for event in events {
            match event {
                SyncEvent::WorldMeshReady {
                    mesh,
                    generation,
                    profile,
                } => {
                    let should_replace = latest_mesh
                        .as_ref()
                        .map(|(current, _, _)| generation >= *current)
                        .unwrap_or(true);
                    if should_replace {
                        latest_mesh = Some((generation, mesh, profile));
                    }
                }
                SyncEvent::RegionMeshesReady {
                    region_chunks,
                    regions,
                    is_full_sync,
                    generation,
                    profile,
                } => match coalesced_regions.as_mut() {
                    Some((cur_rc, cur_full, cur_gen, map, cur_profile))
                        if *cur_rc == region_chunks =>
                    {
                        if is_full_sync {
                            map.clear();
                            *cur_full = true;
                        }
                        for (coord, mesh_opt) in regions {
                            map.insert(coord, mesh_opt);
                        }
                        if generation >= *cur_gen {
                            *cur_gen = generation;
                            *cur_profile = profile;
                        }
                    }
                    _ => {
                        let mut map = BTreeMap::new();
                        for (coord, mesh_opt) in regions {
                            map.insert(coord, mesh_opt);
                        }
                        coalesced_regions =
                            Some((region_chunks, is_full_sync, generation, map, profile));
                    }
                },
                other => out.push(other),
            }
        }
        if let Some((generation, mesh, profile)) = latest_mesh {
            out.push(SyncEvent::WorldMeshReady {
                mesh,
                generation,
                profile,
            });
        }
        if let Some((region_chunks, is_full_sync, generation, map, profile)) = coalesced_regions {
            out.push(SyncEvent::RegionMeshesReady {
                region_chunks,
                regions: map.into_iter().collect(),
                is_full_sync,
                generation,
                profile,
            });
        }
        out
    }
}

impl Drop for LiveSyncSession {
    fn drop(&mut self) {
        self.stop();
    }
}
