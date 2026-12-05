use glam::IVec3;
use jni::objects::{JByteArray, JClass, JIntArray, JObjectArray, JString};
use jni::sys::{jboolean, jint, jlong};
use jni::JNIEnv;

use super::SERVERS;
use crate::convert::{extract_int_array, extract_string_array};

/// Updates the authoritative selection on the native server.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerSetSelection(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    min_x: jint,
    min_y: jint,
    min_z: jint,
    size_x: jint,
    size_y: jint,
    size_z: jint,
    dimension: JString,
) {
    let Some(server) = SERVERS.get(handle as u64) else {
        return;
    };
    let dim_str: String = match env.get_string(&dimension) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    server.set_selection(
        IVec3::new(min_x, min_y, min_z),
        IVec3::new(size_x, size_y, size_z),
        dim_str,
    );
}

/// Clears the authoritative selection and cancels any active baseline streams.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerClearSelection(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    let Some(server) = SERVERS.get(handle as u64) else {
        return;
    };
    server.clear_selection();
}

/// Submits a raw baseline scan to the server. The server computes state_hash, updates selection,
/// initializes the dynamic palette, encodes chunked baseline frames, and streams to client_id (or broadcasts if 0).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerSubmitBaseline(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    client_id: jlong,
    min_x: jint,
    min_y: jint,
    min_z: jint,
    size_x: jint,
    size_y: jint,
    size_z: jint,
    dimension: JString,
    raw_states: JIntArray,
    state_palette: JObjectArray,
    raw_biomes: JIntArray,
    biome_palette: JObjectArray,
    entity_coords: JIntArray,
    entity_payloads: JObjectArray,
    static_entity_uuids: JObjectArray,
    static_entity_nbts: JObjectArray,
) -> jboolean {
    let Some(server) = SERVERS.get(handle as u64) else {
        return 0;
    };

    let dim_str: String = match env.get_string(&dimension) {
        Ok(s) => s.into(),
        Err(_) => return 0,
    };

    let states = match extract_int_array(&mut env, &raw_states) {
        Ok(s) => s,
        Err(_) => return 0,
    };
    let state_names = match extract_string_array(&mut env, &state_palette) {
        Ok(n) => n,
        Err(_) => return 0,
    };
    let biomes = match extract_int_array(&mut env, &raw_biomes) {
        Ok(b) => b,
        Err(_) => return 0,
    };
    let biome_names = match extract_string_array(&mut env, &biome_palette) {
        Ok(n) => n,
        Err(_) => return 0,
    };

    let e_coords = extract_int_array(&mut env, &entity_coords).unwrap_or_default();
    let e_payloads = extract_optional_byte_arrays(&mut env, &entity_payloads);

    let mut block_entities = Vec::new();
    let num_entities = e_payloads.len().min(e_coords.len() / 3);
    for (i, payload_opt) in e_payloads.into_iter().take(num_entities).enumerate() {
        let Some(nbt_bytes) = payload_opt.filter(|b| !b.is_empty()) else {
            continue;
        };
        let rx = e_coords[i * 3] as i32;
        let ry = e_coords[i * 3 + 1] as i32;
        let rz = e_coords[i * 3 + 2] as i32;
        block_entities.push((IVec3::new(rx, ry, rz), nbt_bytes));
    }

    let static_entities = crate::static_entities::decode_nbt_entities(
        &mut env,
        &static_entity_uuids,
        &static_entity_nbts,
    );

    match server.submit_baseline(
        client_id as u64,
        IVec3::new(min_x, min_y, min_z),
        IVec3::new(size_x, size_y, size_z),
        dim_str,
        &states,
        &state_names,
        &biomes,
        &biome_names,
        &block_entities,
        &static_entities,
    ) {
        Ok(_) => 1,
        Err(err) => {
            eprintln!("[mtk-jni] nativeServerSubmitBaseline failed: {err}");
            0
        }
    }
}

/// Broadcasts a pre-encoded raw RFC frame to all connected clients.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerBroadcastPacket(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    data: JByteArray,
) {
    if data.is_null() {
        return;
    }
    let Some(server) = SERVERS.get(handle as u64) else {
        return;
    };
    let bytes = match env.convert_byte_array(&data) {
        Ok(b) => b,
        Err(_) => return,
    };
    server.broadcast_packet_bytes(bytes);
}

/// Submits incremental block and entity delta changes to the server.
/// The server auto-registers palette additions, creates DeltaOp and DeltaBlockEntity frames, and broadcasts.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerSubmitDeltas(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    rel_coords: JIntArray,
    state_strings: JObjectArray,
    entity_coords: JIntArray,
    entity_payloads: JObjectArray,
) {
    let Some(server) = SERVERS.get(handle as u64) else {
        return;
    };

    let coords = match extract_int_array(&mut env, &rel_coords) {
        Ok(c) => c,
        Err(_) => return,
    };
    let states = match extract_string_array(&mut env, &state_strings) {
        Ok(s) => s,
        Err(_) => return,
    };

    let num_changes = states.len().min(coords.len() / 3);
    let mut rel_positions = Vec::with_capacity(num_changes);
    let mut state_list = Vec::with_capacity(num_changes);
    for i in 0..num_changes {
        let rx = coords[i * 3] as i32;
        let ry = coords[i * 3 + 1] as i32;
        let rz = coords[i * 3 + 2] as i32;
        rel_positions.push(IVec3::new(rx, ry, rz));
        state_list.push(states[i].clone());
    }

    let e_coords = extract_int_array(&mut env, &entity_coords).unwrap_or_default();
    let e_payloads = extract_optional_byte_arrays(&mut env, &entity_payloads);

    let num_entities = e_payloads.len().min(e_coords.len() / 3);
    let mut entities = Vec::with_capacity(num_entities);
    for (i, payload_opt) in e_payloads.into_iter().take(num_entities).enumerate() {
        let rx = e_coords[i * 3] as i32;
        let ry = e_coords[i * 3 + 1] as i32;
        let rz = e_coords[i * 3 + 2] as i32;
        entities.push((
            IVec3::new(rx, ry, rz),
            payload_opt.filter(|b| !b.is_empty()),
        ));
    }

    if let Err(err) = server.submit_deltas(&rel_positions, &state_list, &entities) {
        eprintln!("[mtk-jni] nativeServerSubmitDeltas failed: {err}");
    }
}

fn extract_optional_byte_arrays(env: &mut JNIEnv, arr: &JObjectArray) -> Vec<Option<Vec<u8>>> {
    if arr.is_null() {
        return Vec::new();
    }
    let len = match env.get_array_length(arr) {
        Ok(n) if n > 0 => n as usize,
        _ => return Vec::new(),
    };
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let elem = match env.get_object_array_element(arr, i as i32) {
            Ok(e) if !e.is_null() => e,
            _ => {
                out.push(None);
                continue;
            }
        };
        let byte_arr = JByteArray::from(elem);
        match env.convert_byte_array(&byte_arr) {
            Ok(bytes) => out.push(Some(bytes)),
            Err(_) => out.push(None),
        }
    }
    out
}
