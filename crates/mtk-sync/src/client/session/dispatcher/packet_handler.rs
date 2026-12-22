use std::sync::atomic::AtomicU64;
use std::sync::{Arc, RwLock};

use crossbeam_channel::Sender;
use mtk_voxel::VoxelWorld;

use super::super::state::SessionState;
use crate::client::ClientCommand;
use crate::protocol::Packet;
use crate::SyncEvent;

/// Dispatches an individual packet against the session state machine.
pub(crate) fn handle_packet(
    packet: Packet,
    bytes_len: usize,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
    generation_atomic: &Arc<AtomicU64>,
) {
    match packet {
        Packet::Welcome {
            server_uuid,
            epoch,
            server_seq,
            current_min,
            current_size,
            current_state_hash,
            decision,
            message_or_dimension,
            ..
        } => {
            super::super::handlers_control::handle_welcome(
                server_uuid,
                epoch,
                server_seq,
                current_min,
                current_size,
                current_state_hash,
                decision,
                message_or_dimension,
                state,
                world,
                event_sender,
            );
        }
        ref begin @ Packet::BaselineBegin {
            epoch,
            snapshot_uuid,
            snapshot_seq,
            min_pos,
            size,
            state_hash,
            ref block_palette,
            total_chunks,
            ..
        } => {
            super::super::handlers_baseline::handle_baseline_begin(
                begin,
                epoch,
                snapshot_uuid,
                snapshot_seq,
                min_pos,
                size,
                state_hash,
                block_palette,
                total_chunks,
                state,
                cmd_sender,
                event_sender,
            );
        }
        ref chunk @ Packet::BaselineChunk {
            epoch,
            snapshot_uuid,
            chunk_index,
            total_chunks,
            ..
        } => {
            super::super::handlers_baseline::handle_baseline_chunk(
                chunk,
                epoch,
                snapshot_uuid,
                chunk_index,
                total_chunks,
                state,
                cmd_sender,
                event_sender,
            );
        }
        Packet::BaselineBlockEntities {
            epoch,
            snapshot_uuid,
            entities,
        } => {
            super::super::handlers_baseline::handle_baseline_block_entities(
                epoch,
                snapshot_uuid,
                entities,
                state,
            );
        }
        Packet::BaselineStaticEntities {
            epoch,
            snapshot_uuid,
            entities,
        } => {
            super::super::handlers_baseline::handle_baseline_static_entities(
                epoch,
                snapshot_uuid,
                entities,
                state,
                world,
                event_sender,
            );
        }
        ref end @ Packet::BaselineEnd {
            epoch,
            snapshot_uuid,
            snapshot_seq,
            total_chunks_sent,
            ..
        } => {
            super::super::handlers_baseline::handle_baseline_end(
                end,
                epoch,
                snapshot_uuid,
                snapshot_seq,
                total_chunks_sent,
                state,
                world,
                cmd_sender,
                event_sender,
                generation_atomic,
            );
        }
        packet @ Packet::DeltaOp { .. } => {
            super::super::handlers_delta::handle_delta_blocks(
                packet,
                bytes_len,
                state,
                world,
                cmd_sender,
                event_sender,
            );
        }
        packet @ Packet::PaletteUpdate { .. } => {
            super::super::handlers_delta::handle_palette_update(
                packet,
                bytes_len,
                state,
                cmd_sender,
                event_sender,
            );
        }
        packet @ Packet::DeltaBlockEntity { .. } => {
            super::super::handlers_delta::handle_delta_block_entity(
                packet,
                bytes_len,
                state,
                world,
                cmd_sender,
                event_sender,
            );
        }
        packet @ Packet::DeltaStaticEntities { .. } => {
            super::super::handlers_entities::handle_delta_static_entities(
                packet,
                bytes_len,
                state,
                world,
                cmd_sender,
                event_sender,
            );
        }
        Packet::MapData { epoch, maps } => {
            super::super::handlers_entities::handle_map_data(
                epoch,
                maps,
                state,
                world,
                event_sender,
            );
        }
        Packet::Cancel { reason, .. } => {
            super::super::handlers_control::handle_cancel(reason, state, event_sender);
        }
        Packet::Ping { timestamp } => {
            if let Err(err) = super::super::handlers_control::handle_ping(timestamp, cmd_sender) {
                let _ =
                    event_sender.send(SyncEvent::Warning(format!("failed to encode PONG: {err}")));
            }
        }
        Packet::Error { message, .. } => {
            super::super::handlers_control::handle_error(message, state, event_sender);
        }
        _ => {}
    }
}
