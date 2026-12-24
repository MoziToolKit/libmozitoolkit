// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![deny(unsafe_code)]
//! # mtk-sync
//!
//! **mtk-sync** provides native WebSocket Live Sync client implementations,
//! authoritative baseline/delta stream encoders, binary network protocol codecs,
//! and session lifecycle controllers for libmtk (RFC v3.1 / v3.2).
//!
//! It connects directly to Minecraft streaming servers or acts as an authoritative
//! stream transmitter, deserializes and serializes block delta changes,
//! and synchronizes chunk data into `mtk-voxel` storage containers with zero-copy handoff.

mod client;
mod discovery;
pub mod protocol;
pub mod server;
mod transport_ipc;

#[doc(hidden)]
pub mod unstable {
    pub mod testing {
        pub use crate::client::session::{check_debounced_remesh, SessionState};
    }
}

pub use client::{
    normalize_stream_progress, BaselineAssembler, LiveSyncSession, SyncEvent, SyncLifecycle,
};
pub use discovery::{discover_local_instances, InstanceMetadata, LocalSyncInstance};
pub use protocol::{
    compute_delta_batch_hash, compute_sparse_state_hash_from_raw, decode_packet,
    direction_to_facing_byte, encode_packet, facing_byte_to_direction, format_uuid,
    parse_uuid_bytes, voxel_index_to_relative_coords, DeltaChangeEntry, Opcode, Packet, QuartGrid,
    SyncDecision, PROTOCOL_MAGIC, PROTOCOL_VERSION,
};
pub use server::{
    decide_handshake, encode_baseline_from_raw, encode_baseline_from_storage, encode_delta_op,
    BaselineEncoderConfig, BaselineStream, HandshakeContext, HandshakeResult, LiveSyncServer,
    ServerConfig, ServerEvent, DEFAULT_WS_BIND_ADDR, DEFAULT_WS_PORT,
};
