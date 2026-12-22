use glam::IVec3;
use mtk_sync::protocol::*;
use mtk_sync::*;
use mtk_voxel::MesherConfig;
use mtk_voxel_storage::{
    compute_sparse_state_hash, compute_sparse_state_hash_for_storage, SparseBlockEntry,
};
use std::io::Write;

#[test]
fn test_handshake_welcome_verified_skip_rebuild() {
    let session = LiveSyncSession::new(Some(MesherConfig::default()), None, None);

    let welcome = Packet::Welcome {
        negotiated_version: 0x0003,
        server_uuid: [1u8; 16],
        epoch: 10,
        server_seq: 150,
        current_min: IVec3::new(0, 64, 0),
        current_size: IVec3::new(16, 16, 16),
        current_state_hash: 0x12345678,
        decision: SyncDecision::VerifiedSkipRebuild,
        message_or_dimension: "minecraft:overworld".to_string(),
    };

    session.process_packet_direct(welcome);

    assert_eq!(session.current_epoch(), 10);
    assert_eq!(session.current_sequence(), 150);
    assert_eq!(session.lifecycle(), SyncLifecycle::Live);

    let events = session.poll_events();
    assert!(events.iter().any(|e| matches!(
        e,
        SyncEvent::Verified {
            is_verified: true,
            ..
        }
    )));
    assert!(events
        .iter()
        .any(|e| matches!(e, SyncEvent::Handshake { sequence: 150, .. })));
}

#[test]
fn test_baseline_assembly_and_meshing() {
    let session = LiveSyncSession::new(Some(MesherConfig::default()), None, None);

    let min_pos = IVec3::new(0, 0, 0);
    let size = IVec3::new(2, 2, 2);
    let total_voxels = 8;
    let block_palette = vec!["minecraft:air".to_string(), "minecraft:stone".to_string()];
    let biome_palette = vec!["minecraft:plains".to_string()];

    // Single voxel of stone at (0, 0, 0), rest air
    let mut raw_voxels = vec![0u8; total_voxels];
    raw_voxels[0] = 1; // stone

    // Compress using Zstd
    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 1).unwrap();
    encoder.write_all(&raw_voxels).unwrap();
    let compressed = encoder.finish().unwrap();

    let mut chunk_hasher = xxhash_rust::xxh64::Xxh64::new(0);
    chunk_hasher.update(&compressed);
    let chunk_hash = chunk_hasher.digest();

    let expected_state_hash = compute_sparse_state_hash(
        min_pos,
        size,
        "minecraft:overworld",
        [SparseBlockEntry {
            rel_x: 0,
            rel_y: 0,
            rel_z: 0,
            state: "minecraft:stone",
            biome: "minecraft:plains",
            entity_json: None,
        }],
        &[],
    );

    // 1. Send Welcome -> FullBaselineRequired
    session.process_packet_direct(Packet::Welcome {
        negotiated_version: 3,
        server_uuid: [2u8; 16],
        epoch: 1,
        server_seq: 10,
        current_min: min_pos,
        current_size: size,
        current_state_hash: expected_state_hash,
        decision: SyncDecision::FullBaselineRequired,
        message_or_dimension: "minecraft:overworld".to_string(),
    });
    assert_eq!(session.lifecycle(), SyncLifecycle::ReceivingBaseline);

    // 2. BaselineBegin
    session.process_packet_direct(Packet::BaselineBegin {
        epoch: 1,
        snapshot_uuid: [3u8; 16],
        snapshot_seq: 10,
        min_pos,
        size,
        state_hash: expected_state_hash,
        palette_revision: 1,
        total_chunks: 1,
        total_encoded_bytes: compressed.len() as u64,
        total_decoded_bytes: 8,
        compression_mode: 1,
        palette_bits_per_block: 8,
        biome_bits_per_quart: 8,
        dimension: "minecraft:overworld".to_string(),
        block_palette,
        biome_palette,
    });

    // 3. BaselineChunk
    session.process_packet_direct(Packet::BaselineChunk {
        epoch: 1,
        snapshot_uuid: [3u8; 16],
        chunk_index: 0,
        total_chunks: 1,
        first_voxel_index: 0,
        voxel_count: 8,
        payload_len: compressed.len() as u32,
        decoded_target_bytes: 8,
        chunk_xxhash64: chunk_hash,
        payload: compressed,
    });

    // 4. BaselineEnd
    session.process_packet_direct(Packet::BaselineEnd {
        epoch: 1,
        snapshot_uuid: [3u8; 16],
        snapshot_seq: 10,
        total_chunks_sent: 1,
        final_state_hash: expected_state_hash,
        status: 0,
    });

    // State machine should transition to Live and emit WorldMeshReady
    assert_eq!(session.lifecycle(), SyncLifecycle::Live);
    let events = session.poll_events();
    let has_mesh = events
        .iter()
        .any(|e| matches!(e, SyncEvent::WorldMeshReady { .. }));
    assert!(
        has_mesh,
        "WorldMeshReady must be emitted upon successful baseline assembly"
    );
}

#[test]
fn test_delta_staging_and_replay_after_baseline() {
    let session = LiveSyncSession::new(Some(MesherConfig::default()), None, None);

    let min_pos = IVec3::new(0, 0, 0);
    let size = IVec3::new(2, 2, 2);
    let raw_voxels = vec![0u8; 8];

    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 1).unwrap();
    encoder.write_all(&raw_voxels).unwrap();
    let compressed = encoder.finish().unwrap();

    let mut chunk_hasher = xxhash_rust::xxh64::Xxh64::new(0);
    chunk_hasher.update(&compressed);
    let chunk_hash = chunk_hasher.digest();

    let expected_state_hash = compute_sparse_state_hash(
        min_pos,
        size,
        "minecraft:overworld",
        std::iter::empty::<SparseBlockEntry>(),
        &[],
    );

    // Welcome
    session.process_packet_direct(Packet::Welcome {
        negotiated_version: 3,
        server_uuid: [2u8; 16],
        epoch: 1,
        server_seq: 20,
        current_min: min_pos,
        current_size: size,
        current_state_hash: expected_state_hash,
        decision: SyncDecision::FullBaselineRequired,
        message_or_dimension: "minecraft:overworld".to_string(),
    });

    // BaselineBegin
    session.process_packet_direct(Packet::BaselineBegin {
        epoch: 1,
        snapshot_uuid: [5u8; 16],
        snapshot_seq: 20,
        min_pos,
        size,
        state_hash: expected_state_hash,
        palette_revision: 1,
        total_chunks: 1,
        total_encoded_bytes: compressed.len() as u64,
        total_decoded_bytes: 8,
        compression_mode: 1,
        palette_bits_per_block: 8,
        biome_bits_per_quart: 8,
        dimension: "minecraft:overworld".to_string(),
        block_palette: vec!["minecraft:air".to_string(), "minecraft:dirt".to_string()],
        biome_palette: vec!["minecraft:plains".to_string()],
    });

    // In-flight Delta arriving during baseline download (seq = 21)
    session.process_packet_direct(Packet::DeltaOp {
        epoch: 1,
        seq_id: 21,
        palette_revision: 1,
        count: 1,
        batch_xxhash64: compute_delta_batch_hash(&[DeltaChangeEntry {
            rel_pos: IVec3::new(1, 1, 1),
            state_id: 1, // dirt
        }]),
        changes: vec![DeltaChangeEntry {
            rel_pos: IVec3::new(1, 1, 1),
            state_id: 1,
        }],
    });

    // BaselineChunk
    session.process_packet_direct(Packet::BaselineChunk {
        epoch: 1,
        snapshot_uuid: [5u8; 16],
        chunk_index: 0,
        total_chunks: 1,
        first_voxel_index: 0,
        voxel_count: 8,
        payload_len: compressed.len() as u32,
        decoded_target_bytes: 8,
        chunk_xxhash64: chunk_hash,
        payload: compressed,
    });

    // BaselineEnd
    session.process_packet_direct(Packet::BaselineEnd {
        epoch: 1,
        snapshot_uuid: [5u8; 16],
        snapshot_seq: 20,
        total_chunks_sent: 1,
        final_state_hash: expected_state_hash,
        status: 0,
    });

    assert_eq!(session.lifecycle(), SyncLifecycle::Live);
    assert_eq!(session.current_sequence(), 21);

    // Verify dirt was applied from replayed delta!
    let blk = session.world.read().unwrap().get_block(1, 1, 1).to_string();
    assert_eq!(blk, "minecraft:dirt");
}

#[test]
fn test_staged_palette_update_delta_and_block_entity_replayed_after_baseline() {
    let session = LiveSyncSession::new(Some(MesherConfig::default()), None, None);

    let min_pos = IVec3::new(0, 0, 0);
    let size = IVec3::new(2, 2, 2);
    let raw_voxels = vec![0u8; 8];

    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 1).unwrap();
    encoder.write_all(&raw_voxels).unwrap();
    let compressed = encoder.finish().unwrap();

    let mut chunk_hasher = xxhash_rust::xxh64::Xxh64::new(0);
    chunk_hasher.update(&compressed);
    let chunk_hash = chunk_hasher.digest();

    let expected_state_hash = compute_sparse_state_hash(
        min_pos,
        size,
        "minecraft:overworld",
        std::iter::empty::<SparseBlockEntry>(),
        &[],
    );

    session.process_packet_direct(Packet::Welcome {
        negotiated_version: 4,
        server_uuid: [9u8; 16],
        epoch: 1,
        server_seq: 20,
        current_min: min_pos,
        current_size: size,
        current_state_hash: expected_state_hash,
        decision: SyncDecision::FullBaselineRequired,
        message_or_dimension: "minecraft:overworld".to_string(),
    });

    session.process_packet_direct(Packet::BaselineBegin {
        epoch: 1,
        snapshot_uuid: [8u8; 16],
        snapshot_seq: 20,
        min_pos,
        size,
        state_hash: expected_state_hash,
        palette_revision: 1,
        total_chunks: 1,
        total_encoded_bytes: compressed.len() as u64,
        total_decoded_bytes: 8,
        compression_mode: 1,
        palette_bits_per_block: 8,
        biome_bits_per_quart: 8,
        dimension: "minecraft:overworld".to_string(),
        block_palette: vec!["minecraft:air".to_string()],
        biome_palette: vec!["minecraft:plains".to_string()],
    });

    session.process_packet_direct(Packet::BaselineChunk {
        epoch: 1,
        snapshot_uuid: [8u8; 16],
        chunk_index: 0,
        total_chunks: 1,
        first_voxel_index: 0,
        voxel_count: 8,
        payload_len: compressed.len() as u32,
        decoded_target_bytes: 8,
        chunk_xxhash64: chunk_hash,
        payload: compressed,
    });

    // In-flight PaletteUpdate (S+1), DeltaOp (S+2), and DeltaBlockEntity (S+3) during baseline.
    session.process_packet_direct(Packet::PaletteUpdate {
        epoch: 1,
        seq_id: 21,
        base_revision: 1,
        new_revision: 2,
        entries: vec![(1, "minecraft:gold_block".to_string())],
    });
    let change = DeltaChangeEntry {
        rel_pos: IVec3::new(1, 1, 1),
        state_id: 1,
    };
    session.process_packet_direct(Packet::DeltaOp {
        epoch: 1,
        seq_id: 22,
        palette_revision: 2,
        count: 1,
        batch_xxhash64: compute_delta_batch_hash(std::slice::from_ref(&change)),
        changes: vec![change],
    });
    let pot_data = mtk_model::BlockEntityData::DecoratedPot {
        sherds: [
            Some("minecraft:archer_pottery_sherd".to_string()),
            None,
            None,
            None,
        ],
    };
    let mut pot_nbt = Vec::new();
    pot_nbt.push(10);
    pot_nbt.extend_from_slice(&0u16.to_be_bytes());
    pot_nbt.push(8);
    pot_nbt.extend_from_slice(&2u16.to_be_bytes());
    pot_nbt.extend_from_slice(b"id");
    let id = b"minecraft:decorated_pot";
    pot_nbt.extend_from_slice(&(id.len() as u16).to_be_bytes());
    pot_nbt.extend_from_slice(id);
    pot_nbt.push(9);
    pot_nbt.extend_from_slice(&6u16.to_be_bytes());
    pot_nbt.extend_from_slice(b"sherds");
    pot_nbt.push(8);
    pot_nbt.extend_from_slice(&4u32.to_be_bytes());
    for s in [
        "minecraft:archer_pottery_sherd",
        "minecraft:brick",
        "minecraft:brick",
        "minecraft:brick",
    ] {
        pot_nbt.extend_from_slice(&(s.len() as u16).to_be_bytes());
        pot_nbt.extend_from_slice(s.as_bytes());
    }
    pot_nbt.push(0);

    session.process_packet_direct(Packet::DeltaBlockEntity {
        epoch: 1,
        seq_id: 23,
        rel_pos: IVec3::new(1, 1, 1),
        nbt_payload: Some(pot_nbt),
    });

    session.process_packet_direct(Packet::BaselineEnd {
        epoch: 1,
        snapshot_uuid: [8u8; 16],
        snapshot_seq: 20,
        total_chunks_sent: 1,
        final_state_hash: expected_state_hash,
        status: 0,
    });

    let events = session.poll_events();
    assert!(
        !events.iter().any(|e| matches!(e, SyncEvent::Warning(_) | SyncEvent::Error(_))),
        "staged PaletteUpdate + DeltaOp + DeltaBlockEntity must replay cleanly without gap warnings/errors: {events:?}"
    );
    assert_eq!(session.lifecycle(), SyncLifecycle::Live);
    assert_eq!(session.current_sequence(), 23);

    let storage = session.get_storage();
    assert_eq!(storage.get_block(1, 1, 1), "minecraft:gold_block");
    assert_eq!(storage.get_block_entity(1, 1, 1), Some(&pot_data));
}

#[test]
fn test_baseline_and_delta_entity_integration() {
    let session = LiveSyncSession::new(Some(MesherConfig::default()), None, None);

    let min_pos = IVec3::new(0, 0, 0);
    let size = IVec3::new(2, 2, 2);
    let raw_voxels = vec![1u8; 8]; // all decorated pots (state 1)

    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 1).unwrap();
    encoder.write_all(&raw_voxels).unwrap();
    let compressed = encoder.finish().unwrap();

    let mut chunk_hasher = xxhash_rust::xxh64::Xxh64::new(0);
    chunk_hasher.update(&compressed);
    let chunk_hash = chunk_hasher.digest();

    let pot_state = "minecraft:decorated_pot[facing=north]";
    let pot_data = mtk_model::BlockEntityData::DecoratedPot {
        sherds: [
            Some("minecraft:archer_pottery_sherd".to_string()),
            Some("minecraft:prize_pottery_sherd".to_string()),
            None,
            None,
        ],
    };
    let mut expected_storage = mtk_voxel_storage::VoxelStorage::new();
    for y in 0..2 {
        for z in 0..2 {
            for x in 0..2 {
                expected_storage.set_block(x, y, z, pot_state, Some("minecraft:plains"));
            }
        }
    }
    let sec = expected_storage
        .sections
        .get_mut(&IVec3::new(0, 0, 0))
        .unwrap();
    sec.set_block_entity(0, Some(pot_data.clone()));
    let expected_state_hash = compute_sparse_state_hash_for_storage(
        &expected_storage,
        min_pos,
        size,
        "minecraft:overworld",
    );

    // 1. Welcome
    session.process_packet_direct(Packet::Welcome {
        negotiated_version: 3,
        server_uuid: [6u8; 16],
        epoch: 1,
        server_seq: 10,
        current_min: min_pos,
        current_size: size,
        current_state_hash: expected_state_hash,
        decision: SyncDecision::FullBaselineRequired,
        message_or_dimension: "minecraft:overworld".to_string(),
    });

    // 2. BaselineBegin
    session.process_packet_direct(Packet::BaselineBegin {
        epoch: 1,
        snapshot_uuid: [7u8; 16],
        snapshot_seq: 10,
        min_pos,
        size,
        state_hash: expected_state_hash,
        palette_revision: 1,
        total_chunks: 1,
        total_encoded_bytes: compressed.len() as u64,
        total_decoded_bytes: 8,
        compression_mode: 1,
        palette_bits_per_block: 8,
        biome_bits_per_quart: 8,
        dimension: "minecraft:overworld".to_string(),
        block_palette: vec!["minecraft:air".to_string(), pot_state.to_string()],
        biome_palette: vec!["minecraft:plains".to_string()],
    });

    let encode_pot_nbt = |sherds: [&str; 4]| -> Vec<u8> {
        let mut buf = Vec::new();
        // Root TAG_Compound ("")
        buf.push(10);
        buf.extend_from_slice(&0u16.to_be_bytes());
        // TAG_String "id" = "minecraft:decorated_pot"
        buf.push(8);
        buf.extend_from_slice(&2u16.to_be_bytes());
        buf.extend_from_slice(b"id");
        let id = b"minecraft:decorated_pot";
        buf.extend_from_slice(&(id.len() as u16).to_be_bytes());
        buf.extend_from_slice(id);
        // TAG_List "sherds" of TAG_String (4 entries)
        buf.push(9);
        buf.extend_from_slice(&6u16.to_be_bytes());
        buf.extend_from_slice(b"sherds");
        buf.push(8);
        buf.extend_from_slice(&4u32.to_be_bytes());
        for s in sherds {
            buf.extend_from_slice(&(s.len() as u16).to_be_bytes());
            buf.extend_from_slice(s.as_bytes());
        }
        buf.push(0); // TAG_End
        buf
    };

    // 3. BaselineBlockEntities (raw NBT bytes decoded on client via mtk-save SSOT)
    session.process_packet_direct(Packet::BaselineBlockEntities {
        epoch: 1,
        snapshot_uuid: [7u8; 16],
        entities: vec![(
            IVec3::new(0, 0, 0),
            encode_pot_nbt([
                "minecraft:archer_pottery_sherd",
                "minecraft:prize_pottery_sherd",
                "minecraft:brick",
                "minecraft:brick",
            ]),
        )],
    });

    // 4. BaselineChunk
    session.process_packet_direct(Packet::BaselineChunk {
        epoch: 1,
        snapshot_uuid: [7u8; 16],
        chunk_index: 0,
        total_chunks: 1,
        first_voxel_index: 0,
        voxel_count: 8,
        payload_len: compressed.len() as u32,
        decoded_target_bytes: 8,
        chunk_xxhash64: chunk_hash,
        payload: compressed,
    });

    // 5. BaselineEnd
    session.process_packet_direct(Packet::BaselineEnd {
        epoch: 1,
        snapshot_uuid: [7u8; 16],
        snapshot_seq: 10,
        total_chunks_sent: 1,
        final_state_hash: expected_state_hash,
        status: 0,
    });

    assert_eq!(session.lifecycle(), SyncLifecycle::Live);

    // Verify baseline entity is loaded in section (0, 0, 0)
    {
        let world = session.world.read().unwrap();
        let sec = world
            .storage
            .sections
            .get(&IVec3::new(0, 0, 0))
            .expect("Section (0,0,0) must exist");
        let entity = sec
            .get_block_entity(0)
            .expect("Entity at local 0 must exist");
        assert_eq!(*entity, pot_data);
    }

    // 6. Send DeltaBlockEntity for (1, 1, 1)
    let new_pot_data = mtk_model::BlockEntityData::DecoratedPot {
        sherds: [
            Some("minecraft:miner_pottery_sherd".to_string()),
            None,
            None,
            None,
        ],
    };
    session.process_packet_direct(Packet::DeltaBlockEntity {
        epoch: 1,
        seq_id: 11,
        rel_pos: IVec3::new(1, 1, 1),
        nbt_payload: Some(encode_pot_nbt([
            "minecraft:miner_pottery_sherd",
            "minecraft:brick",
            "minecraft:brick",
            "minecraft:brick",
        ])),
    });

    // Verify DeltaBlockEntity updated section
    {
        let world = session.world.read().unwrap();
        let sec = world
            .storage
            .sections
            .get(&IVec3::new(0, 0, 0))
            .expect("Section (0,0,0) must exist");
        let local_1_1_1 = 1 | (1 << 8) | (1 << 4); // x + y*256 + z*16
        let entity = sec
            .get_block_entity(local_1_1_1)
            .expect("Entity at (1,1,1) must exist");
        assert_eq!(*entity, new_pot_data);
    }

    // 7. Send DeltaBlockEntity with None to delete entity at (0, 0, 0)
    session.process_packet_direct(Packet::DeltaBlockEntity {
        epoch: 1,
        seq_id: 12,
        rel_pos: IVec3::new(0, 0, 0),
        nbt_payload: None,
    });

    {
        let world = session.world.read().unwrap();
        let sec = world
            .storage
            .sections
            .get(&IVec3::new(0, 0, 0))
            .expect("Section (0,0,0) must exist");
        assert_eq!(sec.get_block_entity(0), None);
    }
}

#[test]
fn test_wss_url_tls_support() {
    // Attempting to connect to a non-existent port with wss:// must proceed to network I/O
    // (i.e. Io Error like ConnectionRefused) rather than failing immediately with
    // `Url("wss scheme is not supported without a TLS feature enabled")`.
    let err = tungstenite::connect("wss://127.0.0.1:59997").unwrap_err();
    match err {
        tungstenite::Error::Io(_) => {
            // Expected: TLS stack initialized and attempted TCP connect!
        }
        other => {
            let msg = other.to_string();
            assert!(
                !msg.contains("not supported without a TLS feature enabled"),
                "Tungstenite should support wss with rustls feature, got: {msg}"
            );
        }
    }
}

#[test]
fn test_rolling_region_baseline_omits_section_cache_and_supports_delta_rebuild() {
    let cfg = MesherConfig {
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        ..Default::default()
    };
    let session = LiveSyncSession::new(Some(cfg), None, None);
    session.set_region_chunks(1);

    let min_pos = IVec3::new(0, 0, 0);
    let size = IVec3::new(32, 1, 16); // spans chunk (0,0) and chunk (1,0)
    let total_voxels = (size.x * size.y * size.z) as usize;
    let block_palette = vec!["minecraft:air".to_string(), "minecraft:stone".to_string()];
    let biome_palette = vec!["minecraft:plains".to_string()];

    // Place a stone block at x=15 (border of chunk 0,0) and x=16 (border of chunk 1,0)
    // using YZX voxel order: index = x + size.x * (z + size.z * y)
    let mut raw_voxels = vec![0u8; total_voxels];
    let idx_15 = 15usize;
    let idx_16 = 16usize;
    raw_voxels[idx_15] = 1;
    raw_voxels[idx_16] = 1;

    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 1).unwrap();
    encoder.write_all(&raw_voxels).unwrap();
    let compressed = encoder.finish().unwrap();

    let mut chunk_hasher = xxhash_rust::xxh64::Xxh64::new(0);
    chunk_hasher.update(&compressed);
    let chunk_hash = chunk_hasher.digest();

    let expected_state_hash = compute_sparse_state_hash(
        min_pos,
        size,
        "minecraft:overworld",
        [
            SparseBlockEntry {
                rel_x: 15,
                rel_y: 0,
                rel_z: 0,
                state: "minecraft:stone",
                biome: "minecraft:plains",
                entity_json: None,
            },
            SparseBlockEntry {
                rel_x: 16,
                rel_y: 0,
                rel_z: 0,
                state: "minecraft:stone",
                biome: "minecraft:plains",
                entity_json: None,
            },
        ],
        &[],
    );

    session.process_packet_direct(Packet::Welcome {
        negotiated_version: 3,
        server_uuid: [7u8; 16],
        epoch: 1,
        server_seq: 1,
        current_min: min_pos,
        current_size: size,
        current_state_hash: expected_state_hash,
        decision: SyncDecision::FullBaselineRequired,
        message_or_dimension: "minecraft:overworld".to_string(),
    });

    session.process_packet_direct(Packet::BaselineBegin {
        epoch: 1,
        snapshot_uuid: [8u8; 16],
        snapshot_seq: 1,
        min_pos,
        size,
        state_hash: expected_state_hash,
        palette_revision: 1,
        total_chunks: 1,
        total_encoded_bytes: compressed.len() as u64,
        total_decoded_bytes: total_voxels as u64,
        compression_mode: 1,
        palette_bits_per_block: 8,
        biome_bits_per_quart: 8,
        dimension: "minecraft:overworld".to_string(),
        block_palette,
        biome_palette,
    });

    session.process_packet_direct(Packet::BaselineChunk {
        epoch: 1,
        snapshot_uuid: [8u8; 16],
        chunk_index: 0,
        total_chunks: 1,
        first_voxel_index: 0,
        voxel_count: total_voxels as u32,
        payload_len: compressed.len() as u32,
        decoded_target_bytes: total_voxels as u32,
        chunk_xxhash64: chunk_hash,
        payload: compressed,
    });

    session.process_packet_direct(Packet::BaselineEnd {
        epoch: 1,
        snapshot_uuid: [8u8; 16],
        snapshot_seq: 1,
        total_chunks_sent: 1,
        final_state_hash: expected_state_hash,
        status: 0,
    });

    assert_eq!(session.lifecycle(), SyncLifecycle::Live);

    // 1. Rolling baseline MUST NOT retain `section_mesh_cache` in RAM!
    {
        let w = session.world.read().unwrap();
        assert!(
            w.get_section_cache().is_empty(),
            "rolling region baseline must keep section_mesh_cache empty"
        );
    }

    // 2. Both regions (0,0) and (1,0) must have been emitted with shared face culled (5 faces each).
    let events = session.poll_events_coalesced();
    let region_event = events
        .into_iter()
        .find_map(|e| match e {
            SyncEvent::RegionMeshesReady { regions, .. } => Some(regions),
            _ => None,
        })
        .expect("RegionMeshesReady event must be emitted");
    assert_eq!(region_event.len(), 2);
    for ((rx, rz), mesh_opt) in &region_event {
        let m = mesh_opt.as_ref().expect("region mesh");
        assert_eq!(
            m.face_count(),
            5,
            "region ({rx},{rz}) shared neighbor face must be culled"
        );
    }

    // 3. Subsequent DeltaOp removing block (16,0,0) must expose the neighbor face in region (0,0)
    //    and empty region (1,0), even though section_mesh_cache was empty!
    let delta_changes = vec![DeltaChangeEntry {
        rel_pos: IVec3::new(16, 0, 0),
        state_id: 0, // air
    }];
    session.process_packet_direct(Packet::DeltaOp {
        epoch: 1,
        seq_id: 2,
        palette_revision: 1,
        count: delta_changes.len() as u16,
        batch_xxhash64: compute_delta_batch_hash(&delta_changes),
        changes: delta_changes,
    });
    let updated = {
        let mut w = session.world.write().unwrap();
        w.rebuild_dirty_regions(1).unwrap()
    };
    let map: std::collections::HashMap<(i32, i32), Option<mtk_core::MeshData>> =
        updated.into_iter().collect();
    assert_eq!(
        map.get(&(0, 0))
            .and_then(|m| m.as_ref())
            .map(|m| m.face_count()),
        Some(6),
        "region (0,0) must regain its 6th face after neighbor block deletion"
    );
    assert!(
        map.get(&(1, 0)).and_then(|m| m.as_ref()).is_none(),
        "region (1,0) should become empty (None) after its only block was deleted"
    );
}

fn send_direct_baseline(
    session: &LiveSyncSession,
    epoch: u64,
    snapshot_seq: u64,
    snapshot_uuid: [u8; 16],
    min_pos: IVec3,
    size: IVec3,
    solid_world_coords: &[IVec3],
) {
    let total_voxels = (size.x * size.y * size.z) as usize;
    let mut raw_indices = vec![0u16; total_voxels];
    for &p in solid_world_coords {
        let rel = p - min_pos;
        if rel.x >= 0
            && rel.x < size.x
            && rel.y >= 0
            && rel.y < size.y
            && rel.z >= 0
            && rel.z < size.z
        {
            let idx = (rel.y as usize) * (size.z as usize * size.x as usize)
                + (rel.z as usize) * (size.x as usize)
                + (rel.x as usize);
            raw_indices[idx] = 1;
        }
    }
    let palette = vec!["minecraft:air".to_string(), "minecraft:stone".to_string()];

    let mut expected_storage = mtk_voxel_storage::VoxelStorage::new();
    expected_storage.set_bounds(min_pos.x, min_pos.y, min_pos.z, size.x, size.y, size.z);
    for &p in solid_world_coords {
        if expected_storage.contains(p.x, p.y, p.z) {
            expected_storage.set_block(p.x, p.y, p.z, "minecraft:stone", None);
        }
    }
    let expected_state_hash = compute_sparse_state_hash_for_storage(
        &expected_storage,
        min_pos,
        size,
        "minecraft:overworld",
    );

    let packed_raw: Vec<u8> = raw_indices.iter().map(|&v| v as u8).collect();
    let compressed = zstd::bulk::compress(&packed_raw, 1).expect("zstd compress");
    let chunk_hash = xxhash_rust::xxh64::xxh64(&compressed, 0);

    session.process_packet_direct(Packet::BaselineBegin {
        epoch,
        snapshot_uuid,
        snapshot_seq,
        min_pos,
        size,
        state_hash: expected_state_hash,
        palette_revision: 1,
        total_chunks: 1,
        total_encoded_bytes: compressed.len() as u64,
        total_decoded_bytes: total_voxels as u64,
        compression_mode: 1,
        palette_bits_per_block: 8,
        biome_bits_per_quart: 0,
        dimension: "minecraft:overworld".to_string(),
        block_palette: palette,
        biome_palette: vec!["minecraft:plains".to_string()],
    });
    session.process_packet_direct(Packet::BaselineChunk {
        epoch,
        snapshot_uuid,
        chunk_index: 0,
        total_chunks: 1,
        first_voxel_index: 0,
        voxel_count: total_voxels as u32,
        payload_len: compressed.len() as u32,
        decoded_target_bytes: total_voxels as u32,
        chunk_xxhash64: chunk_hash,
        payload: compressed,
    });
    session.process_packet_direct(Packet::BaselineEnd {
        epoch,
        snapshot_uuid,
        snapshot_seq,
        total_chunks_sent: 1,
        final_state_hash: expected_state_hash,
        status: 0,
    });
}

#[test]
fn fixed_anchor_baseline_resize_only_rebuilds_changed_regions() {
    let cfg = MesherConfig {
        origin_anchor: mtk_voxel_storage::OriginAnchor::FixedWorld([0.0, 0.0, 0.0]),
        ..Default::default()
    };
    let session = LiveSyncSession::new(Some(cfg), None, None);
    session.set_region_chunks(1);

    let initial_blocks = vec![
        IVec3::new(0, 0, 0),
        IVec3::new(16, 0, 0),
        IVec3::new(32, 0, 0),
    ];
    // Baseline 1: regions (0,0), (1,0), (2,0)
    send_direct_baseline(
        &session,
        1,
        1,
        [1u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(48, 2, 2),
        &initial_blocks,
    );
    let ev1 = session.poll_events_coalesced();
    let (full1, regs1) = ev1
        .into_iter()
        .find_map(|e| match e {
            SyncEvent::RegionMeshesReady {
                is_full_sync,
                regions,
                ..
            } => Some((is_full_sync, regions)),
            _ => None,
        })
        .expect("initial baseline must emit RegionMeshesReady");
    assert!(full1, "initial baseline must be a full sync");
    let coords1: std::collections::BTreeSet<(i32, i32)> =
        regs1.into_iter().map(|(c, _)| c).collect();
    assert_eq!(coords1, [(0, 0), (1, 0), (2, 0)].into_iter().collect());

    // Baseline 2: expand selection to include region (3,0) while leaving (0,0) and (1,0) untouched.
    let expanded_blocks = vec![
        IVec3::new(0, 0, 0),
        IVec3::new(16, 0, 0),
        IVec3::new(32, 0, 0),
        IVec3::new(48, 0, 0),
    ];
    send_direct_baseline(
        &session,
        1,
        2,
        [2u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(64, 2, 2),
        &expanded_blocks,
    );
    let ev2 = session.poll_events_coalesced();
    let (full2, regs2) = ev2
        .into_iter()
        .find_map(|e| match e {
            SyncEvent::RegionMeshesReady {
                is_full_sync,
                regions,
                ..
            } => Some((is_full_sync, regions)),
            _ => None,
        })
        .expect("expanded baseline must emit incremental RegionMeshesReady");
    assert!(
        !full2,
        "fixed-anchor expansion must take incremental path (is_full_sync=false)"
    );
    let coords2: std::collections::BTreeSet<(i32, i32)> =
        regs2.into_iter().map(|(c, _)| c).collect();
    assert!(coords2.contains(&(3, 0)), "new region (3,0) must be built");
    assert!(
        !coords2.contains(&(0, 0)) && !coords2.contains(&(1, 0)),
        "untouched interior regions (0,0) and (1,0) must not be remeshed: {coords2:?}"
    );

    // Baseline 3: shrink back to remove region (3,0)
    send_direct_baseline(
        &session,
        1,
        3,
        [3u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(48, 2, 2),
        &initial_blocks,
    );
    let ev3 = session.poll_events_coalesced();
    let (full3, regs3) = ev3
        .into_iter()
        .find_map(|e| match e {
            SyncEvent::RegionMeshesReady {
                is_full_sync,
                regions,
                ..
            } => Some((is_full_sync, regions)),
            _ => None,
        })
        .expect("shrunk baseline must emit incremental RegionMeshesReady");
    assert!(!full3, "fixed-anchor shrink must stay incremental");
    let map3: std::collections::HashMap<(i32, i32), Option<mtk_core::MeshData>> =
        regs3.into_iter().collect();
    assert!(
        map3.get(&(3, 0)).is_some_and(|m| m.is_none()),
        "removed region (3,0) must be emitted as None"
    );
    assert!(
        !map3.contains_key(&(0, 0)) && !map3.contains_key(&(1, 0)),
        "untouched regions (0,0) and (1,0) must stay untouched on shrink: {:?}",
        map3.keys().collect::<Vec<_>>()
    );

    // Baseline 4: identical resend must emit zero RegionMeshesReady events
    send_direct_baseline(
        &session,
        1,
        4,
        [4u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(48, 2, 2),
        &initial_blocks,
    );
    let ev4 = session.poll_events_coalesced();
    assert!(
        !ev4.iter()
            .any(|e| matches!(e, SyncEvent::RegionMeshesReady { .. })),
        "no-op baseline must not re-emit RegionMeshesReady"
    );

    // Baseline 5: changing region_chunks granularity must fall back to full sync
    session.set_region_chunks(2);
    send_direct_baseline(
        &session,
        1,
        5,
        [5u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(48, 2, 2),
        &initial_blocks,
    );
    let ev5 = session.poll_events_coalesced();
    let full5 = ev5
        .into_iter()
        .find_map(|e| match e {
            SyncEvent::RegionMeshesReady { is_full_sync, .. } => Some(is_full_sync),
            _ => None,
        })
        .expect("partitioning change must emit RegionMeshesReady");
    assert!(full5, "changing region_chunks must trigger full sync");
}

#[test]
fn fixed_anchor_unified_baseline_resize_reuses_section_cache() {
    let cfg = MesherConfig {
        origin_anchor: mtk_voxel_storage::OriginAnchor::FixedWorld([0.0, 0.0, 0.0]),
        ..Default::default()
    };
    let session = LiveSyncSession::new(Some(cfg), None, None);
    session.set_region_chunks(0);

    let initial_blocks = vec![
        IVec3::new(0, 0, 0),
        IVec3::new(16, 0, 0),
        IVec3::new(32, 0, 0),
    ];
    send_direct_baseline(
        &session,
        1,
        1,
        [11u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(48, 2, 2),
        &initial_blocks,
    );
    let _ = session.poll_events_coalesced();

    let sec0_arc_before = {
        let w = session.world.read().unwrap();
        std::sync::Arc::clone(
            w.get_section_cache()
                .get(&IVec3::ZERO)
                .expect("sec (0,0,0) cached"),
        )
    };

    // Expand to include section (3,0,0): section (0,0,0) must keep the exact same Arc<MeshData>
    let expanded_blocks = vec![
        IVec3::new(0, 0, 0),
        IVec3::new(16, 0, 0),
        IVec3::new(32, 0, 0),
        IVec3::new(48, 0, 0),
    ];
    send_direct_baseline(
        &session,
        1,
        2,
        [12u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(64, 2, 2),
        &expanded_blocks,
    );
    let ev2 = session.poll_events_coalesced();
    assert!(
        ev2.iter()
            .any(|e| matches!(e, SyncEvent::WorldMeshReady { .. })),
        "unified incremental expansion must emit updated WorldMeshReady"
    );

    let sec0_arc_after = {
        let w = session.world.read().unwrap();
        assert!(w.get_section_cache().contains_key(&IVec3::new(3, 0, 0)));
        std::sync::Arc::clone(
            w.get_section_cache()
                .get(&IVec3::ZERO)
                .expect("sec (0,0,0) still cached"),
        )
    };
    assert!(
        std::sync::Arc::ptr_eq(&sec0_arc_before, &sec0_arc_after),
        "untouched interior section (0,0,0) must reuse its cached Arc<MeshData>"
    );

    // Identical resend must emit no WorldMeshReady
    send_direct_baseline(
        &session,
        1,
        3,
        [13u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(64, 2, 2),
        &expanded_blocks,
    );
    let ev3 = session.poll_events_coalesced();
    assert!(
        !ev3.iter()
            .any(|e| matches!(e, SyncEvent::WorldMeshReady { .. })),
        "identical unified baseline must not re-emit WorldMeshReady"
    );
}

#[test]
fn verified_skip_rebuild_enables_immediate_incremental_region_resize() {
    let cfg = MesherConfig {
        origin_anchor: mtk_voxel_storage::OriginAnchor::FixedWorld([0.0, 0.0, 0.0]),
        ..Default::default()
    };
    let session = LiveSyncSession::new(Some(cfg), None, None);
    session.set_region_chunks(1);

    // Seed storage from a restored point cloud (simulating reopened .blend reconnect)
    let mut seeded = mtk_voxel_storage::VoxelStorage::new();
    seeded.set_bounds(0, 0, 0, 48, 2, 2);
    seeded.set_block(0, 0, 0, "minecraft:stone", None);
    seeded.set_block(16, 0, 0, "minecraft:stone", None);
    seeded.set_block(32, 0, 0, "minecraft:stone", None);
    let cloud = seeded.to_point_cloud(&mtk_voxel_storage::VoxelTransform {
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        ..Default::default()
    });
    session.load_from_point_cloud(&cloud);

    // Server verifies 0ms reconnect -> enters Live without baseline rebuild
    session.process_packet_direct(Packet::Welcome {
        negotiated_version: mtk_sync::PROTOCOL_VERSION as u16,
        server_uuid: [9u8; 16],
        epoch: 1,
        server_seq: 10,
        current_min: IVec3::new(0, 0, 0),
        current_size: IVec3::new(48, 2, 2),
        current_state_hash: 0x1234,
        decision: SyncDecision::VerifiedSkipRebuild,
        message_or_dimension: "minecraft:overworld".to_string(),
    });
    let _ = session.poll_events_coalesced();

    // Immediately expand selection: must take incremental path and skip untouched (0,0) and (1,0)
    send_direct_baseline(
        &session,
        1,
        11,
        [21u8; 16],
        IVec3::new(0, 0, 0),
        IVec3::new(64, 2, 2),
        &[
            IVec3::new(0, 0, 0),
            IVec3::new(16, 0, 0),
            IVec3::new(32, 0, 0),
            IVec3::new(48, 0, 0),
        ],
    );
    let ev = session.poll_events_coalesced();
    let (full, regs) = ev
        .into_iter()
        .find_map(|e| match e {
            SyncEvent::RegionMeshesReady {
                is_full_sync,
                regions,
                ..
            } => Some((is_full_sync, regions)),
            _ => None,
        })
        .expect("post-reconnect expansion must emit incremental RegionMeshesReady");
    assert!(
        !full,
        "expansion after VerifiedSkipRebuild must be incremental"
    );
    let coords: std::collections::BTreeSet<(i32, i32)> = regs.into_iter().map(|(c, _)| c).collect();
    assert!(coords.contains(&(3, 0)));
    assert!(
        !coords.contains(&(0, 0)) && !coords.contains(&(1, 0)),
        "untouched regions must not be rebuilt after VerifiedSkipRebuild: {coords:?}"
    );
}
