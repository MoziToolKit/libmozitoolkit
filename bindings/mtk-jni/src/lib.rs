// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! # `mtk-jni` - Java Native Interface Bindings for libmtk
//!
//! Exposes authoritative Live Sync RFC v3.1 / v3.2 WebSocket server,
//! baseline streaming, delta submission, and event polling to JVM callers.

use jni::objects::{JByteArray, JClass};
use jni::sys::{jlong, jstring};
use jni::JNIEnv;

pub(crate) mod convert;
pub mod event;
mod handle;
pub mod server;
mod static_entities;

/// Authoritative JNI ABI signature shared with `NativeSync.EXPECTED_ABI_SIGNATURE`.
/// Bump whenever any `NativeSync` native method signature or struct layout changes.
const ABI_SIGNATURE: &str = "v6:baseline17-nbt:deltas5-nbt:be-sub";

/// Returns the native library's ABI signature string so JVM callers fail fast on mismatch
/// instead of hitting undefined register/stack behavior (SIGSEGV).
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeGetAbiSignature(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    match env.new_string(ABI_SIGNATURE) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Computes 64-bit xxHash (xxHash64) over arbitrary byte array.
#[no_mangle]
pub extern "system" fn Java_com_mozi1924_yefira_encoder_NativeSync_nativeXxHash64(
    env: JNIEnv,
    _class: JClass,
    data: JByteArray,
    seed: jlong,
) -> jlong {
    if data.is_null() {
        return 0;
    }
    let bytes = match env.convert_byte_array(&data) {
        Ok(b) => b,
        Err(_) => return 0,
    };
    mtk_voxel_storage::compute_bytes_xxh64(&bytes, seed as u64) as jlong
}
