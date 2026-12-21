use glam::IVec3;
use mtk_sync::protocol::{CancelReason, Packet, ResyncReason};
use mtk_sync::BaselineAssembler;

fn make_begin(bits_per_block: u8, bits_per_quart: u8) -> Packet {
    Packet::BaselineBegin {
        epoch: 1,
        snapshot_uuid: [0x11; 16],
        snapshot_seq: 1,
        min_pos: IVec3::ZERO,
        size: IVec3::new(4, 4, 4),
        state_hash: 0,
        palette_revision: 1,
        total_chunks: 1,
        total_encoded_bytes: 64,
        total_decoded_bytes: 64,
        compression_mode: 0,
        palette_bits_per_block: bits_per_block,
        biome_bits_per_quart: bits_per_quart,
        dimension: "minecraft:overworld".to_string(),
        block_palette: vec!["minecraft:air".to_string(), "minecraft:stone".to_string()],
        biome_palette: vec!["minecraft:plains".to_string()],
    }
}

#[test]
fn baseline_assembler_rejects_invalid_bit_widths() {
    assert_eq!(
        BaselineAssembler::new(&make_begin(3, 1)).err(),
        Some(CancelReason::ReasonBadChunk)
    );
    assert_eq!(
        BaselineAssembler::new(&make_begin(8, 255)).err(),
        Some(CancelReason::ReasonBadChunk)
    );
    assert!(BaselineAssembler::new(&make_begin(8, 1)).is_ok());
}

#[test]
fn baseline_assembler_rejects_truncated_voxel_chunk() {
    let mut assembler = BaselineAssembler::new(&make_begin(8, 1)).expect("valid begin");
    // 64 voxels at 8 bits require 64 bytes, but chunk supplies only 10 bytes.
    let bad_chunk = Packet::BaselineChunk {
        epoch: 1,
        snapshot_uuid: [0x11; 16],
        chunk_index: 0,
        total_chunks: 1,
        first_voxel_index: 0,
        voxel_count: 64,
        payload_len: 10,
        decoded_target_bytes: 10,
        chunk_xxhash64: 0,
        payload: vec![0u8; 10],
    };
    assert_eq!(
        assembler.process_chunk(&bad_chunk),
        Err(ResyncReason::ChunkCorrupted)
    );
}
