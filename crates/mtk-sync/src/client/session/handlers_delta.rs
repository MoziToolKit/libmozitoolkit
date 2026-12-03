use std::collections::HashMap;
use std::sync::Arc;
use std::sync::RwLock;
use std::time::Instant;

use crossbeam_channel::Sender;
use glam::IVec3;
use mtk_voxel::VoxelWorld;

use super::dispatcher::lock_world_write;
use super::state::{SessionState, SyncLifecycle};
use super::watchdog::{abort_baseline, send_resync_request};
use crate::client::ClientCommand;
use crate::protocol::{DeltaChangeEntry, Packet, ResyncReason};
use crate::SyncEvent;

pub(crate) fn handle_delta_blocks(
    packet: Packet,
    bytes_len: usize,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
) {
    let (epoch, seq_id) = match &packet {
        Packet::DeltaOp { epoch, seq_id, .. } => (*epoch, *seq_id),
        _ => return,
    };

    if epoch != state.epoch {
        return;
    }

    // Deltas that arrive while a baseline is being assembled/validated or
    // while the world mesh is being built must be staged, never dropped.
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

    let changes = match packet {
        Packet::DeltaOp { changes, .. } => changes,
        _ => return,
    };

    match advance_sequence(state, seq_id) {
        SeqOutcome::Contiguous | SeqOutcome::Duplicate => {
            let (affected, rejected) = apply_delta_entries_to_world(
                &changes,
                &state.palette_map,
                world,
                state.min_pos,
                state.size,
            );
            if rejected > 0 {
                let _ = event_sender.send(SyncEvent::Warning(format!(
                    "Dropped {rejected} delta entries outside the selection ({}x{}x{} at {}, {}, {})",
                    state.size.x, state.size.y, state.size.z, state.min_pos.x, state.min_pos.y,
                    state.min_pos.z
                )));
            }
            if state.dirty_since.is_none() {
                state.dirty_since = Some(Instant::now());
            }
            state.last_delta_at = Some(Instant::now());
            state.pending_dirty_rebuild = true;
            state.last_progress_at = Instant::now();
            let _ = event_sender.send(SyncEvent::DeltaApplied {
                change_count: changes.len(),
                affected_sections: affected,
            });
        }
        SeqOutcome::Gap { expected } => {
            // Recover from a clean snapshot instead of silently diverging from the server.
            state.awaiting_baseline();
            send_resync_request(
                state,
                cmd_sender,
                event_sender,
                ResyncReason::SequenceGap,
                &format!(
                    "Delta sequence gap (expected {}, got {}); resynchronizing...",
                    expected, seq_id
                ),
            );
        }
    }
}

pub(crate) fn handle_palette_update(
    packet: Packet,
    bytes_len: usize,
    state: &mut SessionState,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
) {
    let (epoch, seq_id) = match &packet {
        Packet::PaletteUpdate { epoch, seq_id, .. } => (*epoch, *seq_id),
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

    let (new_revision, entries) = match packet {
        Packet::PaletteUpdate {
            new_revision,
            entries,
            ..
        } => (new_revision, entries),
        _ => return,
    };

    // The palette payload is self-describing (id -> name) and additive, so a replay is harmless.
    // The sequence still has to move, otherwise the next delta reads as a gap.
    match advance_sequence(state, seq_id) {
        SeqOutcome::Contiguous | SeqOutcome::Duplicate => {
            state.palette_revision = new_revision;
            for (id, str_val) in entries {
                state.palette_map.insert(id, str_val);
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
                    "Palette update sequence gap (expected {}, got {}); resynchronizing...",
                    expected, seq_id
                ),
            );
        }
    }
}

pub(crate) fn handle_delta_block_entity(
    packet: Packet,
    bytes_len: usize,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
) {
    let (epoch, seq_id) = match &packet {
        Packet::DeltaBlockEntity { epoch, seq_id, .. } => (*epoch, *seq_id),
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

    let (rel_pos, entity) = match packet {
        Packet::DeltaBlockEntity {
            rel_pos, entity, ..
        } => (rel_pos, entity),
        _ => return,
    };

    match advance_sequence(state, seq_id) {
        SeqOutcome::Contiguous | SeqOutcome::Duplicate => {}
        SeqOutcome::Gap { expected } => {
            state.awaiting_baseline();
            send_resync_request(
                state,
                cmd_sender,
                event_sender,
                ResyncReason::SequenceGap,
                &format!(
                    "Block entity sequence gap (expected {}, got {}); resynchronizing...",
                    expected, seq_id
                ),
            );
            return;
        }
    }
    apply_block_entity_to_world(rel_pos, &entity, state, world, true);
}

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

fn apply_static_entity_delta_to_world(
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
            |storage: &mtk_voxel::VoxelStorage, uuid: &str, affected: &mut Vec<IVec3>| {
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

fn apply_block_entity_to_world(
    rel_pos: IVec3,
    entity: &Option<mtk_model::BlockEntityData>,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    mark_dirty: bool,
) {
    if rel_pos.x < 0
        || rel_pos.x >= state.size.x
        || rel_pos.y < 0
        || rel_pos.y >= state.size.y
        || rel_pos.z < 0
        || rel_pos.z >= state.size.z
    {
        return;
    }
    let wx = state.min_pos.x + rel_pos.x;
    let wy = state.min_pos.y + rel_pos.y;
    let wz = state.min_pos.z + rel_pos.z;
    let sec_coord = IVec3::new(wx >> 4, wy >> 4, wz >> 4);
    let mut w = lock_world_write(world);
    if let Some(sec) = w.storage.sections.get_mut(&sec_coord) {
        let blx = (wx & 15) as usize;
        let bly = (wy & 15) as usize;
        let blz = (wz & 15) as usize;
        let local_idx = mtk_voxel::block_index(blx, bly, blz) as u16;
        sec.set_block_entity(local_idx, entity.clone());
        w.storage.dirty_sections.insert(sec_coord);
        if mark_dirty {
            let now = Instant::now();
            if state.dirty_since.is_none() {
                state.dirty_since = Some(now);
            }
            state.last_delta_at = Some(now);
            state.pending_dirty_rebuild = true;
        }
    }
}

pub(crate) fn apply_staged_packet(
    pkt: Packet,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    event_sender: &Sender<SyncEvent>,
    mark_dirty: bool,
) {
    match pkt {
        Packet::DeltaOp {
            seq_id, changes, ..
        } => {
            state.sequence = seq_id;
            let (_, rejected) = apply_delta_entries_to_world(
                &changes,
                &state.palette_map,
                world,
                state.min_pos,
                state.size,
            );
            if rejected > 0 {
                let _ = event_sender.send(SyncEvent::Warning(format!(
                    "Dropped {rejected} staged delta entries outside the selection"
                )));
            }
            if mark_dirty {
                let now = Instant::now();
                if state.dirty_since.is_none() {
                    state.dirty_since = Some(now);
                }
                state.last_delta_at = Some(now);
                state.pending_dirty_rebuild = true;
            }
        }
        Packet::PaletteUpdate {
            seq_id,
            new_revision,
            entries,
            ..
        } => {
            state.sequence = seq_id;
            state.palette_revision = new_revision;
            for (id, str_val) in entries {
                state.palette_map.insert(id, str_val);
            }
        }
        Packet::DeltaBlockEntity {
            seq_id,
            rel_pos,
            entity,
            ..
        } => {
            state.sequence = seq_id;
            apply_block_entity_to_world(rel_pos, &entity, state, world, mark_dirty);
        }
        Packet::DeltaStaticEntities {
            seq_id,
            upserts,
            removals,
            ..
        } => {
            state.sequence = seq_id;
            apply_static_entity_delta_to_world(&upserts, &removals, state, world, mark_dirty);
        }
        _ => {}
    }
}

/// Applies a list of delta entries into VoxelWorld storage.
///
/// Returns the touched sections plus the number of entries rejected for landing outside the
/// selection. `rel_pos` comes straight off the wire, so it must be range checked before it is
/// added to a world coordinate: an out-of-range value overflows `min_pos + rel_pos` and used to
/// panic the session worker thread, wedging the client in `ReceivingBaseline` forever.
pub(crate) fn apply_delta_entries_to_world(
    changes: &[DeltaChangeEntry],
    palette_map: &HashMap<u16, String>,
    world: &Arc<RwLock<VoxelWorld>>,
    min_pos: IVec3,
    size: IVec3,
) -> (Vec<IVec3>, usize) {
    let mut string_changes: Vec<(i32, i32, i32, &str)> = Vec::with_capacity(changes.len());
    let mut rejected = 0usize;
    for entry in changes {
        let rel = entry.rel_pos;
        let inside = rel.x >= 0
            && rel.y >= 0
            && rel.z >= 0
            && rel.x < size.x
            && rel.y < size.y
            && rel.z < size.z;
        if !inside {
            rejected += 1;
            continue;
        }
        let abs_x = min_pos.x + rel.x;
        let abs_y = min_pos.y + rel.y;
        let abs_z = min_pos.z + rel.z;
        let state_str = palette_map
            .get(&entry.state_id)
            .map(|s| s.as_str())
            .unwrap_or("minecraft:air");
        string_changes.push((abs_x, abs_y, abs_z, state_str));
    }

    let mut w = lock_world_write(world);
    w.apply_delta_update(min_pos.x, min_pos.y, min_pos.z, &string_changes);

    let mut affected = Vec::new();
    for &(x, y, z, _) in &string_changes {
        let sec = IVec3::new(x >> 4, y >> 4, z >> 4);
        if !affected.contains(&sec) {
            affected.push(sec);
        }
    }
    (affected, rejected)
}

/// Verdict on the sequence number carried by a sequenced server packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeqOutcome {
    /// Exactly the next packet; the session sequence was advanced.
    Contiguous,
    /// Already applied (replay overlap); payload is idempotent and the sequence stays put.
    Duplicate,
    /// One or more packets are missing; the caller must resynchronize.
    Gap { expected: u64 },
}

/// Advances the session sequence for a sequenced packet.
///
/// Every sequenced packet type (delta, palette, block entity) shares one counter: if one of them
/// silently skips the bookkeeping, the *next* delta looks like a gap and the client re-downloads
/// the whole selection.
pub(crate) fn advance_sequence(state: &mut SessionState, seq_id: u64) -> SeqOutcome {
    let expected = state.sequence + 1;
    if seq_id == expected || (state.sequence == 0 && seq_id <= expected) {
        state.sequence = seq_id;
        SeqOutcome::Contiguous
    } else if seq_id < expected {
        SeqOutcome::Duplicate
    } else {
        SeqOutcome::Gap { expected }
    }
}

#[cfg(test)]
mod tests {
    use super::{advance_sequence, SeqOutcome};
    use crate::client::session::state::SessionState;

    #[test]
    fn sequence_advances_only_on_the_next_packet() {
        let mut state = SessionState {
            sequence: 41,
            ..Default::default()
        };
        assert_eq!(advance_sequence(&mut state, 42), SeqOutcome::Contiguous);
        assert_eq!(state.sequence, 42);
        assert_eq!(advance_sequence(&mut state, 42), SeqOutcome::Duplicate);
        assert_eq!(state.sequence, 42);
        assert_eq!(
            advance_sequence(&mut state, 45),
            SeqOutcome::Gap { expected: 43 }
        );
        assert_eq!(state.sequence, 42, "a gap must not move the sequence");
    }

    #[test]
    fn static_entity_delta_upsert_across_sections_reports_both_old_and_new_sections() {
        use glam::IVec3;
        use mtk_core::Direction;
        use mtk_model::{StaticEntityData, StaticEntityKind};
        use mtk_voxel::VoxelWorld;
        use std::sync::{Arc, RwLock};

        let world = Arc::new(RwLock::new(VoxelWorld::new(None, None, None)));
        let mut state = SessionState::default();

        let initial = StaticEntityData {
            entity_uuid: Some("ent-1".to_string()),
            pos: [2.5, 4.5, 2.5],
            block_pos: [2, 4, 2],
            facing: Direction::North,
            kind: StaticEntityKind::Painting {
                variant: "minecraft:kebab".to_string(),
            },
        };
        let moved = StaticEntityData {
            entity_uuid: Some("ent-1".to_string()),
            pos: [34.5, 4.5, 2.5],
            block_pos: [34, 4, 2],
            facing: Direction::North,
            kind: StaticEntityKind::Painting {
                variant: "minecraft:kebab".to_string(),
            },
        };

        let first =
            super::apply_static_entity_delta_to_world(&[initial], &[], &mut state, &world, true);
        assert_eq!(first, vec![IVec3::new(0, 0, 0)]);

        let second =
            super::apply_static_entity_delta_to_world(&[moved], &[], &mut state, &world, true);
        assert!(
            second.contains(&IVec3::new(0, 0, 0)),
            "old section (0,0,0) must be reported in affected sections: {second:?}"
        );
        assert!(
            second.contains(&IVec3::new(2, 0, 0)),
            "new section (2,0,0) must be reported in affected sections: {second:?}"
        );
    }
}
