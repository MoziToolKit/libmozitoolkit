mod array;
mod builder;

use std::collections::HashMap;

pub use array::PaddedVoxelArray;
pub use builder::get_section_padded_array;
use mtk_core::constants::voxel::{padded_index, PADDED_SIZE, PADDED_VOLUME};
use mtk_voxel_storage::SectionStorage;

#[inline]
fn extract_canonical_state_str(raw_state: &str) -> &str {
    if raw_state.is_empty() || raw_state == "minecraft:air" {
        return "minecraft:air";
    }
    let mut res = raw_state;
    if let Some(stripped) = raw_state.strip_prefix("{\"state\":\"") {
        if let Some(end_idx) = stripped.find('"') {
            res = &stripped[..end_idx];
        }
    }
    mtk_model::normalize_canonical_blockstate(res)
}

/// Builds a `18x18x18` padded array for `section` with a 1-voxel neighborhood apron.
///
/// `get_neighbor` receives local coordinates `(lx, ly, lz)` in `-1..=16`
/// for voxels outside the `0..16` section boundary.
pub fn build_section_padded_array<'a, F>(
    section: &SectionStorage,
    mut get_neighbor: F,
) -> PaddedVoxelArray
where
    F: FnMut(i32, i32, i32) -> &'a str,
{
    let mut palette_map = HashMap::<String, u16>::with_capacity(section.palette.len() + 16);
    let mut palette = section.palette.clone();
    for (i, st) in palette.iter().enumerate() {
        palette_map.insert(st.clone(), i as u16);
    }

    let mut last_cached_id: Option<u16> = None;
    let mut get_or_insert = |st: &str| -> u16 {
        if let Some(id) = last_cached_id {
            if let Some(existing) = palette.get(id as usize) {
                if existing.as_str() == st {
                    return id;
                }
            }
        }
        if let Some(&id) = palette_map.get(st) {
            last_cached_id = Some(id);
            id
        } else {
            let id = palette.len() as u16;
            let s = st.to_string();
            palette.push(s.clone());
            palette_map.insert(s, id);
            last_cached_id = Some(id);
            id
        }
    };

    let mut padded = vec![0u16; PADDED_VOLUME];

    // 1. Bulk copy the core 16x16x16 voxels row by row (256 copy_from_slice operations)
    for x in 0..16 {
        let px = x + 1;
        for y in 0..16 {
            let py = y + 1;
            let src_start = (x << 8) | (y << 4);
            let dst_start = px * (PADDED_SIZE * PADDED_SIZE) + py * PADDED_SIZE + 1;
            padded[dst_start..dst_start + 16]
                .copy_from_slice(&section.voxels[src_start..src_start + 16]);
        }
    }

    // 2. Populate only the apron (the outer 1-voxel thick boundary, 1736 voxels)
    // Face -X (px = 0)
    for py in 0..PADDED_SIZE {
        let ly = py as i32 - 1;
        for pz in 0..PADDED_SIZE {
            let lz = pz as i32 - 1;
            let pad_idx = py * PADDED_SIZE + pz; // px = 0
            let n_state = get_neighbor(-1, ly, lz);
            padded[pad_idx] = get_or_insert(extract_canonical_state_str(n_state));
        }
    }

    // Face +X (px = 17)
    for py in 0..PADDED_SIZE {
        let ly = py as i32 - 1;
        for pz in 0..PADDED_SIZE {
            let lz = pz as i32 - 1;
            let pad_idx = 17 * (PADDED_SIZE * PADDED_SIZE) + py * PADDED_SIZE + pz; // px = 17
            let n_state = get_neighbor(16, ly, lz);
            padded[pad_idx] = get_or_insert(extract_canonical_state_str(n_state));
        }
    }

    // Intermediate X (px = 1..17)
    for px in 1..17 {
        let lx = px as i32 - 1;
        let px_offset = px * (PADDED_SIZE * PADDED_SIZE);

        // Face -Y (py = 0)
        for pz in 0..PADDED_SIZE {
            let lz = pz as i32 - 1;
            let pad_idx = px_offset + pz; // py = 0
            let n_state = get_neighbor(lx, -1, lz);
            padded[pad_idx] = get_or_insert(extract_canonical_state_str(n_state));
        }

        // Face +Y (py = 17)
        for pz in 0..PADDED_SIZE {
            let lz = pz as i32 - 1;
            let pad_idx = px_offset + 17 * PADDED_SIZE + pz; // py = 17
            let n_state = get_neighbor(lx, 16, lz);
            padded[pad_idx] = get_or_insert(extract_canonical_state_str(n_state));
        }

        // Face -Z and +Z (py = 1..17, pz = 0 and pz = 17)
        for py in 1..17 {
            let ly = py as i32 - 1;
            let py_offset = px_offset + py * PADDED_SIZE;

            // pz = 0
            let n_state_z0 = get_neighbor(lx, ly, -1);
            padded[py_offset] = get_or_insert(extract_canonical_state_str(n_state_z0));

            // pz = 17
            let n_state_z17 = get_neighbor(lx, ly, 16);
            padded[py_offset + 17] = get_or_insert(extract_canonical_state_str(n_state_z17));
        }
    }

    PaddedVoxelArray {
        coord: section.coord,
        palette,
        padded_voxels: padded,
        is_empty: section.is_empty(),
        biome_data: None,
        biome_column_names: None,
        block_entities: section.block_entities.clone(),
        static_entities: section.static_entities.clone(),
    }
}
