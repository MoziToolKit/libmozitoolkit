//! Protocol v5/v6 static entity and filled-map packet handlers for [`LiveSyncSession`].

use std::sync::{Arc, RwLock};
use std::time::Instant;

use crossbeam_channel::Sender;
use glam::IVec3;
use mtk_voxel::VoxelWorld;

use super::dispatcher::lock_world_write;
use super::handlers_delta::{advance_sequence, SeqOutcome};
use super::state::{SessionState, SyncLifecycle};
use super::watchdog::{abort_baseline, send_resync_request};
use crate::client::ClientCommand;
use crate::protocol::{Packet, ResyncReason};
use crate::SyncEvent;

pub(crate) fn handle_delta_static_entities(
    packet: Packet,
    bytes_len: usize,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
) {
    let (epoch, seq_id) = match &packet {
        Packet::DeltaStaticEntities { epoch, seq_id, .. } => (*epoch, *seq_id),
        _ => return,
    };
    if epoch != state.epoch {
        return;
    }
    if state.lifecycle != SyncLifecycle::Live {
        if state.staging.push(seq_id, packet, bytes_len).is_err() {
            abort_baseline(
                state,
                cmd_sender,
                event_sender,
                ResyncReason::StateHashMismatch,
                "Delta staging buffer overflow; requesting a fresh snapshot...",
            );
        }
        return;
    }
    let (upserts, removals) = match packet {
        Packet::DeltaStaticEntities {
            upserts, removals, ..
        } => (upserts, removals),
        _ => return,
    };
    match advance_sequence(state, seq_id) {
        SeqOutcome::Contiguous | SeqOutcome::Duplicate => {
            let change_count = upserts.len() + removals.len();
            let affected =
                apply_static_entity_delta_to_world(&upserts, &removals, state, world, true);
            if !affected.is_empty() {
                let _ = event_sender.send(SyncEvent::DeltaApplied {
                    change_count,
                    affected_sections: affected,
                });
            }
        }
        SeqOutcome::Gap { expected } => {
            state.awaiting_baseline();
            send_resync_request(
                state,
                cmd_sender,
                event_sender,
                ResyncReason::SequenceGap,
                &format!(
                    "Static entity delta sequence gap (expected {}, got {}); resynchronizing...",
                    expected, seq_id
                ),
            );
        }
    }
}

pub(crate) fn apply_static_entity_delta_to_world(
    upserts: &[mtk_model::StaticEntityData],
    removals: &[String],
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    mark_dirty: bool,
) -> Vec<IVec3> {
    let mut affected = Vec::new();
    {
        let mut w = lock_world_write(world);
        let record_uuid_sections =
            |storage: &mtk_voxel_storage::VoxelStorage, uuid: &str, affected: &mut Vec<IVec3>| {
                for (&coord, sec) in &storage.sections {
                    if sec
                        .static_entities
                        .iter()
                        .any(|e| e.entity_uuid.as_deref() == Some(uuid))
                        && !affected.contains(&coord)
                    {
                        affected.push(coord);
                    }
                }
            };
        for uuid in removals {
            record_uuid_sections(&w.storage, uuid, &mut affected);
            w.storage.remove_static_entity_by_uuid(uuid);
        }
        for se in upserts {
            if let Some(ref uuid) = se.entity_uuid {
                record_uuid_sections(&w.storage, uuid, &mut affected);
            }
            let sec_coord = IVec3::new(
                se.block_pos[0].div_euclid(16),
                se.block_pos[1].div_euclid(16),
                se.block_pos[2].div_euclid(16),
            );
            if !affected.contains(&sec_coord) {
                affected.push(sec_coord);
            }
            w.storage.upsert_static_entity(se.clone());
        }
    }
    if mark_dirty && !affected.is_empty() {
        let now = Instant::now();
        if state.dirty_since.is_none() {
            state.dirty_since = Some(now);
        }
        state.last_delta_at = Some(now);
        state.pending_dirty_rebuild = true;
        state.last_progress_at = now;
    }
    affected
}

/// Applies Protocol v6 `Packet::MapData` (128×128 packed vanilla `MapColor` indices).
///
/// Decodes each map into RGBA8 via `mtk_core::decode_map_colors_to_rgba`. When a baseline
/// snapshot is still being assembled, buffers the maps inside `BaselineAssembler` so they are
/// present on the initial mesh pass; otherwise updates `VoxelWorld.storage` in place and marks
/// every section containing an `ItemFrame` referencing that `map_id` dirty.
pub(crate) fn handle_map_data(
    epoch: u64,
    maps: Vec<(i32, Vec<u8>)>,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    event_sender: &Sender<SyncEvent>,
) {
    if epoch != state.epoch || maps.is_empty() {
        return;
    }

    let decoded: Vec<(i32, Vec<u8>)> = maps
        .into_iter()
        .map(|(map_id, colors)| (map_id, mtk_core::decode_map_colors_to_rgba(&colors)))
        .collect();

    if let Some(assembler) = state.assembler.as_mut() {
        for (map_id, rgba) in decoded {
            assembler.filled_maps.insert(map_id, rgba);
        }
        return;
    }

    let change_count = decoded.len();
    let mut affected = Vec::new();
    {
        let mut w = lock_world_write(world);
        for (map_id, rgba) in decoded {
            w.storage.set_filled_map(map_id, rgba);
            for (&coord, sec) in &w.storage.sections {
                let refs_map = sec.static_entities.iter().any(|se| {
                    matches!(
                        &se.kind,
                        mtk_model::StaticEntityKind::ItemFrame {
                            item: Some(item), ..
                        } if item.map_id == Some(map_id)
                    )
                });
                if refs_map && !affected.contains(&coord) {
                    affected.push(coord);
                }
            }
        }
        for &coord in &affected {
            w.storage.dirty_sections.insert(coord);
        }
    }

    if !affected.is_empty() {
        let now = Instant::now();
        if state.dirty_since.is_none() {
            state.dirty_since = Some(now);
        }
        state.last_delta_at = Some(now);
        state.pending_dirty_rebuild = true;
        state.last_progress_at = now;
        let _ = event_sender.send(SyncEvent::DeltaApplied {
            change_count,
            affected_sections: affected,
        });
    }
}
