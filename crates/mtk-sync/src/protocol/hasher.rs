//! # Live Sync Wire-Protocol Hashing & Codec Helpers (RFC v3.1 / v3.2)
//!
//! Core canonical sparse state hashing (`compute_sparse_state_hash*`) lives in
//! `mtk-voxel-storage`. This module retains only wire-protocol-specific helpers:
//! raw flat-array hashing over RFC `QuartGrid`, UUID parsing/formatting, and
//! direction facing byte mapping.

use glam::IVec3;
use mtk_model::normalize_canonical_blockstate;
use mtk_voxel_storage::{compute_sparse_state_hash, SparseBlockEntry};

/// Computes the authoritative canonical sparse state hash directly from raw memory arrays
/// laid out in RFC v3.1 `(Y, Z, X)` voxel + `QuartGrid` order.
///
/// Delegates to [`mtk_voxel_storage::compute_sparse_state_hash`] so results are guaranteed
/// bit-for-bit equivalent with [`mtk_voxel_storage::compute_sparse_state_hash_for_storage`].
#[allow(clippy::too_many_arguments)]
pub fn compute_sparse_state_hash_from_raw(
    min_pos: IVec3,
    size: IVec3,
    dimension_str: &str,
    raw_states: &[u32],
    state_palette: &[String],
    raw_biomes: &[u32],
    biome_palette: &[String],
    entity_map: &std::collections::HashMap<IVec3, &str>,
    static_entities: &[mtk_model::StaticEntityData],
) -> u64 {
    let quart_grid = super::quart::QuartGrid::from_bounds(min_pos, size);
    let total_voxels = (size.x as usize) * (size.y as usize) * (size.z as usize);

    let non_air_iter =
        raw_states
            .iter()
            .take(total_voxels)
            .enumerate()
            .filter_map(|(idx, &raw_id)| {
                let state_str = if (raw_id as usize) < state_palette.len() {
                    &state_palette[raw_id as usize]
                } else {
                    "minecraft:air"
                };

                let norm_state = normalize_canonical_blockstate(state_str);
                if norm_state == "minecraft:air" {
                    return None;
                }

                let (lx, ly, lz) = super::quart::voxel_index_to_relative_coords(idx, size);

                let q_idx = quart_grid.relative_voxel_to_quart_index(lx, ly, lz);
                let raw_b_id = raw_biomes.get(q_idx).copied().unwrap_or(0);
                let biome = if (raw_b_id as usize) < biome_palette.len() {
                    &biome_palette[raw_b_id as usize]
                } else {
                    "minecraft:plains"
                };

                let entity_json = entity_map
                    .get(&IVec3::new(lx as i32, ly as i32, lz as i32))
                    .copied();

                Some(SparseBlockEntry {
                    rel_x: lx,
                    rel_y: ly,
                    rel_z: lz,
                    state: state_str,
                    biome,
                    entity_json,
                })
            });

    compute_sparse_state_hash(min_pos, size, dimension_str, non_air_iter, static_entities)
}

/// Parses a UUID string in canonical 8-4-4-4-12 or 32-hex-digit form into `(most_sig, least_sig)`.
///
/// Returns `Err(ProtocolError::InvalidUuid)` for any other input, including garbage,
/// wrong lengths, non-ASCII, or non-hex characters. Never returns `(0, 0)` for bad input.
pub fn parse_canonical_uuid(s: &str) -> Result<(u64, u64), crate::protocol::error::ProtocolError> {
    let bytes = s.as_bytes();

    let hex32: Option<[u8; 32]> = if bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
    {
        let mut buf = [0u8; 32];
        let positions: [usize; 32] = [
            0, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 14, 15, 16, 17, 19, 20, 21, 22, 24, 25, 26, 27,
            28, 29, 30, 31, 32, 33, 34, 35,
        ];
        let mut all_hex = true;
        for (dst, &src_pos) in buf.iter_mut().zip(positions.iter()) {
            let ch = bytes[src_pos];
            if !ch.is_ascii_hexdigit() {
                all_hex = false;
                break;
            }
            *dst = ch;
        }
        if all_hex {
            Some(buf)
        } else {
            None
        }
    } else {
        None
    };

    let hex32: [u8; 32] = if let Some(h) = hex32 {
        h
    } else if bytes.len() == 32 && bytes.iter().all(|b| b.is_ascii_hexdigit()) {
        let mut buf = [0u8; 32];
        buf.copy_from_slice(bytes);
        buf
    } else {
        return Err(crate::protocol::error::ProtocolError::InvalidUuid(
            s.chars().take(64).collect(),
        ));
    };

    let high_str = std::str::from_utf8(&hex32[..16])
        .map_err(|_| crate::protocol::error::ProtocolError::InvalidUuid(s.to_string()))?;
    let low_str = std::str::from_utf8(&hex32[16..])
        .map_err(|_| crate::protocol::error::ProtocolError::InvalidUuid(s.to_string()))?;

    let high = u64::from_str_radix(high_str, 16)
        .map_err(|_| crate::protocol::error::ProtocolError::InvalidUuid(s.to_string()))?;
    let low = u64::from_str_radix(low_str, 16)
        .map_err(|_| crate::protocol::error::ProtocolError::InvalidUuid(s.to_string()))?;

    Ok((high, low))
}

/// Formats `(most_sig, least_sig)` u64 halves into canonical 8-4-4-4-12 UUID string.
pub fn format_uuid(most: u64, least: u64) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (most >> 32) as u32,
        (most >> 16) as u16,
        most as u16,
        (least >> 48) as u16,
        least & 0x0000_ffff_ffff_ffff
    )
}

/// Parses a 32-hex / hyphenated / `0x`-prefixed UUID into 16 big-endian bytes, returning zeroes on invalid input.
pub fn parse_uuid_bytes(raw: &str) -> [u8; 16] {
    let trimmed = raw
        .trim()
        .strip_prefix("0x")
        .or_else(|| raw.trim().strip_prefix("0X"))
        .unwrap_or_else(|| raw.trim());
    let Ok((hi, lo)) = parse_canonical_uuid(trimmed) else {
        return [0u8; 16];
    };
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&hi.to_be_bytes());
    out[8..].copy_from_slice(&lo.to_be_bytes());
    out
}

/// Maps optional Direction to canonical RFC v3.2 facing byte:
/// 0:Down, 1:Up, 2:North, 3:South, 4:West, 5:East, 255:None.
pub fn direction_to_facing_byte(dir: Option<mtk_core::Direction>) -> u8 {
    match dir {
        Some(mtk_core::Direction::Down) => 0,
        Some(mtk_core::Direction::Up) => 1,
        Some(mtk_core::Direction::North) => 2,
        Some(mtk_core::Direction::South) => 3,
        Some(mtk_core::Direction::West) => 4,
        Some(mtk_core::Direction::East) => 5,
        None => 255,
    }
}

/// Maps RFC v3.2 facing byte back to Direction.
pub fn facing_byte_to_direction(facing: u8) -> Option<mtk_core::Direction> {
    match facing {
        0 => Some(mtk_core::Direction::Down),
        1 => Some(mtk_core::Direction::Up),
        2 => Some(mtk_core::Direction::North),
        3 => Some(mtk_core::Direction::South),
        4 => Some(mtk_core::Direction::West),
        5 => Some(mtk_core::Direction::East),
        _ => None,
    }
}

#[cfg(test)]
#[path = "hasher_tests.rs"]
mod tests;
