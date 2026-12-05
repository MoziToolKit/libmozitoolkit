use glam::IVec3;
use xxhash_rust::xxh64::Xxh64;

use super::{BaselineEncoderConfig, BaselineStream};
use crate::protocol::{choose_bits_per_item, pack_lsb_indices, Packet, ProtocolError};

#[allow(clippy::too_many_arguments)]
pub(super) fn assemble_baseline_stream(
    min_pos: IVec3,
    size: IVec3,
    total_voxels: u64,
    dimension: &str,
    block_palette: Vec<String>,
    voxel_indices: Vec<u16>,
    biome_palette: Vec<String>,
    quart_biome_indices: Vec<u16>,
    block_entities: Vec<(IVec3, Vec<u8>)>,
    static_entities: Vec<mtk_model::StaticEntityData>,
    state_hash: u64,
    config: &BaselineEncoderConfig,
) -> Result<BaselineStream, ProtocolError> {
    let palette_bits_per_block = choose_bits_per_item(block_palette.len());
    let biome_bits_per_quart = if biome_palette.len() > 1 {
        choose_bits_per_item(biome_palette.len())
    } else {
        0
    };

    // Pack Biomes stream if multiple biomes exist
    let packed_biomes = if biome_palette.len() > 1 && !quart_biome_indices.is_empty() {
        pack_lsb_indices(&quart_biome_indices, biome_bits_per_quart)
    } else {
        Vec::new()
    };

    // Determine voxels per chunk based on max_chunk_size
    let bits = palette_bits_per_block as usize;
    let bytes_per_voxel_num = bits;
    let bytes_per_voxel_denom = 8;
    let max_chunk_voxels =
        ((config.max_chunk_size * bytes_per_voxel_denom) / bytes_per_voxel_num).max(1);

    let mut chunk_packets: Vec<Packet> = Vec::new();
    let mut total_encoded_bytes = 0u64;
    let mut total_decoded_bytes = 0u64;

    let mut voxel_offset = 0usize;
    let total_v = total_voxels as usize;

    let mut pending_biome_bytes = &packed_biomes[..];

    while voxel_offset < total_v || !pending_biome_bytes.is_empty() {
        let chunk_index = chunk_packets.len() as u32;
        let remaining_voxels = total_v.saturating_sub(voxel_offset);
        let cur_voxel_count = remaining_voxels.min(max_chunk_voxels);

        // Pack voxel slice
        let mut decompressed = if cur_voxel_count > 0 {
            let slice = &voxel_indices[voxel_offset..voxel_offset + cur_voxel_count];
            pack_lsb_indices(slice, palette_bits_per_block)
        } else {
            Vec::new()
        };

        // If this is the last voxel chunk or pure biome continuation, attach biomes
        let is_last_voxel_chunk = voxel_offset + cur_voxel_count >= total_v;
        if is_last_voxel_chunk && !pending_biome_bytes.is_empty() {
            let space_left = config.max_chunk_size.saturating_sub(decompressed.len());
            let take_biomes = pending_biome_bytes
                .len()
                .min(space_left.max(pending_biome_bytes.len()));
            decompressed.extend_from_slice(&pending_biome_bytes[..take_biomes]);
            pending_biome_bytes = &pending_biome_bytes[take_biomes..];
        }

        let decoded_target_bytes = decompressed.len() as u32;

        // Compress payload
        let payload = if config.compression_mode == 1 {
            zstd::encode_all(&decompressed[..], config.compression_level).map_err(|_| {
                ProtocolError::TruncatedPayload {
                    field: "zstd compression failed",
                }
            })?
        } else {
            decompressed
        };

        let mut hasher = Xxh64::new(0);
        hasher.update(&payload);
        let chunk_xxhash64 = hasher.digest();

        let payload_len = payload.len() as u32;
        total_encoded_bytes += payload_len as u64;
        total_decoded_bytes += decoded_target_bytes as u64;

        chunk_packets.push(Packet::BaselineChunk {
            epoch: config.epoch,
            snapshot_uuid: config.snapshot_uuid,
            chunk_index,
            total_chunks: 0, // Placeholder, updated below
            first_voxel_index: voxel_offset as u64,
            voxel_count: cur_voxel_count as u32,
            payload_len,
            decoded_target_bytes,
            chunk_xxhash64,
            payload,
        });

        voxel_offset += cur_voxel_count;
    }

    let total_chunks = chunk_packets.len() as u32;

    // Backfill total_chunks on all chunks
    for pkt in &mut chunk_packets {
        if let Packet::BaselineChunk {
            total_chunks: ref mut tc,
            ..
        } = pkt
        {
            *tc = total_chunks;
        }
    }

    // 1. BASELINE_BEGIN
    let begin_packet = Packet::BaselineBegin {
        epoch: config.epoch,
        snapshot_uuid: config.snapshot_uuid,
        snapshot_seq: config.snapshot_seq,
        min_pos,
        size,
        state_hash,
        palette_revision: config.palette_revision,
        total_chunks,
        total_encoded_bytes,
        total_decoded_bytes,
        compression_mode: config.compression_mode,
        palette_bits_per_block,
        biome_bits_per_quart,
        dimension: dimension.to_string(),
        block_palette: block_palette.clone(),
        biome_palette: biome_palette.clone(),
    };

    // 2. BASELINE_END
    let end_packet = Packet::BaselineEnd {
        epoch: config.epoch,
        snapshot_uuid: config.snapshot_uuid,
        snapshot_seq: config.snapshot_seq,
        total_chunks_sent: total_chunks,
        final_state_hash: state_hash,
        status: 0,
    };

    let mut packets = Vec::with_capacity(chunk_packets.len() + 4);
    packets.push(begin_packet);
    packets.extend(chunk_packets);

    // 3. Optional BASELINE_BLOCK_ENTITIES (Protocol v7 Raw NBT, chunked <= 256 KiB per frame
    //    so large modded scenes with thousands of block entities never exceed transport frame limits)
    const MAX_BLOCK_ENTITY_FRAME_BYTES: usize = 256 * 1024;
    if !block_entities.is_empty() {
        let mut batch: Vec<(IVec3, Vec<u8>)> = Vec::new();
        let mut batch_bytes: usize = 32; // header + epoch + uuid + count
        for (pos, nbt) in block_entities {
            let entry_bytes = 16 + nbt.len();
            if !batch.is_empty() && batch_bytes + entry_bytes > MAX_BLOCK_ENTITY_FRAME_BYTES {
                packets.push(Packet::BaselineBlockEntities {
                    epoch: config.epoch,
                    snapshot_uuid: config.snapshot_uuid,
                    entities: std::mem::take(&mut batch),
                });
                batch_bytes = 32;
            }
            batch_bytes += entry_bytes;
            batch.push((pos, nbt));
        }
        if !batch.is_empty() {
            packets.push(Packet::BaselineBlockEntities {
                epoch: config.epoch,
                snapshot_uuid: config.snapshot_uuid,
                entities: batch,
            });
        }
    }

    // 4. Optional BASELINE_STATIC_ENTITIES (chunked <= 256 per frame, sent before BASELINE_END
    //    so client BaselineAssembler::finalize validates and meshes voxels + static entities in one pass)
    const MAX_STATIC_ENTITIES_PER_FRAME: usize = 256;
    if !static_entities.is_empty() {
        let mut iter = static_entities.into_iter().peekable();
        while iter.peek().is_some() {
            let batch: Vec<_> = iter.by_ref().take(MAX_STATIC_ENTITIES_PER_FRAME).collect();
            packets.push(Packet::BaselineStaticEntities {
                epoch: config.epoch,
                snapshot_uuid: config.snapshot_uuid,
                entities: batch,
            });
        }
    }

    // 5. BASELINE_END must be sent after all payload chunks and entities
    packets.push(end_packet);

    Ok(BaselineStream {
        packets,
        state_hash,
        total_voxels,
        total_chunks,
        block_palette,
        biome_palette,
    })
}
