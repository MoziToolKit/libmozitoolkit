use std::collections::HashMap;

use crate::types::VoxelError;

pub(super) const MAX_SPARSE_PALETTE_INDEX: u32 = i32::MAX as u32;
pub(super) const MAX_SPARSE_PALETTE_LEN: usize = (i32::MAX as usize) + 1;

fn compact_used_palette(
    label: &str,
    raw_palette: &[String],
    used: &[bool],
) -> Result<(Vec<String>, Vec<u32>), VoxelError> {
    let mut compact_pal = Vec::new();
    let mut dedup: HashMap<&str, u32> = HashMap::new();
    let mut remap = vec![0u32; raw_palette.len()];

    for (old_idx, entry) in raw_palette.iter().enumerate() {
        if !used[old_idx] {
            continue;
        }
        let new_idx = if let Some(&existing) = dedup.get(entry.as_str()) {
            existing
        } else {
            let next = compact_pal.len();
            if next > MAX_SPARSE_PALETTE_INDEX as usize {
                return Err(VoxelError::InvalidPointCloud(format!(
                    "{label} palette length {} exceeds maximum representable size {}",
                    next + 1,
                    MAX_SPARSE_PALETTE_LEN
                )));
            }
            let next_u32 = next as u32;
            compact_pal.push(entry.clone());
            dedup.insert(entry.as_str(), next_u32);
            next_u32
        };
        remap[old_idx] = new_idx;
    }

    Ok((compact_pal, remap))
}

pub(super) fn compact_palette(
    label: &str,
    raw_palette: &[String],
    raw_indices: &[i32],
) -> Result<(Vec<String>, Vec<u32>), VoxelError> {
    let mut used = vec![false; raw_palette.len()];
    for (pt_idx, &i) in raw_indices.iter().enumerate() {
        if i < 0 || (i as usize) >= raw_palette.len() {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Unrepresentable or out-of-range {label} index {} at point {} (palette len {})",
                i,
                pt_idx,
                raw_palette.len()
            )));
        }
        used[i as usize] = true;
    }

    let (compact_pal, remap) = compact_used_palette(label, raw_palette, &used)?;
    let remapped = raw_indices
        .iter()
        .map(|&old_idx| remap[old_idx as usize])
        .collect();
    Ok((compact_pal, remapped))
}

pub(super) fn compact_entity_palette(
    raw_palette: &[String],
    raw_indices: &[i32],
) -> Result<(Vec<String>, Vec<i32>), VoxelError> {
    let mut used = vec![false; raw_palette.len()];
    for (pt_idx, &e) in raw_indices.iter().enumerate() {
        if e < -1 || (e >= 0 && (e as usize) >= raw_palette.len()) {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Out-of-range entity index {} at point {} (entity palette len {})",
                e,
                pt_idx,
                raw_palette.len()
            )));
        }
        if e >= 0 {
            used[e as usize] = true;
        }
    }

    let (compact_pal, remap) = compact_used_palette("entity", raw_palette, &used)?;
    let remapped = raw_indices
        .iter()
        .map(|&e| if e < 0 { -1 } else { remap[e as usize] as i32 })
        .collect();
    Ok((compact_pal, remapped))
}

#[inline]
pub(super) fn intern_string(palette: &mut Vec<String>, item: &str) -> usize {
    if let Some(pos) = palette.iter().position(|p| p == item) {
        pos
    } else {
        let idx = palette.len();
        palette.push(item.to_string());
        idx
    }
}

pub(super) fn compute_bounds(x: &[i32], y: &[i32], z: &[i32]) -> [i32; 6] {
    if x.is_empty() {
        return [0; 6];
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut min_z = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut max_z = i32::MIN;
    for i in 0..x.len() {
        min_x = min_x.min(x[i]);
        min_y = min_y.min(y[i]);
        min_z = min_z.min(z[i]);
        max_x = max_x.max(x[i]);
        max_y = max_y.max(y[i]);
        max_z = max_z.max(z[i]);
    }
    [
        min_x,
        min_y,
        min_z,
        (max_x - min_x + 1).max(0),
        (max_y - min_y + 1).max(0),
        (max_z - min_z + 1).max(0),
    ]
}
