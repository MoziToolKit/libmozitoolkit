//! # Live Sync Python Bindings (RFC v3.1 / v3.2)
//!
//! Provides `LiveSyncSession` (client) and `LiveSyncServer` (authoritative server) to Python callers.

pub mod client;
pub mod server;

pub(crate) use client::PyLiveSyncSession;
pub(crate) use server::{discover_local_sync_instances, PyLiveSyncServer};
