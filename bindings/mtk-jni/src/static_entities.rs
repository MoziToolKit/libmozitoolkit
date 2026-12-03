//! JNI bridge for capability-driven static entity subscription and raw NBT ingestion.
//!
//! JVM callers (`yefira`) query [`nativeServerGetSubscribedEntities`] to discover which
//! entity type IDs connected clients can render, then stream raw Minecraft NBT bytes
//! (`entity.saveWithoutId`) directly into Rust for unified decoding via `mtk_save::decode_static_entity_nbt`.

use jni::objects::{JByteArray, JClass, JIntArray, JObjectArray};
use jni::sys::{jboolean, jint, jintArray, jlong, jobjectArray, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;

use crate::convert::extract_string_array;
use crate::server::SERVERS;

fn decode_nbt_entities(
    env: &mut JNIEnv,
    uuids: &JObjectArray,
    nbt_payloads: &JObjectArray,
) -> Vec<mtk_model::StaticEntityData> {
    let uuid_list = extract_string_array(env, uuids).unwrap_or_default();
    if nbt_payloads.is_null() {
        return Vec::new();
    }
    let payload_len = match env.get_array_length(nbt_payloads) {
        Ok(n) if n > 0 => n as usize,
        _ => return Vec::new(),
    };
    let count = uuid_list.len().min(payload_len);
    let mut out = Vec::with_capacity(count);

    for (idx, uuid) in uuid_list.into_iter().take(count).enumerate() {
        let Ok(elem) = env.get_object_array_element(nbt_payloads, idx as i32) else {
            continue;
        };
        if elem.is_null() {
            continue;
        }
        let byte_arr = JByteArray::from(elem);
        let Ok(bytes) = env.convert_byte_array(&byte_arr) else {
            continue;
        };
        if let Some(mut se) = mtk_save::decode_static_entity_nbt(&bytes) {
            if !uuid.is_empty() {
                se.entity_uuid = Some(uuid);
            }
            out.push(se);
        }
    }
    out
}

fn strings_to_jobject_array(env: &mut JNIEnv, ids: &[String]) -> jobjectArray {
    let Ok(str_class) = env.find_class("java/lang/String") else {
        return std::ptr::null_mut();
    };
    let Ok(init_str) = env.new_string("") else {
        return std::ptr::null_mut();
    };
    let Ok(arr) = env.new_object_array(ids.len() as i32, str_class, init_str) else {
        return std::ptr::null_mut();
    };

    for (i, id) in ids.iter().enumerate() {
        if let Ok(jstr) = env.new_string(id) {
            let _ = env.set_object_array_element(&arr, i as i32, jstr);
        }
    }
    arr.into_raw()
}

/// Returns the deduplicated union of entity type IDs advertised by all connected clients
/// during `Packet::Hello` handshake (e.g. `["minecraft:glow_item_frame", "minecraft:item_frame", "minecraft:painting"]`).
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetSubscribedEntities(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jobjectArray {
    let ids = SERVERS
        .get(handle as u64)
        .map(|s| s.subscribed_entities())
        .unwrap_or_default();
    strings_to_jobject_array(&mut env, &ids)
}

/// Returns the deduplicated union of block entity type IDs advertised by all connected clients
/// during `Packet::Hello` handshake (e.g. `["minecraft:banner", "yuushya:showblockentity"]`).
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetSubscribedBlockEntities(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jobjectArray {
    let ids = SERVERS
        .get(handle as u64)
        .map(|s| s.subscribed_block_entities())
        .unwrap_or_default();
    strings_to_jobject_array(&mut env, &ids)
}

/// Decodes raw Minecraft entity NBT payloads and publishes them as a baseline static entity batch.
/// Pass `client_id <= 0` to broadcast to all connected clients.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerPublishBaselineStaticEntities(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    client_id: jlong,
    uuids: JObjectArray,
    nbt_payloads: JObjectArray,
) -> jboolean {
    let Some(server) = SERVERS.get(handle as u64) else {
        return JNI_FALSE;
    };
    let entities = decode_nbt_entities(&mut env, &uuids, &nbt_payloads);
    let target = if client_id > 0 {
        Some(client_id as u64)
    } else {
        None
    };
    match server.publish_baseline_static_entities(target, entities) {
        Ok(()) => JNI_TRUE,
        Err(err) => {
            eprintln!("[mtk-jni] nativeServerPublishBaselineStaticEntities failed: {err}");
            JNI_FALSE
        }
    }
}

/// Decodes incremental static entity upserts (raw NBT bytes) and UUID removals and broadcasts them.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerPushStaticEntityDelta(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    upsert_uuids: JObjectArray,
    upsert_nbt_payloads: JObjectArray,
    removal_uuids: JObjectArray,
) -> jboolean {
    let Some(server) = SERVERS.get(handle as u64) else {
        return JNI_FALSE;
    };
    let upserts = decode_nbt_entities(&mut env, &upsert_uuids, &upsert_nbt_payloads);
    let removals = extract_string_array(&mut env, &removal_uuids).unwrap_or_default();
    match server.push_static_entity_delta(upserts, removals) {
        Ok(()) => JNI_TRUE,
        Err(err) => {
            eprintln!("[mtk-jni] nativeServerPushStaticEntityDelta failed: {err}");
            JNI_FALSE
        }
    }
}

/// Returns the sorted, deduplicated `map_id`s currently referenced by tracked `ItemFrame`
/// entities in the active selection.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerGetReferencedMapIds(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jintArray {
    let ids = SERVERS
        .get(handle as u64)
        .map(|s| s.referenced_map_ids())
        .unwrap_or_default();

    let Ok(arr) = env.new_int_array(ids.len() as i32) else {
        return std::ptr::null_mut();
    };
    if !ids.is_empty() && env.set_int_array_region(&arr, 0, &ids).is_err() {
        return std::ptr::null_mut();
    }
    arr.into_raw()
}

/// Publishes filled map raw color indices (`byte[16384]` each) to a specific client
/// (`client_id > 0`) or broadcasts only changed/new maps to all connected clients (`client_id <= 0`).
/// Returns the number of maps transmitted, or `-1` on error.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeServerPublishMapData(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    client_id: jlong,
    map_ids: JIntArray,
    colors_payloads: JObjectArray,
) -> jint {
    let Some(server) = SERVERS.get(handle as u64) else {
        return -1;
    };
    if map_ids.is_null() || colors_payloads.is_null() {
        return 0;
    }
    let ids_len = match env.get_array_length(&map_ids) {
        Ok(n) if n > 0 => n as usize,
        _ => return 0,
    };
    let payloads_len = match env.get_array_length(&colors_payloads) {
        Ok(n) if n > 0 => n as usize,
        _ => return 0,
    };
    let count = ids_len.min(payloads_len);
    let mut ids = vec![0i32; count];
    if env.get_int_array_region(&map_ids, 0, &mut ids).is_err() {
        return -1;
    }

    let mut maps = Vec::with_capacity(count);
    for (idx, map_id) in ids.into_iter().enumerate() {
        let Ok(elem) = env.get_object_array_element(&colors_payloads, idx as i32) else {
            continue;
        };
        if elem.is_null() {
            continue;
        }
        let byte_arr = JByteArray::from(elem);
        let Ok(bytes) = env.convert_byte_array(&byte_arr) else {
            continue;
        };
        if !bytes.is_empty() {
            maps.push((map_id, bytes));
        }
    }

    let target = if client_id > 0 {
        Some(client_id as u64)
    } else {
        None
    };
    match server.publish_map_data(target, maps) {
        Ok(sent) => sent as jint,
        Err(err) => {
            eprintln!("[mtk-jni] nativeServerPublishMapData failed: {err}");
            -1
        }
    }
}
