use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::RwLock;
use std::time::Instant;

use crossbeam_channel::Sender;
use mtk_voxel::VoxelWorld;

use super::assembler::BaselineAssembler;
use super::dispatcher::lock_world_write;
use super::handlers_delta::apply_staged_packet;
use super::state::{SessionState, SyncLifecycle};
use super::watchdog::{abort_baseline, send_resync_request};
use crate::client::ClientCommand;
use crate::protocol::{BaselineAckResult, Packet, ResyncReason, MAX_SELECTION_VOLUME};
use crate::SyncEvent;

pub(crate) fn handle_baseline_begin(
    packet: &Packet,
    epoch: u64,
    snapshot_uuid: [u8; 16],
    snapshot_seq: u64,
    min_pos: glam::IVec3,
    size: glam::IVec3,
    state_hash: u64,
    block_palette: &[String],
    total_chunks: u32,
    state: &mut SessionState,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
) {
    // Ignore stale baselines from a previous server epoch.
    if state.epoch != 0 && epoch != state.epoch {
        return;
    }
    if state.min_pos != min_pos || state.size != size {
        // A genuinely new selection gets a fresh retry budget.
        state.validation_failures = 0;
    }
    state.epoch = epoch;
    state.current_state_hash = state_hash;
    state.min_pos = min_pos;
    state.size = size;
    state.sequence = snapshot_seq;
    state.last_progress_at = Instant::now();
    let _ = event_sender.send(SyncEvent::SelectionUpdated { min_pos, size });

    // Deliberately keep staged deltas: those with seq <= snapshot_seq are
    // discarded by the replay barrier, while deltas that occurred after the
    // server captured this snapshot must survive and be replayed on top.
    // A partially received previous baseline is discarded though.
    state.palette_map.clear();
    for (idx, p) in block_palette.iter().enumerate() {
        state.palette_map.insert(idx as u16, p.clone());
    }

    match BaselineAssembler::new(packet) {
        Ok(assembler) => {
            state.assembler = Some(assembler);
            state.lifecycle = SyncLifecycle::ReceivingBaseline;
            let _ = event_sender.send(SyncEvent::StreamProgress {
                stage: "sync_download".to_string(),
                current: 0,
                total: total_chunks as usize,
                message: format!("Receiving Baseline stream (0/{})", total_chunks),
            });
        }
        Err(reason) => {
            let cancel_pkt = Packet::Cancel {
                epoch: state.epoch,
                snapshot_uuid,
                reason,
            };
            if let Err(err) = crate::client::transport::queue_packet(cmd_sender, &cancel_pkt) {
                let _ = event_sender.send(SyncEvent::Warning(format!(
                    "failed to encode Cancel packet: {err}"
                )));
            }
            state.assembler = None;
            state.lifecycle = SyncLifecycle::ReceivingBaseline;

            let volume = (size.x as i64)
                .saturating_mul(size.y as i64)
                .saturating_mul(size.z as i64);
            let detail = if size.x > 0
                && size.y > 0
                && size.z > 0
                && volume > MAX_SELECTION_VOLUME as i64
            {
                format!(
                    "Selection volume {} exceeds the {} voxel protocol limit; shrink the selection and reconnect.",
                    volume, MAX_SELECTION_VOLUME
                )
            } else {
                "Invalid baseline bounds received from server.".to_string()
            };
            let _ = event_sender.send(SyncEvent::Error(detail));
        }
    }
}

pub(crate) fn handle_baseline_chunk(
    packet: &Packet,
    epoch: u64,
    snapshot_uuid: [u8; 16],
    chunk_index: u32,
    total_chunks: u32,
    state: &mut SessionState,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
) {
    let Some(ref mut assembler) = state.assembler else {
        // A chunk without a matching BASELINE_BEGIN belongs to a superseded
        // stream; ignore it instead of triggering a resync storm.
        return;
    };

    // Silently drop chunks from a stale snapshot (e.g. the user moved the
    // selection while the previous large baseline was still in flight).
    if epoch != assembler.epoch
        || snapshot_uuid != assembler.snapshot_uuid
        || total_chunks != assembler.total_chunks
    {
        return;
    }

    match assembler.process_chunk(packet) {
        Ok(()) => {
            state.last_progress_at = Instant::now();
            let _ = event_sender.send(SyncEvent::StreamProgress {
                stage: "sync_download".to_string(),
                current: (chunk_index + 1) as usize,
                total: total_chunks as usize,
                message: format!("Receiving chunk {}/{}", chunk_index + 1, total_chunks),
            });
        }
        Err(reason) => {
            abort_baseline(
                state,
                cmd_sender,
                event_sender,
                reason,
                "Baseline chunk sequence corrupted; requesting a fresh snapshot...",
            );
        }
    }
}

pub(crate) fn handle_baseline_block_entities(
    epoch: u64,
    snapshot_uuid: [u8; 16],
    entities: Vec<(glam::IVec3, Vec<u8>)>,
    state: &mut SessionState,
) {
    if let Some(assembler) = state.assembler.as_mut() {
        if epoch == assembler.epoch && snapshot_uuid == assembler.snapshot_uuid {
            for (rel_pos, nbt_bytes) in entities {
                if let Some(decoded) = mtk_save::decode_block_entity_nbt(&nbt_bytes, i32::MAX) {
                    assembler.block_entities.insert(rel_pos, decoded);
                }
            }
        }
    }
}

pub(crate) fn handle_baseline_static_entities(
    epoch: u64,
    snapshot_uuid: [u8; 16],
    entities: Vec<mtk_model::StaticEntityData>,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    event_sender: &Sender<SyncEvent>,
) {
    if let Some(assembler) = state.assembler.as_mut() {
        if epoch == assembler.epoch
            && (snapshot_uuid == [0u8; 16] || snapshot_uuid == assembler.snapshot_uuid)
        {
            assembler.static_entities.extend(entities);
        }
        return;
    }

    if epoch != state.epoch || state.lifecycle != SyncLifecycle::Live {
        return;
    }

    let change_count = entities.len();
    let mut dirty_sections = Vec::new();
    {
        let mut w = lock_world_write(world);
        for (&coord, sec) in &mut w.storage.sections {
            if !sec.static_entities.is_empty() {
                sec.static_entities.clear();
                dirty_sections.push(coord);
            }
        }
        for coord in &dirty_sections {
            w.storage.dirty_sections.insert(*coord);
        }
        for se in entities {
            let sec_coord = glam::IVec3::new(
                se.block_pos[0].div_euclid(16),
                se.block_pos[1].div_euclid(16),
                se.block_pos[2].div_euclid(16),
            );
            if !dirty_sections.contains(&sec_coord) {
                dirty_sections.push(sec_coord);
            }
            w.storage.add_static_entity(se);
        }
    }
    if !dirty_sections.is_empty() {
        if state.dirty_since.is_none() {
            state.dirty_since = Some(Instant::now());
        }
        state.last_delta_at = Some(Instant::now());
        state.pending_dirty_rebuild = true;
        state.last_progress_at = Instant::now();
        let _ = event_sender.send(SyncEvent::DeltaApplied {
            change_count,
            affected_sections: dirty_sections,
        });
    }
}

pub(crate) fn handle_baseline_end(
    packet: &Packet,
    epoch: u64,
    snapshot_uuid: [u8; 16],
    snapshot_seq: u64,
    total_chunks_sent: u32,
    state: &mut SessionState,
    world: &Arc<RwLock<VoxelWorld>>,
    cmd_sender: &Sender<ClientCommand>,
    event_sender: &Sender<SyncEvent>,
    generation_atomic: &Arc<AtomicU64>,
) {
    let Some(assembler) = state.assembler.as_ref() else {
        // BASELINE_END without a matching BEGIN: either a duplicate from a
        // superseded stream or the result of a cancelled/oversized baseline.
        return;
    };

    // Ignore stale snapshot ends instead of resyncing forever.
    if epoch != assembler.epoch
        || snapshot_uuid != assembler.snapshot_uuid
        || snapshot_seq != assembler.snapshot_seq
        || total_chunks_sent != assembler.total_chunks
    {
        return;
    }

    state.lifecycle = SyncLifecycle::ValidatingHash;
    state.last_progress_at = Instant::now();
    let _ = event_sender.send(SyncEvent::StreamProgress {
        stage: "sync_meshing".to_string(),
        current: 50,
        total: 100,
        message: "Validating state hash and assembling voxels...".to_string(),
    });

    if let Some(assembler) = state.assembler.take() {
        match assembler.finalize_consuming(packet) {
            Ok(assembled_storage) => {
                state.validation_failures = 0;
                // 1. Move or diff-sync assembled VoxelStorage to VoxelWorld without duplicating
                //    sections when starting from an empty storage. Capture prior anchor and
                //    cache state so fixed-anchor selection resizes can rebuild only dirty regions.
                let (prev_anchor, new_anchor, prev_has_region_state, prev_has_unified_cache) = {
                    let mut w = lock_world_write(world);
                    let had_region_state = w.has_known_mesh_state();
                    let had_unified_cache = !w.get_section_cache().is_empty();
                    let old_anchor = w.resolved_origin_anchor();
                    if w.storage.sections.is_empty() && w.storage.filled_maps().is_empty() {
                        w.replace_storage(assembled_storage);
                    } else {
                        w.sync_from_storage(&assembled_storage);
                    }
                    let cur_anchor = w.resolved_origin_anchor();
                    (old_anchor, cur_anchor, had_region_state, had_unified_cache)
                };
                // 2. Commit Baseline ACK
                let ack_pkt = Packet::BaselineAck {
                    epoch: state.epoch,
                    snapshot_uuid,
                    committed_seq: snapshot_seq,
                    result_code: BaselineAckResult::SuccessCommitted,
                };
                if let Err(err) = crate::client::transport::queue_packet(cmd_sender, &ack_pkt) {
                    let _ = event_sender.send(SyncEvent::Warning(format!(
                        "failed to encode Baseline ACK: {err}"
                    )));
                }

                // 3. Replay in-flight staged deltas (S + 1 .. latest)
                state.lifecycle = SyncLifecycle::ReplayingStaged;
                let mut replay_gap = false;
                state.sequence = snapshot_seq;
                match state.staging.drain_replaying_after_snapshot(snapshot_seq) {
                    Ok(replayed_packets) => {
                        for pkt in replayed_packets {
                            apply_staged_packet(pkt, state, world, event_sender, false);
                        }
                    }
                    Err(_) => {
                        replay_gap = true;
                    }
                }

                // 4. Build world geometry using incremental dirty-region / dirty-section
                //    rebuilding when the origin anchor and partitioning stayed invariant,
                //    or full rolling-batch / unified meshing on initial load, anchor move,
                //    partitioning change, or cache invalidation.
                state.lifecycle = SyncLifecycle::BuildingMesh;
                state.last_progress_at = Instant::now();
                let _ = event_sender.send(SyncEvent::StreamProgress {
                    stage: "sync_meshing".to_string(),
                    current: 50,
                    total: 100,
                    message: "Building world mesh...".to_string(),
                });

                let last_pct = AtomicUsize::new(50);
                let progress_cb = |report: mtk_core::ProgressReport| {
                    let pct = (report.current * 50)
                        .checked_div(report.total)
                        .map(|v| v + 50)
                        .unwrap_or(100);
                    // Rayon workers may report out of order; only emit
                    // monotonically increasing progress.
                    let prev = last_pct.fetch_max(pct, Ordering::SeqCst);
                    if pct > prev {
                        let _ = event_sender.send(SyncEvent::StreamProgress {
                            stage: "sync_meshing".to_string(),
                            current: pct.min(99),
                            total: 100,
                            message: report.message.clone(),
                        });
                    }
                };

                let rc = state.region_chunks.load(Ordering::Relaxed);
                let anchor_stable = prev_anchor == new_anchor;
                let same_partitioning = state.last_emitted_region_chunks == Some(rc);
                let can_incremental_regions =
                    rc >= 1 && same_partitioning && prev_has_region_state && anchor_stable;
                let can_incremental_unified =
                    rc == 0 && same_partitioning && prev_has_unified_cache && anchor_stable;

                let center_chunk = if state.size.x > 0 && state.size.z > 0 {
                    Some((
                        (state.min_pos.x + state.size.x / 2).div_euclid(16),
                        (state.min_pos.z + state.size.z / 2).div_euclid(16),
                    ))
                } else {
                    None
                };

                let (deferred_unified_event, built_sections) = {
                    let mut w = lock_world_write(world);
                    let count = w.storage.sections.len();
                    if rc >= 1 {
                        if can_incremental_regions {
                            if !w.storage.dirty_sections.is_empty() {
                                if let Ok(regions) = w.rebuild_dirty_regions(rc) {
                                    if !regions.is_empty() {
                                        let gen =
                                            generation_atomic.fetch_add(1, Ordering::SeqCst) + 1;
                                        let _ = event_sender.send(SyncEvent::RegionMeshesReady {
                                            region_chunks: rc,
                                            regions,
                                            is_full_sync: false,
                                            generation: gen,
                                            profile: w.last_profile.clone(),
                                        });
                                    }
                                }
                            }
                            state.last_emitted_region_chunks = Some(rc);
                            (None, count)
                        } else {
                            let gen = generation_atomic.fetch_add(1, Ordering::SeqCst) + 1;
                            let mut is_first_batch = true;
                            let _ = w.stream_regions_rolling_batches(
                                rc,
                                center_chunk,
                                Some(&progress_cb),
                                |regions| {
                                    if regions.is_empty() {
                                        return true;
                                    }
                                    let _ = event_sender.send(SyncEvent::RegionMeshesReady {
                                        region_chunks: rc,
                                        regions,
                                        is_full_sync: is_first_batch,
                                        generation: gen,
                                        profile: None,
                                    });
                                    is_first_batch = false;
                                    true
                                },
                            );
                            if is_first_batch {
                                let _ = event_sender.send(SyncEvent::RegionMeshesReady {
                                    region_chunks: rc,
                                    regions: Vec::new(),
                                    is_full_sync: true,
                                    generation: gen,
                                    profile: w.last_profile.clone(),
                                });
                            } else if let Some(profile) = w.last_profile.clone() {
                                let _ = event_sender.send(SyncEvent::RegionMeshesReady {
                                    region_chunks: rc,
                                    regions: Vec::new(),
                                    is_full_sync: false,
                                    generation: gen,
                                    profile: Some(profile),
                                });
                            }
                            state.last_emitted_region_chunks = Some(rc);
                            (None, count)
                        }
                    } else if can_incremental_unified {
                        let ev = if !w.storage.dirty_sections.is_empty() {
                            let _ = w.rebuild_dirty_in_place();
                            let mesh = w.get_world_mesh().cloned().unwrap_or_default();
                            let profile = w.last_profile.clone();
                            let gen = generation_atomic.fetch_add(1, Ordering::SeqCst) + 1;
                            Some(SyncEvent::WorldMeshReady {
                                mesh,
                                generation: gen,
                                profile,
                            })
                        } else {
                            None
                        };
                        state.last_emitted_region_chunks = Some(0);
                        (ev, count)
                    } else {
                        let _ = w.rebuild_all_with_progress(Some(&progress_cb));
                        let mesh = w.get_world_mesh().cloned().unwrap_or_default();
                        let profile = w.last_profile.clone();
                        let gen = generation_atomic.fetch_add(1, Ordering::SeqCst) + 1;
                        state.last_emitted_region_chunks = Some(0);
                        (
                            Some(SyncEvent::WorldMeshReady {
                                mesh,
                                generation: gen,
                                profile,
                            }),
                            count,
                        )
                    }
                };

                if replay_gap {
                    state.awaiting_baseline();
                    if let Some(ev) = deferred_unified_event {
                        let _ = event_sender.send(ev);
                    }
                    let _ = event_sender.send(SyncEvent::StreamFinished { built_sections });
                    send_resync_request(
                        state,
                        cmd_sender,
                        event_sender,
                        ResyncReason::SequenceGap,
                        "Deltas during baseline were not contiguous; verifying against a fresh snapshot...",
                    );
                } else {
                    state.lifecycle = SyncLifecycle::Live;
                    state.last_progress_at = Instant::now();
                    // Deltas may have arrived while the world mesh was built.
                    // Apply them now and schedule a debounced dirty remesh.
                    if !state.staging.is_empty() {
                        if let Ok(replayed_packets) =
                            state.staging.drain_replaying_after_snapshot(state.sequence)
                        {
                            for pkt in replayed_packets {
                                apply_staged_packet(pkt, state, world, event_sender, true);
                            }
                        } else {
                            state.pending_dirty_rebuild = false;
                            state.awaiting_baseline();
                            send_resync_request(
                                state,
                                cmd_sender,
                                event_sender,
                                ResyncReason::SequenceGap,
                                "Live delta gap detected after snapshot; requesting resync...",
                            );
                        }
                    }
                    if let Some(ev) = deferred_unified_event {
                        let _ = event_sender.send(ev);
                    }
                    let _ = event_sender.send(SyncEvent::StreamFinished { built_sections });
                }
            }
            Err(resync_reason) => {
                let ack_pkt = Packet::BaselineAck {
                    epoch: state.epoch,
                    snapshot_uuid,
                    committed_seq: snapshot_seq,
                    result_code: BaselineAckResult::ValidationFailed,
                };
                if let Err(err) = crate::client::transport::queue_packet(cmd_sender, &ack_pkt) {
                    let _ = event_sender.send(SyncEvent::Warning(format!(
                        "failed to encode Baseline ACK: {err}"
                    )));
                }

                state.validation_failures = state.validation_failures.saturating_add(1);
                if state.validation_failures >= 3 {
                    state.awaiting_baseline();
                    let _ = event_sender.send(SyncEvent::Error(format!(
                        "Baseline validation failed {:?} times for this selection; click Refresh or change the Minecraft selection to retry.",
                        state.validation_failures
                    )));
                } else {
                    // Hash mismatch / truncated stream: drop the baseline and
                    // re-request with a rate limit so the UI cannot freeze at 75%.
                    abort_baseline(
                        state,
                        cmd_sender,
                        event_sender,
                        resync_reason,
                        &format!(
                            "Baseline validation failed ({:?}); requesting a fresh snapshot...",
                            resync_reason
                        ),
                    );
                }
            }
        }
    }
}
