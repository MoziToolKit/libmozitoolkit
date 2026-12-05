//! # Native LiveSync Server JNI Interface
//!
//! Exposes RFC v3.1 / v3.2 server lifecycle, selection, baseline streaming,
//! delta updates, and event polling to the JVM.

mod sync_ops;
pub use sync_ops::*;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;

use mtk_sync::server::{LiveSyncServer, ServerConfig};
use mtk_sync::InstanceMetadata;

use crate::handle::HandleTable;

/// Live native server instances, keyed by the opaque handle handed to the JVM.
pub(crate) static SERVERS: HandleTable<LiveSyncServer> = HandleTable::new();

fn read_optional_jstring(env: &mut JNIEnv, s: &JString) -> String {
    if s.is_null() {
        return String::new();
    }
    env.get_string(s)
        .map(|js| {
            let v: String = js.into();
            v.trim().to_string()
        })
        .unwrap_or_default()
}

/// Starts a native LiveSync server (IPC and/or WebSocket). Returns an opaque handle (jlong) or 0 on error.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerStart(
    mut env: JNIEnv,
    _class: JClass,
    enable_ipc: jboolean,
    world_name: JString,
    mc_version: JString,
    loader: JString,
    dimension: JString,
    require_token_on_ipc: jboolean,
    enable_ws: jboolean,
    host: JString,
    port: jint,
    token: JString,
    allow_loopback: jboolean,
) -> jlong {
    let ws_enabled = enable_ws != 0;
    let ipc_enabled = enable_ipc != 0;
    if !ws_enabled && !ipc_enabled {
        return 0;
    }

    let bind_address = if ws_enabled {
        let host_str = read_optional_jstring(&mut env, &host);
        let resolved_host = if host_str.is_empty() {
            "127.0.0.1".to_string()
        } else {
            host_str
        };
        Some(format!("{}:{}", resolved_host, port))
    } else {
        None
    };

    let token_str = read_optional_jstring(&mut env, &token);
    let token_opt = if token_str.is_empty() {
        None
    } else {
        Some(token_str)
    };

    let instance_info = if ipc_enabled {
        Some(InstanceMetadata {
            world_name: read_optional_jstring(&mut env, &world_name),
            mc_version: read_optional_jstring(&mut env, &mc_version),
            loader: read_optional_jstring(&mut env, &loader),
            dimension: {
                let d = read_optional_jstring(&mut env, &dimension);
                if d.is_empty() {
                    "minecraft:overworld".to_string()
                } else {
                    d
                }
            },
        })
    } else {
        None
    };

    let config = ServerConfig {
        bind_address,
        enable_ipc: ipc_enabled,
        ipc_name: None,
        instance_info,
        auth_token: token_opt,
        allow_loopback_without_token: allow_loopback != 0,
        require_token_on_ipc: require_token_on_ipc != 0,
        server_uuid: [0u8; 16],
        max_connections: 8,
        handshake_timeout: std::time::Duration::from_millis(5000),
        ping_interval: std::time::Duration::from_millis(5000),
    };

    match LiveSyncServer::start(config) {
        Ok(server) => SERVERS.insert(server) as jlong,
        Err(err) => {
            eprintln!("[mtk-jni] nativeServerStart failed: {err}");
            0
        }
    }
}

/// Returns the local IPC URL (`ipc://...`) of the native server, or null if IPC is disabled.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetIpcUrl(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    let Some(server) = SERVERS.get(handle as u64) else {
        return std::ptr::null_mut();
    };
    let Some(url) = server.ipc_url() else {
        return std::ptr::null_mut();
    };
    match env.new_string(url) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Updates descriptive discovery metadata on a running IPC server.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerUpdateMetadata(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    world_name: JString,
    mc_version: JString,
    loader: JString,
    dimension: JString,
) {
    let Some(server) = SERVERS.get(handle as u64) else {
        return;
    };
    server.update_instance_metadata(InstanceMetadata {
        world_name: read_optional_jstring(&mut env, &world_name),
        mc_version: read_optional_jstring(&mut env, &mc_version),
        loader: read_optional_jstring(&mut env, &loader),
        dimension: read_optional_jstring(&mut env, &dimension),
    });
}

/// Stops the native server and retires its handle.
///
/// Calls already in flight hold an `Arc` and finish safely; the handle stops resolving, so a
/// worker thread polling after the stop gets the "not running" answer instead of freed memory.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerStop(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if let Some(server) = SERVERS.remove(handle as u64) {
        server.stop();
    }
}

/// Returns whether the native server is running.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerIsRunning(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    if server.is_running() {
        1
    } else {
        0
    }
}

/// Returns the assigned port of the native server.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetPort(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    server.local_addr().map(|a| a.port() as jint).unwrap_or(0)
}

/// Starts or rebinds the WebSocket listener on an existing native server without interrupting IPC.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerStartWs(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    host: JString,
    port: jint,
) -> jboolean {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    let host_str = read_optional_jstring(&mut env, &host);
    let resolved_host = if host_str.is_empty() {
        "127.0.0.1".to_string()
    } else {
        host_str
    };
    let bind_addr = format!("{}:{}", resolved_host, port);
    match server.start_ws(&bind_addr) {
        Ok(()) => 1,
        Err(err) => {
            eprintln!("[mtk-jni] nativeServerStartWs failed: {err}");
            0
        }
    }
}

/// Stops only the WebSocket listener on an existing native server while keeping IPC running.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerStopWs(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    let Some(server) = SERVERS.get(handle as u64) else {
        return;
    };
    server.stop_ws();
}

/// Returns whether the local IPC transport is running.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerIsIpcRunning(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    if server.is_ipc_running() {
        1
    } else {
        0
    }
}

/// Returns whether the WebSocket transport is running.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerIsWsRunning(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    if server.is_ws_running() {
        1
    } else {
        0
    }
}

/// Updates authentication settings on a running native server without restarting transports.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerUpdateAuth(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    token: JString,
    allow_loopback: jboolean,
    require_token_on_ipc: jboolean,
) {
    let Some(server) = SERVERS.get(handle as u64) else {
        return;
    };
    let token_str = read_optional_jstring(&mut env, &token);
    let token_opt = if token_str.is_empty() {
        None
    } else {
        Some(token_str)
    };
    server.update_auth(token_opt, allow_loopback != 0, require_token_on_ipc != 0);
}

/// Returns the number of connected clients on the native server.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetClientCount(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    server.client_count() as jint
}

/// Returns the number of connected local IPC clients on the native server.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetIpcClientCount(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    server.ipc_client_count() as jint
}

/// Returns the number of connected WebSocket clients on the native server.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetWsClientCount(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };
    server.ws_client_count() as jint
}
