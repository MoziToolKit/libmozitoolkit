//! # End-to-End Loopback Tests (RFC v3.1 / v3.2)
//!
//! Tests the full closed loop between the native Server encoder (transmitter)
//! and the native Client assembler (receiver) across protocol binary codecs.

use glam::IVec3;
use mtk_sync::server::{
    decide_handshake, encode_baseline_from_raw, encode_baseline_from_storage, encode_delta_op,
    BaselineEncoderConfig, HandshakeContext,
};
use mtk_sync::{
    decode_packet, encode_packet, BaselineAssembler, DeltaChangeEntry, Packet, SyncDecision,
    PROTOCOL_VERSION,
};
use mtk_voxel_storage::{compute_sparse_state_hash_for_storage, VoxelStorage};

#[test]
fn test_loopback_storage_baseline_assembly() {
    let mut storage = VoxelStorage::new();
    let min_pos = IVec3::new(10, -5, 20);
    let size = IVec3::new(8, 6, 8); // 384 voxels

    // Populate with heterogeneous blocks
    storage.set_block(10, -5, 20, "minecraft:stone", Some("minecraft:plains"));
    storage.set_block(11, -5, 20, "minecraft:dirt", Some("minecraft:plains"));
    storage.set_block(12, -4, 21, "minecraft:oak_planks", Some("minecraft:plains"));
    storage.set_block(
        15,
        0,
        25,
        "minecraft:diamond_block",
        Some("minecraft:desert"),
    );

    // Add a static entity (painting) — transmitted via BaselineStaticEntities and hashed in state_hash
    storage.add_static_entity(mtk_model::StaticEntityData {
        entity_uuid: Some("uuid-loopback-1".to_string()),
        pos: [11.5, -4.5, 20.96875],
        block_pos: [11, -5, 20],
        facing: mtk_core::Direction::North,
        kind: mtk_model::StaticEntityKind::Painting {
            variant: "minecraft:kebab".to_string(),
        },
    });

    let dimension = "minecraft:overworld";
    let config = BaselineEncoderConfig {
        max_chunk_size: 128, // Small chunk size to force multiple chunks
        compression_mode: 1, // Zstd
        compression_level: 3,
        epoch: 42,
        snapshot_uuid: [1u8; 16],
        snapshot_seq: 100,
        palette_revision: 1,
    };

    // 1. Server encodes baseline stream
    let baseline_stream = encode_baseline_from_storage(&storage, min_pos, size, dimension, &config)
        .expect("Server baseline encoding must succeed");

    assert!(
        baseline_stream.total_chunks > 1,
        "Should produce multiple chunks"
    );
    assert_ne!(baseline_stream.state_hash, 0);

    // 2. Transmit through binary serialization loop
    let mut client_assembler: Option<BaselineAssembler> = None;
    let mut end_pkt: Option<Packet> = None;

    for pkt in &baseline_stream.packets {
        let wire_bytes = encode_packet(pkt).expect("encode packet");
        let decoded = decode_packet(&wire_bytes).expect("Packet decode must succeed");

        match decoded {
            Packet::BaselineBegin { .. } => {
                client_assembler =
                    Some(BaselineAssembler::new(&decoded).expect("Begin must succeed"));
            }
            Packet::BaselineChunk { .. } => {
                let asm = client_assembler.as_mut().expect("Assembler must exist");
                asm.process_chunk(&decoded)
                    .expect("Process chunk must succeed");
            }
            Packet::BaselineEnd { .. } => {
                end_pkt = Some(decoded);
            }
            Packet::BaselineBlockEntities { entities, .. } => {
                let asm = client_assembler.as_mut().expect("Assembler must exist");
                for (rel_pos, nbt_bytes) in entities {
                    if let Some(be) = mtk_save::decode_block_entity_nbt(&nbt_bytes, i32::MAX) {
                        asm.block_entities.insert(rel_pos, be);
                    }
                }
            }
            Packet::BaselineStaticEntities { entities, .. } => {
                let asm = client_assembler.as_mut().expect("Assembler must exist");
                asm.static_entities.extend(entities);
            }
            _ => {}
        }
    }

    // 3. Client finalizes and validates state_hash SSOT
    let asm = client_assembler.expect("Assembler must be initialized");
    let end = end_pkt.expect("BaselineEnd must be received");
    let reconstructed = asm.finalize(&end).expect("Finalize must succeed");

    // 4. Assert 100% equivalence
    assert_eq!(reconstructed.get_block(10, -5, 20), "minecraft:stone");
    assert_eq!(reconstructed.get_block(11, -5, 20), "minecraft:dirt");
    assert_eq!(reconstructed.get_block(12, -4, 21), "minecraft:oak_planks");
    assert_eq!(
        reconstructed.get_block(15, 0, 25),
        "minecraft:diamond_block"
    );
    assert_eq!(reconstructed.get_block(10, -4, 20), "minecraft:air");

    let reconstructed_hash =
        compute_sparse_state_hash_for_storage(&reconstructed, min_pos, size, dimension);
    assert_eq!(
        reconstructed_hash, baseline_stream.state_hash,
        "Reconstructed state_hash must match server baseline state_hash exactly"
    );
}

#[test]
fn test_loopback_raw_array_baseline_assembly() {
    let min_pos = IVec3::new(0, 64, 0);
    let size = IVec3::new(4, 4, 4); // 64 voxels
    let total_voxels = (size.x * size.y * size.z) as usize;

    let mut raw_states = vec![0u32; total_voxels];
    raw_states[0] = 1; // stone
    raw_states[5] = 2; // dirt
    raw_states[63] = 3; // gold_block

    let state_names = vec![
        "minecraft:air".to_string(),
        "minecraft:stone".to_string(),
        "minecraft:dirt".to_string(),
        "minecraft:gold_block".to_string(),
    ];

    let qw = (size.x / 4).max(1) as usize;
    let qh = (size.y / 4).max(1) as usize;
    let qd = (size.z / 4).max(1) as usize;
    let raw_biomes = vec![0u32; qw * qh * qd];
    let biome_names = vec!["minecraft:plains".to_string()];

    let config = BaselineEncoderConfig {
        max_chunk_size: 256 * 1024,
        compression_mode: 1,
        compression_level: 3,
        epoch: 1,
        snapshot_uuid: [2u8; 16],
        snapshot_seq: 1,
        palette_revision: 1,
    };

    let stream = encode_baseline_from_raw(
        min_pos,
        size,
        "minecraft:overworld",
        &raw_states,
        &state_names,
        &raw_biomes,
        &biome_names,
        &[],
        &[],
        &config,
    )
    .expect("Raw encoding must succeed");

    assert_eq!(stream.total_chunks, 1);

    // Client assembler processes packets
    let mut client_assembler: Option<BaselineAssembler> = None;
    let mut end_pkt: Option<Packet> = None;

    for pkt in &stream.packets {
        let wire_bytes = encode_packet(pkt).expect("encode packet");
        let decoded = decode_packet(&wire_bytes).expect("Decode must succeed");
        match decoded {
            Packet::BaselineBegin { .. } => {
                client_assembler = Some(BaselineAssembler::new(&decoded).unwrap());
            }
            Packet::BaselineChunk { .. } => {
                client_assembler
                    .as_mut()
                    .unwrap()
                    .process_chunk(&decoded)
                    .unwrap();
            }
            Packet::BaselineEnd { .. } => {
                end_pkt = Some(decoded);
            }
            _ => {}
        }
    }

    let reconstructed = client_assembler
        .unwrap()
        .finalize(&end_pkt.unwrap())
        .expect("Finalize must succeed");

    assert_eq!(reconstructed.get_block(0, 64, 0), "minecraft:stone");
    assert_eq!(reconstructed.get_block(3, 67, 3), "minecraft:gold_block");
    let reconstructed_hash =
        compute_sparse_state_hash_for_storage(&reconstructed, min_pos, size, "minecraft:overworld");
    assert_eq!(reconstructed_hash, stream.state_hash);
}

fn make_test_hello(
    token: &str,
    uuid: [u8; 16],
    seq: u64,
    hash: u64,
    min_pos: IVec3,
    size: IVec3,
) -> Packet {
    Packet::Hello {
        min_version: PROTOCOL_VERSION as u16,
        max_version: PROTOCOL_VERSION as u16,
        capabilities: 0,
        flags: 0,
        cached_world_uuid: uuid,
        cached_epoch: 10,
        cached_seq: seq,
        cached_min: min_pos,
        cached_size: size,
        cached_state_hash: hash,
        auth_token: token.to_string(),
        cached_dimension: "minecraft:overworld".to_string(),
        supported_entities: Vec::new(),
        supported_block_entities: Vec::new(),
    }
}

#[test]
fn test_loopback_handshake_decision() {
    let server_uuid = [0xAA; 16];
    let min_pos = IVec3::new(100, 60, 200);
    let size = IVec3::new(16, 16, 16);
    let current_hash = 0x1234567890ABCDEF;

    let ctx = HandshakeContext {
        server_uuid,
        epoch: 10,
        sequence: 42,
        min_pos,
        size,
        state_hash: current_hash,
        dimension: "minecraft:overworld".to_string(),
        expected_auth_token: Some("secret123".to_string()),
        is_ipc: false,
        is_loopback: false,
        allow_loopback_without_token: false,
        require_token_on_ipc: false,
    };

    // 1. Valid cached hello -> VerifiedSkipRebuild
    let valid_cached_hello =
        make_test_hello("secret123", server_uuid, 42, current_hash, min_pos, size);
    let res = decide_handshake(&valid_cached_hello, &ctx).expect("Decision must succeed");
    assert_eq!(res.decision, SyncDecision::VerifiedSkipRebuild);

    // 2. Wrong auth token -> Rejected
    let wrong_token_hello =
        make_test_hello("wrong_pwd", server_uuid, 42, current_hash, min_pos, size);
    let res = decide_handshake(&wrong_token_hello, &ctx).expect("Decision must succeed");
    assert_eq!(res.decision, SyncDecision::Rejected);

    // 3. Stale sequence -> FullBaselineRequired
    let stale_seq_hello =
        make_test_hello("secret123", server_uuid, 40, current_hash, min_pos, size);
    let res = decide_handshake(&stale_seq_hello, &ctx).expect("Decision must succeed");
    assert_eq!(res.decision, SyncDecision::FullBaselineRequired);

    // 4. Zero cache -> FullBaselineRequired
    let zero_cache_hello = make_test_hello("secret123", [0u8; 16], 0, 0, min_pos, size);
    let res = decide_handshake(&zero_cache_hello, &ctx).expect("Decision must succeed");
    assert_eq!(res.decision, SyncDecision::FullBaselineRequired);
}

#[test]
fn test_loopback_delta_batch_encode_and_decode() {
    let changes = vec![
        DeltaChangeEntry {
            rel_pos: IVec3::new(1, 2, 3),
            state_id: 10,
        },
        DeltaChangeEntry {
            rel_pos: IVec3::new(4, 5, 6),
            state_id: 20,
        },
    ];

    let packets = encode_delta_op(1, 100, 1, changes.clone());
    assert_eq!(packets.len(), 1);

    let wire_bytes = encode_packet(&packets[0]).expect("encode packet");
    let decoded = decode_packet(&wire_bytes).expect("Decode delta must succeed");

    if let Packet::DeltaOp {
        epoch,
        seq_id,
        changes: decoded_changes,
        ..
    } = decoded
    {
        assert_eq!(epoch, 1);
        assert_eq!(seq_id, 100);
        assert_eq!(decoded_changes, changes);
    } else {
        panic!("Decoded packet must be DeltaOp");
    }
}

fn minimal_block_entity_nbt(id: &str) -> Vec<u8> {
    let mut nbt = vec![0x0A, 0x00, 0x00]; // TAG_Compound ""
    nbt.push(0x08); // TAG_String
    nbt.extend_from_slice(&2u16.to_be_bytes());
    nbt.extend_from_slice(b"id");
    nbt.extend_from_slice(&(id.len() as u16).to_be_bytes());
    nbt.extend_from_slice(id.as_bytes());
    nbt.push(0x00); // TAG_End
    nbt
}

#[test]
fn test_raw_baseline_colored_banner_and_skull_state_hash_alignment() {
    let min_pos = IVec3::new(10, 64, -20);
    let size = IVec3::new(4, 2, 4);
    let total = (size.x * size.y * size.z) as usize;
    let dimension = "minecraft:overworld";

    let state_to_name = vec![
        "minecraft:air".to_string(),
        "minecraft:light_blue_wall_banner[facing=south]".to_string(),
        "minecraft:creeper_wall_head[facing=north]".to_string(),
    ];
    let mut raw_states = vec![0u32; total];
    // rel_pos (1, 0, 2) -> idx = (0 * 4 + 2) * 4 + 1 = 9
    raw_states[9] = 1;
    // rel_pos (2, 1, 1) -> idx = (1 * 4 + 1) * 4 + 2 = 22
    raw_states[22] = 2;

    let raw_biomes = vec![0u32; 4];
    let biome_to_name = vec!["minecraft:plains".to_string()];

    let block_entities = vec![
        (
            IVec3::new(1, 0, 2),
            minimal_block_entity_nbt("minecraft:banner"),
        ),
        (
            IVec3::new(2, 1, 1),
            minimal_block_entity_nbt("minecraft:skull"),
        ),
    ];

    let config = BaselineEncoderConfig {
        max_chunk_size: 4096,
        compression_mode: 1,
        compression_level: 3,
        epoch: 1,
        snapshot_uuid: [0x55; 16],
        snapshot_seq: 1,
        palette_revision: 1,
    };

    let stream = encode_baseline_from_raw(
        min_pos,
        size,
        dimension,
        &raw_states,
        &state_to_name,
        &raw_biomes,
        &biome_to_name,
        &block_entities,
        &[],
        &config,
    )
    .expect("encode_baseline_from_raw must succeed");

    let mut asm: Option<BaselineAssembler> = None;
    let mut end_pkt: Option<Packet> = None;
    for pkt in &stream.packets {
        let decoded = decode_packet(&encode_packet(pkt).unwrap()).unwrap();
        match decoded {
            Packet::BaselineBegin { .. } => asm = Some(BaselineAssembler::new(&decoded).unwrap()),
            Packet::BaselineChunk { .. } => asm.as_mut().unwrap().process_chunk(&decoded).unwrap(),
            Packet::BaselineBlockEntities { entities, .. } => {
                for (rel_pos, nbt_bytes) in entities {
                    if let Some(be) = mtk_save::decode_block_entity_nbt(&nbt_bytes, i32::MAX) {
                        asm.as_mut().unwrap().block_entities.insert(rel_pos, be);
                    }
                }
            }
            Packet::BaselineEnd { .. } => end_pkt = Some(decoded),
            _ => {}
        }
    }

    let reconstructed = asm
        .unwrap()
        .finalize(&end_pkt.unwrap())
        .expect("Banner/Skull baseline validation must match canonical state_hash");
    assert_eq!(
        reconstructed
            .get_block_entity(11, 64, -18)
            .expect("Banner must be stored")
            .to_visual_json(),
        r#"{"id":"minecraft:banner","base_color":"light_blue"}"#
    );
    assert_eq!(
        reconstructed
            .get_block_entity(12, 65, -19)
            .expect("Skull must be stored")
            .to_visual_json(),
        r#"{"id":"minecraft:skull","kind":"creeper"}"#
    );
}
