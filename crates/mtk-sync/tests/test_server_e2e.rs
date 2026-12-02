//! End-to-end integration tests for native LiveSyncServer and LiveSyncSession.

#[path = "server_e2e/ws_and_auth.rs"]
mod ws_and_auth;

#[path = "server_e2e/ipc_and_lifecycle.rs"]
mod ipc_and_lifecycle;

#[path = "server_e2e/reconnect_and_entities.rs"]
mod reconnect_and_entities;
