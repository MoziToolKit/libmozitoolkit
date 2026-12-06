use glam::IVec3;
use xxhash_rust::xxh64::Xxh64;

use mtk_model::normalize_canonical_blockstate;

use super::{hash_static_entities, SPARSE_CANONICAL_VERSION};

fn hash_metadata_header(hasher: &mut Xxh64, min_pos: IVec3, size: IVec3, dimension_str: &str) {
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

/// Computes the sparse authoritative canonical state_hash directly from a `VoxelStorage`.
pub fn compute_sparse_state_hash_for_storage(
    storage: &mtk_voxel_storage::VoxelStorage,
    min_pos: IVec3,
    size: IVec3,
    dimension_str: &str,
) -> u64 {
    let mut hasher = Xxh64::new(0);
    hash_metadata_header(&mut hasher, min_pos, size, dimension_str);

    let max_x = min_pos.x + size.x;
    let max_y = min_pos.y + size.y;
    let max_z = min_pos.z + size.z;

    for y in min_pos.y..max_y {
        let sec_y = y.div_euclid(16);
        let ly = y.rem_euclid(16) as usize;
        let rel_y = (y - min_pos.y) as u32;

        for z in min_pos.z..max_z {
            let sec_z = z.div_euclid(16);
            let lz = z.rem_euclid(16) as usize;
            let rel_z = (z - min_pos.z) as u32;

            let mut x = min_pos.x;
            while x < max_x {
                let sec_x = x.div_euclid(16);
                let next_boundary_x = (sec_x + 1) * 16;
                let next_x = max_x.min(next_boundary_x);

                let sec_coord = IVec3::new(sec_x, sec_y, sec_z);
                if let Some(sec) = storage.sections.get(&sec_coord) {
                    if !sec.is_empty() {
                        for cur_x in x..next_x {
                            let lx = cur_x.rem_euclid(16) as usize;
                            let state = sec.get_local_state(lx, ly, lz);
                            let norm_state = normalize_canonical_blockstate(state);
                            if norm_state != "minecraft:air" {
                                let rel_x = (cur_x - min_pos.x) as u32;
                                hasher.update(&rel_x.to_le_bytes());
                                hasher.update(&rel_y.to_le_bytes());
                                hasher.update(&rel_z.to_le_bytes());

                                let state_bytes = norm_state.as_bytes();
                                hasher.update(&(state_bytes.len() as u16).to_le_bytes());
                                hasher.update(state_bytes);

                                let biome = sec
                                    .biomes
                                    .as_ref()
                                    .and_then(|b| b.get_biome(lx, ly, lz))
                                    .unwrap_or_else(|| storage.get_biome(cur_x, y, z))
                                    .trim();
                                let biome_bytes = if biome.is_empty() {
                                    b"minecraft:plains".as_slice()
                                } else {
                                    biome.as_bytes()
                                };
                                hasher.update(&(biome_bytes.len() as u16).to_le_bytes());
                                hasher.update(biome_bytes);

                                let local_idx = mtk_voxel_storage::block_index(lx, ly, lz) as u16;
                                if let Some(be) = sec.get_block_entity(local_idx) {
                                    let json = be.to_visual_json();
                                    let json_bytes = json.as_bytes();
                                    hasher.update(&(json_bytes.len() as u32).to_le_bytes());
                                    hasher.update(json_bytes);
                                } else {
                                    hasher.update(&0u32.to_le_bytes());
                                }
                            }
                        }
                    }
                }
                x = next_x;
            }
        }
    }

    let static_entries: Vec<([i32; 3], String)> = storage
        .sections
        .values()
        .flat_map(|sec| sec.static_entities.iter())
        .map(|se| (se.block_pos, se.to_visual_json()))
        .collect();
    hash_static_entities(&mut hasher, min_pos, size, static_entries);

    hasher.digest()
}

/// Computes the sparse authoritative canonical state_hash directly from a `VoxelPointCloud`.
pub fn compute_sparse_state_hash_for_point_cloud(
    cloud: &mtk_voxel_storage::VoxelPointCloud,
    min_pos: IVec3,
    size: IVec3,
    dimension_str: &str,
) -> u64 {
    let mut hasher = Xxh64::new(0);
    hash_metadata_header(&mut hasher, min_pos, size, dimension_str);

    let max_x = min_pos.x + size.x;
    let max_y = min_pos.y + size.y;
    let max_z = min_pos.z + size.z;

    let count = cloud.len();
    if count == 0 {
        hasher.update(&0u32.to_le_bytes());
        return hasher.digest();
    }

    // Filter points inside the bounding box and sort in canonical (Y, Z, X) order
    let mut indices: Vec<usize> = (0..count)
        .filter(|&i| {
            let x = cloud.block_x[i];
            let y = cloud.block_y[i];
            let z = cloud.block_z[i];
            x >= min_pos.x
                && x < max_x
                && y >= min_pos.y
                && y < max_y
                && z >= min_pos.z
                && z < max_z
        })
        .collect();

    indices.sort_by(|&a, &b| {
        cloud.block_y[a]
            .cmp(&cloud.block_y[b])
            .then_with(|| cloud.block_z[a].cmp(&cloud.block_z[b]))
            .then_with(|| cloud.block_x[a].cmp(&cloud.block_x[b]))
    });

    enum PaletteEntityKind {
        Static(String),
        Block(String),
    }

    let has_entity_indices =
        cloud.entity_indices.len() == count && !cloud.entity_palette.is_empty();
    let entity_kinds: Vec<Option<PaletteEntityKind>> = if has_entity_indices {
        cloud
            .entity_palette
            .iter()
            .map(|json_str| {
                if let Some(se) = mtk_model::StaticEntityData::from_visual_json(json_str) {
                    Some(PaletteEntityKind::Static(se.to_visual_json()))
                } else {
                    mtk_model::BlockEntityData::from_visual_json(json_str)
                        .map(|be| PaletteEntityKind::Block(be.to_visual_json()))
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut static_entries: Vec<([i32; 3], String)> = Vec::new();

    for i in indices {
        let mut block_entity_json: Option<&str> = None;
        if has_entity_indices {
            let ent_idx = cloud.entity_indices[i];
            if ent_idx >= 0 {
                if let Some(Some(kind)) = entity_kinds.get(ent_idx as usize) {
                    match kind {
                        PaletteEntityKind::Static(json) => {
                            static_entries.push((
                                [cloud.block_x[i], cloud.block_y[i], cloud.block_z[i]],
                                json.clone(),
                            ));
                            continue;
                        }
                        PaletteEntityKind::Block(json) => {
                            block_entity_json = Some(json.as_str());
                        }
                    }
                }
            }
        }

        let state = cloud.state_at(i).unwrap_or("minecraft:air");
        let norm_state = normalize_canonical_blockstate(state);
        if norm_state == "minecraft:air" {
            continue;
        }

        let bx = cloud.block_x[i];
        let by = cloud.block_y[i];
        let bz = cloud.block_z[i];

        let rel_x = (bx - min_pos.x) as u32;
        let rel_y = (by - min_pos.y) as u32;
        let rel_z = (bz - min_pos.z) as u32;

        hasher.update(&rel_x.to_le_bytes());
        hasher.update(&rel_y.to_le_bytes());
        hasher.update(&rel_z.to_le_bytes());

        let state_bytes = norm_state.as_bytes();
        hasher.update(&(state_bytes.len() as u16).to_le_bytes());
        hasher.update(state_bytes);

        let biome = cloud.biome_at(i).unwrap_or("minecraft:plains").trim();
        let biome_bytes = if biome.is_empty() {
            b"minecraft:plains".as_slice()
        } else {
            biome.as_bytes()
        };
        hasher.update(&(biome_bytes.len() as u16).to_le_bytes());
        hasher.update(biome_bytes);

        if let Some(json) = block_entity_json.filter(|s| !s.trim().is_empty()) {
            let json_bytes = json.as_bytes();
            hasher.update(&(json_bytes.len() as u32).to_le_bytes());
            hasher.update(json_bytes);
        } else {
            hasher.update(&0u32.to_le_bytes());
        }
    }

    hash_static_entities(&mut hasher, min_pos, size, static_entries);

    hasher.digest()
}
