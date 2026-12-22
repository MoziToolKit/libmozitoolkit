use std::time::{Duration, Instant};

use glam::IVec3;
use mtk_sync::server::{LiveSyncServer, ServerConfig, ServerEvent};
use mtk_sync::{
    discover_local_instances, InstanceMetadata, LiveSyncSession, SyncEvent, SyncLifecycle,
};

#[test]
fn test_ipc_only_server_discovery_baseline_delta_and_optional_token() {
    let config = ServerConfig {
        bind_address: None,
        enable_ipc: true,
        ipc_name: None,
        instance_info: Some(InstanceMetadata {
            world_name: "E2E IPC World".to_string(),
            mc_version: "1.21.4".to_string(),
            loader: "Fabric".to_string(),
            dimension: "minecraft:overworld".to_string(),
        }),
        auth_token: Some("ws_only_secret".to_string()),
        allow_loopback_without_token: false,
        require_token_on_ipc: false,
        server_uuid: [77u8; 16],
        max_connections: 4,
        handshake_timeout: Duration::from_millis(3000),
        ping_interval: Duration::from_millis(500),
    };

    let server = LiveSyncServer::start(config).expect("IPC-only server must start");
    assert!(
        server.local_addr().is_none(),
        "IPC-only server must not bind any TCP port"
    );
    let ipc_url = server.ipc_url().expect("ipc_url must be populated");

    // Discovery finds our running instance and reflects metadata updates.
    let instances = discover_local_instances();
    let mine = instances
        .iter()
        .find(|inst| inst.ipc_url == ipc_url)
        .expect("discover_local_instances must include running IPC server");
    assert_eq!(mine.world_name, "E2E IPC World");
    assert!(!mine.requires_token);

    server.update_instance_metadata(InstanceMetadata {
        world_name: "E2E IPC World".to_string(),
        mc_version: "1.21.4".to_string(),
        loader: "Fabric".to_string(),
        dimension: "minecraft:the_end".to_string(),
    });
    let instances_after = discover_local_instances();
    let mine_after = instances_after
        .iter()
        .find(|inst| inst.ipc_url == ipc_url)
        .expect("updated instance must still be discovered");
    assert_eq!(mine_after.dimension, "minecraft:the_end");

    // Connect without auth token (allowed because require_token_on_ipc == false).
    let min_pos = IVec3::new(0, 64, 0);
    let size = IVec3::new(4, 4, 4);
    let total_voxels = (size.x * size.y * size.z) as usize;
    let state_to_name = vec!["minecraft:air".to_string(), "minecraft:stone".to_string()];
    let biome_to_name = vec!["minecraft:plains".to_string()];
    let raw_states = vec![1u32; total_voxels];
    let raw_biomes = vec![0u32; 1];

    server.set_selection(min_pos, size, "minecraft:the_end".to_string());

    let mut session = LiveSyncSession::new(None, None, None);
    session
        .start(&ipc_url, false, 1)
        .expect("IPC client session should start");

    let mut client_id_opt = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for event in server.poll_events() {
            if let ServerEvent::BaselineRequested { client_id, .. } = event {
                client_id_opt = Some(client_id);
            }
        }
        if client_id_opt.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let client_id = client_id_opt.expect("IPC server must emit BaselineRequested");

    server
        .submit_baseline(
            client_id,
            min_pos,
            size,
            "minecraft:the_end".to_string(),
            &raw_states,
            &state_to_name,
            &raw_biomes,
            &biome_to_name,
            &[],
            &[],
        )
        .expect("IPC baseline submit must succeed");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = session.poll_events();
        if session.lifecycle() == SyncLifecycle::Live {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(session.lifecycle(), SyncLifecycle::Live);

    server
        .submit_deltas(&[IVec3::new(0, 0, 0)], &["minecraft:air".to_string()], &[])
        .expect("IPC delta submit must succeed");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut delta_applied = false;
    while Instant::now() < deadline {
        for event in session.poll_events() {
            if let SyncEvent::DeltaApplied { change_count, .. } = event {
                if change_count == 1 {
                    delta_applied = true;
                }
            }
        }
        if delta_applied {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(delta_applied, "IPC client must apply delta update");

    session.stop();
    server.stop();
    assert!(
        !discover_local_instances()
            .iter()
            .any(|inst| inst.ipc_url == ipc_url),
        "stopped IPC server must be removed from discovery"
    );
}

#[test]
fn test_ipc_require_token_and_dual_stack_broadcast() {
    let config = ServerConfig {
        bind_address: Some("127.0.0.1:0".to_string()),
        enable_ipc: true,
        ipc_name: None,
        instance_info: None,
        auth_token: Some("ipc-secret".to_string()),
        allow_loopback_without_token: false,
        require_token_on_ipc: true,
        server_uuid: [88u8; 16],
        max_connections: 4,
        handshake_timeout: Duration::from_millis(2000),
        ping_interval: Duration::from_millis(1000),
    };

    let server = LiveSyncServer::start(config).expect("dual-stack server must start");
    let ws_url = format!("ws://{}", server.local_addr().expect("ws addr"));
    let ipc_url = server.ipc_url().expect("ipc url");

    // 1. IPC client without token must be rejected when require_token_on_ipc=true.
    let mut bad_ipc = LiveSyncSession::new(None, None, None);
    bad_ipc.start(&ipc_url, false, 1).expect("start bad ipc");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut rejected = false;
    while Instant::now() < deadline {
        for ev in bad_ipc.poll_events() {
            if let SyncEvent::Handshake {
                decision_code: 0xFF,
                ..
            } = ev
            {
                rejected = true;
            }
        }
        if rejected {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        rejected,
        "IPC client missing token must be rejected when require_token_on_ipc=true"
    );
    bad_ipc.stop();

    // 2. Concurrent IPC + WS clients with valid token both connect.
    let mut good_ipc = LiveSyncSession::new(None, None, None);
    good_ipc.set_auth_token("ipc-secret");
    good_ipc.start(&ipc_url, false, 1).expect("start good ipc");

    let mut good_ws = LiveSyncSession::new(None, None, None);
    good_ws.set_auth_token("ipc-secret");
    good_ws.start(&ws_url, false, 1).expect("start good ws");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if server.client_count() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        server.client_count(),
        2,
        "both IPC and WS clients must be connected concurrently"
    );

    good_ipc.stop();
    good_ws.stop();
    server.stop();
}

#[test]
fn test_decoupled_ws_lifecycle_preserves_ipc_client() {
    let config = ServerConfig {
        bind_address: None,
        enable_ipc: true,
        ipc_name: None,
        instance_info: Some(InstanceMetadata {
            world_name: "DecoupledWorld".to_string(),
            mc_version: "1.21.4".to_string(),
            loader: "Fabric".to_string(),
            dimension: "minecraft:overworld".to_string(),
        }),
        auth_token: None,
        allow_loopback_without_token: true,
        require_token_on_ipc: false,
        server_uuid: [91u8; 16],
        max_connections: 4,
        handshake_timeout: Duration::from_millis(2000),
        ping_interval: Duration::from_millis(1000),
    };

    let server = LiveSyncServer::start(config).expect("IPC-only server must start");
    assert!(server.is_ipc_running());
    assert!(!server.is_ws_running());
    let ipc_url = server.ipc_url().expect("ipc url");

    // 1. Connect IPC client before WS is ever started
    let mut ipc_client = LiveSyncSession::new(None, None, None);
    ipc_client.start(&ipc_url, false, 1).expect("start ipc");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = ipc_client.poll_events();
        if server.ipc_client_count() == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(server.ipc_client_count(), 1);
    assert_eq!(server.ws_client_count(), 0);

    // 2. Dynamically attach WS listener and update auth without disturbing IPC
    server.update_auth(Some("dynamic-secret".to_string()), false, false);
    server
        .start_ws("127.0.0.1:0")
        .expect("start_ws must succeed");
    assert!(server.is_ws_running());
    let ws_addr = server.local_addr().expect("ws addr must exist");
    let ws_url = format!("ws://{}", ws_addr);

    assert!(
        discover_local_instances()
            .iter()
            .any(|inst| inst.ipc_url == ipc_url
                && inst.ws_bind_address.as_deref() == Some(&ws_addr.to_string())
                && !inst.requires_token),
        "discovery must reflect dynamic ws_bind_address and IPC token flag"
    );

    // Connect WS client using updated dynamic token
    let mut ws_client = LiveSyncSession::new(None, None, None);
    ws_client.set_auth_token("dynamic-secret");
    ws_client.start(&ws_url, false, 1).expect("start ws");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = ws_client.poll_events();
        if server.ws_client_count() == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(server.ipc_client_count(), 1);
    assert_eq!(server.ws_client_count(), 1);

    // 3. Stop WS only — IPC client must remain connected!
    server.stop_ws();
    assert!(!server.is_ws_running());
    assert!(server.is_ipc_running());
    assert!(server.local_addr().is_none());
    assert_eq!(server.ws_client_count(), 0);
    assert_eq!(
        server.ipc_client_count(),
        1,
        "IPC client must stay connected when WS stops"
    );
    assert!(
        discover_local_instances()
            .iter()
            .any(|inst| inst.ipc_url == ipc_url && inst.ws_bind_address.is_none()),
        "discovery must clear ws_bind_address when WS stops"
    );

    ws_client.stop();
    ipc_client.stop();
    server.stop();
}

#[test]
fn test_corrupt_baseline_stops_after_retry_cap_without_ack_resync_storm() {
    use mtk_sync::{encode_packet, Packet};

    let config = ServerConfig {
        bind_address: Some("127.0.0.1:0".to_string()),
        enable_ipc: false,
        ipc_name: None,
        instance_info: None,
        auth_token: None,
        allow_loopback_without_token: true,
        require_token_on_ipc: false,
        server_uuid: [92u8; 16],
        max_connections: 2,
        handshake_timeout: Duration::from_millis(2000),
        ping_interval: Duration::from_millis(1000),
    };

    let server = LiveSyncServer::start(config).expect("WS server must start");
    let addr = server.local_addr().expect("ws addr");
    let url = format!("ws://{addr}");

    let mut session = LiveSyncSession::new(None, None, None);
    session.start(&url, false, 1).expect("client start");

    let mut client_id_opt = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for ev in server.poll_events() {
            if let ServerEvent::BaselineRequested { client_id, .. } = ev {
                client_id_opt = Some(client_id);
            }
        }
        if client_id_opt.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let client_id = client_id_opt.expect("BaselineRequested");

    let send_bad_baseline = |seq: u64| {
        let snap_uuid = [seq as u8; 16];
        let begin = Packet::BaselineBegin {
            epoch: 1,
            snapshot_uuid: snap_uuid,
            snapshot_seq: seq,
            min_pos: IVec3::ZERO,
            size: IVec3::new(1, 1, 1),
            state_hash: 0xDEAD_BEEF_CAFE_BABE,
            palette_revision: 1,
            total_chunks: 1,
            total_encoded_bytes: 1,
            total_decoded_bytes: 1,
            compression_mode: 0,
            palette_bits_per_block: 8,
            biome_bits_per_quart: 0,
            dimension: "minecraft:overworld".to_string(),
            block_palette: vec!["minecraft:air".to_string(), "minecraft:stone".to_string()],
            biome_palette: vec!["minecraft:plains".to_string()],
        };
        let chunk = Packet::BaselineChunk {
            epoch: 1,
            snapshot_uuid: snap_uuid,
            chunk_index: 0,
            total_chunks: 1,
            first_voxel_index: 0,
            voxel_count: 1,
            payload_len: 1,
            decoded_target_bytes: 1,
            chunk_xxhash64: mtk_voxel_storage::compute_bytes_xxh64(&[1], 0),
            payload: vec![1],
        };
        let end = Packet::BaselineEnd {
            epoch: 1,
            snapshot_uuid: snap_uuid,
            snapshot_seq: seq,
            total_chunks_sent: 1,
            final_state_hash: 0xDEAD_BEEF_CAFE_BABE,
            status: 0,
        };
        for pkt in [begin, chunk, end] {
            server
                .send_packet_bytes(client_id, encode_packet(&pkt).unwrap())
                .unwrap();
        }
    };

    // Deliver 3 bad baselines spaced past the 900ms resync rate-limiter; only the first 2
    // may emit ClientResync, and the 3rd must stop at the validation_failures >= 3 cap
    // without BaselineAck triggering a 3rd resync.
    let mut resync_count = 0usize;
    let mut saw_cap_error = false;
    for seq in 1..=3u64 {
        send_bad_baseline(seq);
        let wait_until = Instant::now() + Duration::from_millis(950);
        while Instant::now() < wait_until {
            for ev in server.poll_events() {
                if matches!(ev, ServerEvent::ClientResync { .. }) {
                    resync_count += 1;
                }
            }
            for ev in session.poll_events() {
                if let SyncEvent::Error(msg) = ev {
                    if msg.contains("Baseline validation failed") {
                        saw_cap_error = true;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    assert!(
        saw_cap_error,
        "Client must surface validation failure cap error"
    );
    assert_eq!(
        resync_count, 2,
        "Server must only see 2 ResyncRequest retries (not duplicate/infinite BaselineAck resyncs)"
    );

    session.stop();
    server.stop();
}
