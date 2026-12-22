//! # Canonical Voxel Fingerprinting & Content Hashing SSOT
//!
//! Provides the workspace-wide Single Source of Truth (SSOT) for deterministic 64-bit
//! xxHash64 content fingerprinting shared across Live Sync (`mtk-sync` / Yefira RFC v3.1–v3.2),
//! Anvil Save incremental refresh (`mtk-save`), `.mtkscene` interchange, companion point clouds,
//! and host-side meshing configuration diffing (`mtk-voxel`).

mod storage;
#[cfg(test)]
mod tests;

pub use storage::{
    compute_sparse_state_hash_for_point_cloud, compute_sparse_state_hash_for_storage,
};

use glam::IVec3;
use mtk_model::normalize_canonical_blockstate;
use xxhash_rust::xxh64::Xxh64;

/// Canonical encoding version for sparse state hash: `0x04` (voxels + biomes + decoded
/// BlockEntity visual JSON + canonically sorted StaticEntity visual JSON).
pub(crate) const SPARSE_CANONICAL_VERSION: u8 = 0x04;

/// Streaming 64-bit xxHash64 fingerprint builder shared across storage, meshing, save, and sync.
///
/// Enforces deterministic little-endian encoding and canonical float normalization so identical
/// logical states always yield identical 64-bit digests across platforms.
pub struct FingerprintHasher {
    inner: Xxh64,
}

impl Default for FingerprintHasher {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl FingerprintHasher {
    /// Creates a new hasher initialized with seed `0`.
    #[inline]
    pub fn new() -> Self {
        Self::with_seed(0)
    }

    /// Creates a new hasher initialized with an explicit `seed`.
    #[inline]
    pub fn with_seed(seed: u64) -> Self {
        Self {
            inner: Xxh64::new(seed),
        }
    }

    #[inline]
    pub fn write_u8(&mut self, value: u8) {
        self.inner.update(&[value]);
    }

    #[inline]
    pub fn write_bool(&mut self, value: bool) {
        self.write_u8(u8::from(value));
    }

    #[inline]
    pub fn write_u16(&mut self, value: u16) {
        self.inner.update(&value.to_le_bytes());
    }

    #[inline]
    pub fn write_u32(&mut self, value: u32) {
        self.inner.update(&value.to_le_bytes());
    }

    #[inline]
    pub fn write_u64(&mut self, value: u64) {
        self.inner.update(&value.to_le_bytes());
    }

    #[inline]
    pub fn write_i32(&mut self, value: i32) {
        self.inner.update(&value.to_le_bytes());
    }

    /// Writes a canonicalized `f32` (`-0.0` normalized to `+0.0`, NaN canonicalized to `f32::NAN`).
    #[inline]
    pub fn write_f32_canonical(&mut self, value: f32) {
        let bits = if value == 0.0 {
            0.0f32.to_bits()
        } else if value.is_nan() {
            f32::NAN.to_bits()
        } else {
            value.to_bits()
        };
        self.write_u32(bits);
    }

    /// Writes raw bytes without a length prefix.
    #[inline]
    pub fn write_raw_bytes(&mut self, bytes: &[u8]) {
        self.inner.update(bytes);
    }

    /// Writes a `u32` little-endian length prefix followed by the byte slice.
    #[inline]
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_u32(bytes.len() as u32);
        self.inner.update(bytes);
    }

    /// Writes a `u32` little-endian byte length followed by UTF-8 string bytes.
    #[inline]
    pub fn write_str(&mut self, value: &str) {
        self.write_bytes(value.as_bytes());
    }

    /// Writes an optional string with an explicit presence discriminator byte.
    #[inline]
    pub fn write_opt_str(&mut self, value: Option<&str>) {
        match value {
            Some(s) => {
                self.write_u8(1);
                self.write_str(s);
            }
            None => self.write_u8(0),
        }
    }

    /// Finalizes and returns the 64-bit xxHash64 digest.
    #[inline]
    pub fn finish(&self) -> u64 {
        self.inner.digest()
    }

    /// Formats a 64-bit fingerprint digest into canonical `0x` + 16 lowercase hex digits.
    #[inline]
    pub fn format_hex(digest: u64) -> String {
        format!("0x{digest:016x}")
    }

    /// Parses a canonical hex fingerprint string (`0x`-prefixed or bare 1..=16 hex digits).
    pub fn parse_hex(raw: &str) -> Option<u64> {
        let trimmed = raw.trim();
        let hex = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        if hex.is_empty() || hex.len() > 16 {
            return None;
        }
        u64::from_str_radix(hex, 16).ok()
    }
}

/// Computes a 64-bit xxHash64 over arbitrary bytes with the given seed.
#[inline]
pub fn compute_bytes_xxh64(bytes: &[u8], seed: u64) -> u64 {
    xxhash_rust::xxh64::xxh64(bytes, seed)
}

/// Canonical sparse block entry for authoritative 3D volume fingerprinting.
pub struct SparseBlockEntry<'a> {
    pub rel_x: u32,
    pub rel_y: u32,
    pub rel_z: u32,
    pub state: &'a str,
    pub biome: &'a str,
    pub entity_json: Option<&'a str>,
}

/// Computes the authoritative canonical sparse state hash across a 3D bounding volume.
///
/// Only non-air blocks are hashed; air blocks and empty spaces are skipped.
/// Non-air blocks MUST be provided in canonical `(Y-slowest, Z-next, X-fastest)` order.
///
/// Decoded `BlockEntityData` visual JSON is hashed inline per non-air block, and in-bounds
/// `StaticEntityData` entries (paintings, item frames) are hashed in deterministic
/// `(block_pos.y, block_pos.z, block_pos.x, canonical_json)` order right after the block stream.
///
/// Bit-for-bit aligned with Yefira RFC v3.1 / v3.2 Section 3 (`SPARSE_CANONICAL_VERSION = 0x04`).
pub fn compute_sparse_state_hash<'a, I>(
    min_pos: IVec3,
    size: IVec3,
    dimension_str: &str,
    non_air_blocks: I,
    static_entities: &[mtk_model::StaticEntityData],
) -> u64
where
    I: IntoIterator<Item = SparseBlockEntry<'a>>,
{
    let mut hasher = Xxh64::new(0);

    hash_metadata_header(&mut hasher, min_pos, size, dimension_str);

    for entry in non_air_blocks {
        hasher.update(&entry.rel_x.to_le_bytes());
        hasher.update(&entry.rel_y.to_le_bytes());
        hasher.update(&entry.rel_z.to_le_bytes());

        let norm_state = normalize_canonical_blockstate(entry.state);
        let state_bytes = norm_state.as_bytes();
        hasher.update(&(state_bytes.len() as u16).to_le_bytes());
        hasher.update(state_bytes);

        let trimmed_biome = entry.biome.trim();
        let biome_bytes = if trimmed_biome.is_empty() {
            b"minecraft:plains".as_slice()
        } else {
            trimmed_biome.as_bytes()
        };
        hasher.update(&(biome_bytes.len() as u16).to_le_bytes());
        hasher.update(biome_bytes);

        if let Some(json) = entry.entity_json.filter(|s| !s.trim().is_empty()) {
            let json_bytes = json.as_bytes();
            hasher.update(&(json_bytes.len() as u32).to_le_bytes());
            hasher.update(json_bytes);
        } else {
            hasher.update(&0u32.to_le_bytes());
        }
    }

    let static_entries: Vec<([i32; 3], String)> = static_entities
        .iter()
        .map(|se| (se.block_pos, se.to_visual_json()))
        .collect();
    hash_static_entities(&mut hasher, min_pos, size, static_entries);

    hasher.digest()
}

pub(crate) fn hash_metadata_header(
    hasher: &mut Xxh64,
    min_pos: IVec3,
    size: IVec3,
    dimension_str: &str,
) {
    hasher.update(&[SPARSE_CANONICAL_VERSION]);
    let dim_bytes = dimension_str.as_bytes();
    hasher.update(&(dim_bytes.len() as u16).to_le_bytes());
    hasher.update(dim_bytes);
    hasher.update(&min_pos.x.to_le_bytes());
    hasher.update(&min_pos.y.to_le_bytes());
    hasher.update(&min_pos.z.to_le_bytes());
    hasher.update(&(size.x as u32).to_le_bytes());
    hasher.update(&(size.y as u32).to_le_bytes());
    hasher.update(&(size.z as u32).to_le_bytes());
}

pub(crate) fn hash_static_entities(
    hasher: &mut Xxh64,
    min_pos: IVec3,
    size: IVec3,
    mut entries: Vec<([i32; 3], String)>,
) {
    let max_x = min_pos.x + size.x;
    let max_y = min_pos.y + size.y;
    let max_z = min_pos.z + size.z;

    entries.retain(|([wx, wy, wz], _)| {
        *wx >= min_pos.x
            && *wx < max_x
            && *wy >= min_pos.y
            && *wy < max_y
            && *wz >= min_pos.z
            && *wz < max_z
    });

    entries.sort_by(|a, b| {
        a.0[1]
            .cmp(&b.0[1])
            .then_with(|| a.0[2].cmp(&b.0[2]))
            .then_with(|| a.0[0].cmp(&b.0[0]))
            .then_with(|| a.1.cmp(&b.1))
    });

    hasher.update(&(entries.len() as u32).to_le_bytes());
    for (_, json) in entries {
        let bytes = json.as_bytes();
        hasher.update(&(bytes.len() as u32).to_le_bytes());
        hasher.update(bytes);
    }
}
