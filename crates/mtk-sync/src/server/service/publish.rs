//! Baseline, delta, static entity, and filled-map publishing methods for [`LiveSyncServer`].

use std::sync::atomic::Ordering;

use glam::IVec3;

use crate::protocol::{
    encode_packet, DeltaChangeEntry, Packet, ProtocolError, MAX_PALETTE_ENTRIES,
};
use crate::server::baseline::{encode_baseline_from_raw, BaselineEncoderConfig, BaselineStream};
use crate::server::delta::encode_delta_op;

use super::config::{ServerCommand, ServerEvent};
use super::server::LiveSyncServer;
use super::state::{lock_unpoisoned, SelectionContext};

impl LiveSyncServer {
    /// Authoritatively packages and streams a Baseline dataset to a client (or broadcasts if client_id == 0).
    #[allow(clippy::too_many_arguments)]
    pub fn submit_baseline(
        &self,
        client_id: u64,
        min_pos: IVec3,
        size: IVec3,
        dimension: String,
        voxel_indices: &[u32],
        block_palette: &[String],
        raw_biomes: &[u32],
        biome_palette: &[String],
        block_entities: &[(IVec3, Vec<u8>)],
    ) -> Result<u64, ProtocolError> {
        // Unique per baseline so a client assembling a newer stream drops chunks that arrive
        // late from an aborted one.
        let snapshot_uuid = self.inner.next_snapshot_uuid();
        let seq = self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        let ep = self.inner.epoch.load(Ordering::Relaxed);

        let encoder_config = BaselineEncoderConfig {
            max_chunk_size: 65536,
            compression_mode: 1, // Zstd
            compression_level: 3,
            epoch: ep,
            snapshot_uuid,
            snapshot_seq: seq,
            palette_revision: 1,
        };

        let stream = encode_baseline_from_raw(
            min_pos,
            size,
            &dimension,
            voxel_indices,
            block_palette,
            raw_biomes,
            biome_palette,
            block_entities,
            &encoder_config,
        )?;

        // Update selection context with computed state_hash
        {
            let mut sel = lock_unpoisoned(&self.inner.selection);
            *sel = Some(SelectionContext {
                min_pos,
                size,
                dimension,
                state_hash: stream.state_hash,
            });
        }

        // Initialize authoritative palette from the compacted baseline palette
        {
            let mut pal = lock_unpoisoned(&self.inner.palette);
            pal.lookup = stream
                .block_palette
                .iter()
                .enumerate()
                .map(|(idx, s)| (s.clone(), idx as u32))
                .collect();
            pal.list = stream.block_palette.clone();
            pal.revision = 1;
        }

        self.stream_baseline(client_id, &stream)?;
        Ok(stream.state_hash)
    }

    /// Returns the sorted, deduplicated union of entity type IDs advertised by currently
    /// connected clients in `Packet::Hello` (e.g. `["minecraft:glow_item_frame", "minecraft:item_frame", "minecraft:painting"]`).
    pub fn subscribed_entities(&self) -> Vec<String> {
        self.inner.subscribed_entities()
    }

    /// Returns the sorted, deduplicated union of block entity type IDs advertised by currently
    /// connected clients in `Packet::Hello` (e.g. `["minecraft:banner", "yuushya:showblockentity"]`).
    pub fn subscribed_block_entities(&self) -> Vec<String> {
        self.inner.subscribed_block_entities()
    }

    /// Publishes a full baseline batch of static entities (paintings, item frames) to a specific
    /// client or broadcasts to all connected clients when `client_id` is `None`.
    pub fn publish_baseline_static_entities(
        &self,
        client_id: Option<u64>,
        entities: Vec<mtk_model::StaticEntityData>,
    ) -> Result<(), ProtocolError> {
        {
            let mut refs = lock_unpoisoned(&self.inner.entity_map_refs);
            refs.clear();
            for se in &entities {
                if let (
                    Some(uuid),
                    mtk_model::StaticEntityKind::ItemFrame {
                        item: Some(item), ..
                    },
                ) = (&se.entity_uuid, &se.kind)
                {
                    if let Some(map_id) = item.map_id {
                        refs.insert(uuid.clone(), map_id);
                    }
                }
            }
        }
        let epoch = self.inner.epoch.load(Ordering::Relaxed);
        // Chunk static entities so large galleries of item frames / paintings never exceed frame limits.
        const MAX_STATIC_ENTITIES_PER_FRAME: usize = 256;
        if entities.is_empty() {
            let pkt = Packet::BaselineStaticEntities {
                epoch,
                snapshot_uuid: [0u8; 16],
                entities,
            };
            let bytes = encode_packet(&pkt)?;
            if let Some(cid) = client_id {
                self.send_packet_bytes(cid, bytes)?;
            } else {
                self.broadcast_packet_bytes(bytes);
            }
        } else {
            let mut iter = entities.into_iter().peekable();
            while iter.peek().is_some() {
                let batch: Vec<_> = iter.by_ref().take(MAX_STATIC_ENTITIES_PER_FRAME).collect();
                let pkt = Packet::BaselineStaticEntities {
                    epoch,
                    snapshot_uuid: [0u8; 16],
                    entities: batch,
                };
                let bytes = encode_packet(&pkt)?;
                if let Some(cid) = client_id {
                    self.send_packet_bytes(cid, bytes)?;
                } else {
                    self.broadcast_packet_bytes(bytes);
                }
            }
        }
        Ok(())
    }

    /// Broadcasts incremental static entity upserts and UUID removals to all connected clients.
    pub fn push_static_entity_delta(
        &self,
        upserts: Vec<mtk_model::StaticEntityData>,
        removals: Vec<String>,
    ) -> Result<(), ProtocolError> {
        if upserts.is_empty() && removals.is_empty() {
            return Ok(());
        }
        {
            let mut refs = lock_unpoisoned(&self.inner.entity_map_refs);
            for uuid in &removals {
                refs.remove(uuid);
            }
            for se in &upserts {
                if let Some(uuid) = &se.entity_uuid {
                    match &se.kind {
                        mtk_model::StaticEntityKind::ItemFrame {
                            item: Some(item), ..
                        } if item.map_id.is_some() => {
                            if let Some(map_id) = item.map_id {
                                refs.insert(uuid.clone(), map_id);
                            }
                        }
                        _ => {
                            refs.remove(uuid);
                        }
                    }
                }
            }
        }
        let epoch = self.inner.epoch.load(Ordering::Relaxed);
        let seq_id = self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        let pkt = Packet::DeltaStaticEntities {
            epoch,
            seq_id,
            upserts,
            removals,
        };
        let bytes = encode_packet(&pkt)?;
        self.broadcast_packet_bytes(bytes);
        Ok(())
    }

    /// Returns the sorted, deduplicated list of filled `map_id`s currently referenced by
    /// tracked `ItemFrame` entities in the active selection.
    pub fn referenced_map_ids(&self) -> Vec<i32> {
        let refs = lock_unpoisoned(&self.inner.entity_map_refs);
        let mut ids: Vec<i32> = refs.values().copied().collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Publishes filled map raw `colors` (`16,384` bytes each) to a specific client (always
    /// sending all valid entries) or broadcasts only changed/new maps to all connected clients
    /// when `client_id` is `None`.
    ///
    /// Returns the number of maps actually transmitted.
    pub fn publish_map_data(
        &self,
        client_id: Option<u64>,
        maps: Vec<(i32, Vec<u8>)>,
    ) -> Result<usize, ProtocolError> {
        const MAPS_PER_PACKET: usize = 16;

        let mut to_send: Vec<(i32, Vec<u8>)> = Vec::new();
        {
            let mut hashes = lock_unpoisoned(&self.inner.map_hashes);
            for (map_id, colors) in maps {
                if colors.len() != mtk_core::MAP_PIXEL_COUNT {
                    continue;
                }
                let hash = xxhash_rust::xxh64::xxh64(&colors, 0);
                if client_id.is_some() || hashes.get(&map_id) != Some(&hash) {
                    hashes.insert(map_id, hash);
                    to_send.push((map_id, colors));
                }
            }
        }

        if to_send.is_empty() {
            return Ok(0);
        }

        let sent = to_send.len();
        let epoch = self.inner.epoch.load(Ordering::Relaxed);
        for chunk in to_send.chunks(MAPS_PER_PACKET) {
            let pkt = Packet::MapData {
                epoch,
                maps: chunk.to_vec(),
            };
            let bytes = encode_packet(&pkt)?;
            if let Some(cid) = client_id {
                self.send_packet_bytes(cid, bytes)?;
            } else {
                self.broadcast_packet_bytes(bytes);
            }
        }
        Ok(sent)
    }

    /// Broadcasts a pre-encoded raw RFC frame to all connected clients.
    pub fn broadcast_packet_bytes(&self, bytes: Vec<u8>) {
        let clients = lock_unpoisoned(&self.inner.clients);
        for client in clients.values() {
            let _ = client.tx.send(ServerCommand::SendPacket(bytes.clone()));
        }
    }

    /// Sends a pre-encoded raw RFC frame to a specific connected client.
    pub fn send_packet_bytes(&self, client_id: u64, bytes: Vec<u8>) -> Result<(), ProtocolError> {
        let clients = lock_unpoisoned(&self.inner.clients);
        if let Some(client) = clients.get(&client_id) {
            let _ = client.tx.send(ServerCommand::SendPacket(bytes));
            Ok(())
        } else {
            Err(ProtocolError::ServerError(format!(
                "client_id {client_id} not found or disconnected"
            )))
        }
    }

    /// Broadcasts incremental block changes and entity mutations, automatically managing the dynamic palette.
    pub fn submit_deltas(
        &self,
        rel_coords: &[IVec3],
        block_states: &[String],
        block_entities: &[(IVec3, Option<Vec<u8>>)],
    ) -> Result<(), ProtocolError> {
        let epoch = self.inner.epoch.load(Ordering::Relaxed);
        let mut new_palette_entries: Vec<(u16, String)> = Vec::new();
        let mut changes = Vec::with_capacity(rel_coords.len());

        {
            let mut pal = lock_unpoisoned(&self.inner.palette);
            for (i, coord) in rel_coords.iter().enumerate() {
                let state = &block_states[i];
                let state_id = if let Some(&id) = pal.lookup.get(state) {
                    id as u16
                } else {
                    if pal.list.len() >= MAX_PALETTE_ENTRIES {
                        for (_, added) in new_palette_entries {
                            pal.lookup.remove(&added);
                            pal.list.pop();
                        }
                        return Err(ProtocolError::ResourceLimitExceeded {
                            resource: "Palette Entries",
                            limit: MAX_PALETTE_ENTRIES,
                            actual: pal.list.len() + 1,
                        });
                    }
                    let id = pal.list.len() as u16;
                    pal.list.push(state.clone());
                    pal.lookup.insert(state.clone(), id as u32);
                    new_palette_entries.push((id, state.clone()));
                    id
                };

                changes.push(DeltaChangeEntry {
                    rel_pos: *coord,
                    state_id,
                });
            }

            if !new_palette_entries.is_empty() {
                let old_rev = pal.revision;
                pal.revision += 1;
                let seq = self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1;
                let pal_pkt = Packet::PaletteUpdate {
                    epoch,
                    seq_id: seq,
                    base_revision: old_rev,
                    new_revision: pal.revision,
                    entries: new_palette_entries,
                };
                self.broadcast_packet(&pal_pkt)?;
            }

            if !changes.is_empty() {
                for chunk in changes.chunks(16384) {
                    let seq = self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1;
                    let delta_packets = encode_delta_op(epoch, seq, pal.revision, chunk.to_vec());
                    for pkt in &delta_packets {
                        self.broadcast_packet(pkt)?;
                    }
                }
            }
        }

        // Broadcast block entity changes (raw NBT bytes or None for removal)
        for (coord, payload_opt) in block_entities {
            let seq = self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1;
            let ent_pkt = Packet::DeltaBlockEntity {
                epoch,
                seq_id: seq,
                rel_pos: *coord,
                nbt_payload: payload_opt.clone(),
            };
            self.broadcast_packet(&ent_pkt)?;
        }

        if !changes.is_empty() || !block_entities.is_empty() {
            let mut sel = lock_unpoisoned(&self.inner.selection);
            if let Some(s) = sel.as_mut() {
                s.state_hash = 0;
            }
        }

        Ok(())
    }

    /// Broadcasts an arbitrary RFC packet to all connected clients.
    pub fn broadcast_packet(&self, packet: &Packet) -> Result<(), ProtocolError> {
        let bytes = encode_packet(packet)?;
        let clients = lock_unpoisoned(&self.inner.clients);
        for client in clients.values() {
            let _ = client.tx.send(ServerCommand::SendPacket(bytes.clone()));
        }
        Ok(())
    }

    /// Streams an authoritative Baseline dataset to a specific client, or to all clients if client_id is 0.
    pub fn stream_baseline(
        &self,
        client_id: u64,
        stream: &BaselineStream,
    ) -> Result<(), ProtocolError> {
        let clients = lock_unpoisoned(&self.inner.clients);
        if client_id == 0 {
            for client in clients.values() {
                for pkt in &stream.packets {
                    let bytes = encode_packet(pkt)?;
                    let _ = client.tx.send(ServerCommand::SendPacket(bytes));
                }
            }
            return Ok(());
        }
        if let Some(client) = clients.get(&client_id) {
            for pkt in &stream.packets {
                let bytes = encode_packet(pkt)?;
                let _ = client.tx.send(ServerCommand::SendPacket(bytes));
            }
            Ok(())
        } else {
            Err(ProtocolError::ServerError(format!(
                "client_id {client_id} not found or disconnected"
            )))
        }
    }

    /// Broadcasts an incremental Delta packet to all connected clients.
    pub fn broadcast_delta(&self, delta_packet: &Packet) -> Result<(), ProtocolError> {
        let bytes = encode_packet(delta_packet)?;
        let clients = lock_unpoisoned(&self.inner.clients);
        for client in clients.values() {
            let _ = client.tx.send(ServerCommand::SendPacket(bytes.clone()));
        }
        Ok(())
    }

    /// Polls pending server events delivered to the host environment.
    pub fn poll_events(&self) -> Vec<ServerEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.inner.event_rx.try_recv() {
            events.push(event);
        }
        events
    }
}
