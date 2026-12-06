//! # Authoritative Baseline Stream Encoder (RFC v3.1 / v3.2 Section 4.3 - 4.6)
//!
//! Encodes 3D voxel selections, biomes, and entities into canonical RFC v3.1 progressive
//! packet streams with Bit-packing, xxHash64 verification, and Zstd compression.

mod stream;

use glam::IVec3;
use std::collections::HashMap;

use mtk_voxel_storage::VoxelStorage;
use stream::assemble_baseline_stream;

use crate::protocol::{
    compute_sparse_state_hash_for_storage, compute_sparse_state_hash_from_raw, Packet,
    ProtocolError, QuartGrid, MAX_SELECTION_VOLUME,
};

/// Configuration for baseline encoding and chunking.
#[derive(Debug, Clone)]
pub struct BaselineEncoderConfig {
    /// Maximum decoded payload bytes per chunk before compression (default: 256 KiB = 262,144).
    pub max_chunk_size: usize,
    /// 0 = Uncompressed, 1 = Zstd compression (default: 1).
    pub compression_mode: u8,
    /// Zstd compression level (1-22, default: 3).
    pub compression_level: i32,
    /// Epoch identifier for this server session.
    pub epoch: u64,
    /// Snapshot UUID.
    pub snapshot_uuid: [u8; 16],
    /// Snapshot sequence ID.
    pub snapshot_seq: u64,
    /// Palette revision ID.
    pub palette_revision: u32,
}

impl Default for BaselineEncoderConfig {
    fn default() -> Self {
        Self {
            max_chunk_size: 256 * 1024, // 256 KiB
            compression_mode: 1,
            compression_level: 3,
            epoch: 1,
            snapshot_uuid: [0u8; 16],
            snapshot_seq: 1,
            palette_revision: 1,
        }
    }
}

/// A fully packaged stream of RFC baseline packets ready to be sent over network.
#[derive(Debug, Clone)]
pub struct BaselineStream {
    pub packets: Vec<Packet>,
    pub state_hash: u64,
    pub total_voxels: u64,
    pub total_chunks: u32,
    pub block_palette: Vec<String>,
    pub biome_palette: Vec<String>,
}

/// Validates selection dimensions and calculates total voxels without overflow.
#[inline]
pub fn validate_baseline_bounds(size: IVec3) -> Result<u64, ProtocolError> {
    if size.x <= 0 || size.y <= 0 || size.z <= 0 {
        return Err(ProtocolError::InvalidDimensions(size.x, size.y, size.z));
    }

    let total_voxels = (size.x as u64)
        .checked_mul(size.y as u64)
        .and_then(|v| v.checked_mul(size.z as u64))
        .ok_or(ProtocolError::ResourceLimitExceeded {
            resource: "Volume Voxels",
            limit: MAX_SELECTION_VOLUME as usize,
            actual: usize::MAX,
        })?;

    if total_voxels > MAX_SELECTION_VOLUME {
        return Err(ProtocolError::ResourceLimitExceeded {
            resource: "Volume Voxels",
            limit: MAX_SELECTION_VOLUME as usize,
            actual: total_voxels as usize,
        });
    }

    Ok(total_voxels)
}

/// Helper to build unique palettes and mapped index tables.
#[derive(Debug, Default)]
struct PaletteBuilder {
    palette: Vec<String>,
    map: HashMap<String, u16>,
}

impl PaletteBuilder {
    fn new_block_palette() -> Self {
        let mut map = HashMap::new();
        map.insert("minecraft:air".to_string(), 0);
        Self {
            palette: vec!["minecraft:air".to_string()],
            map,
        }
    }

    fn new_biome_palette() -> Self {
        Self {
            palette: Vec::new(),
            map: HashMap::new(),
        }
    }

    #[inline]
    fn get_or_insert(&mut self, name: &str) -> u16 {
        if let Some(&idx) = self.map.get(name) {
            idx
        } else {
            let idx = self.palette.len() as u16;
            self.palette.push(name.to_string());
            self.map.insert(name.to_string(), idx);
            idx
        }
    }

    fn finish(mut self, fallback: Option<&str>) -> Vec<String> {
        if self.palette.is_empty() {
            if let Some(fb) = fallback {
                self.palette.push(fb.to_string());
            }
        }
        self.palette
    }
}

/// Encodes an existing `VoxelStorage` into a canonical RFC v3.1 baseline stream.
pub fn encode_baseline_from_storage(
    storage: &VoxelStorage,
    min_pos: IVec3,
    size: IVec3,
    dimension: &str,
    config: &BaselineEncoderConfig,
) -> Result<BaselineStream, ProtocolError> {
    let total_voxels = validate_baseline_bounds(size)?;

    // 1. Build palettes and indices in (Y, Z, X) traversal order
    let mut block_builder = PaletteBuilder::new_block_palette();
    let mut voxel_indices: Vec<u16> = Vec::with_capacity(total_voxels as usize);
    let block_entities: Vec<(IVec3, Vec<u8>)> = Vec::new();

    for ly in 0..size.y {
        let wy = min_pos.y + ly;
        for lz in 0..size.z {
            let wz = min_pos.z + lz;
            for lx in 0..size.x {
                let wx = min_pos.x + lx;
                let raw_block = storage.get_block(wx, wy, wz);
                let state_str = if raw_block.is_empty() || raw_block == "minecraft:air" {
                    "minecraft:air"
                } else {
                    raw_block
                };

                let p_idx = block_builder.get_or_insert(state_str);
                voxel_indices.push(p_idx);
            }
        }
    }
    let block_palette = block_builder.finish(None);

    // 2. Biome scanning on 4x4x4 quart grid
    let quart_grid = QuartGrid::from_bounds(min_pos, size);
    let mut biome_builder = PaletteBuilder::new_biome_palette();
    let mut quart_biome_indices: Vec<u16> = Vec::with_capacity(quart_grid.total_quarts);

    for qy in 0..quart_grid.size_q.y as usize {
        let world_qy = quart_grid.min_q.y + qy as i32;
        for qz in 0..quart_grid.size_q.z as usize {
            let world_qz = quart_grid.min_q.z + qz as i32;
            for qx in 0..quart_grid.size_q.x as usize {
                let world_qx = quart_grid.min_q.x + qx as i32;
                let b_str = storage.get_biome(world_qx * 4, world_qy * 4, world_qz * 4);
                let normalized = if b_str.trim().is_empty() {
                    "minecraft:plains"
                } else {
                    b_str.trim()
                };
                let b_idx = biome_builder.get_or_insert(normalized);
                quart_biome_indices.push(b_idx);
            }
        }
    }
    let biome_palette = biome_builder.finish(Some("minecraft:plains"));

    // 3. Collect in-bounds static entities & compute authoritative state_hash
    let max_x = min_pos.x + size.x;
    let max_y = min_pos.y + size.y;
    let max_z = min_pos.z + size.z;
    let static_entities: Vec<mtk_model::StaticEntityData> = storage
        .sections
        .values()
        .flat_map(|sec| sec.static_entities.iter())
        .filter(|se| {
            let [wx, wy, wz] = se.block_pos;
            wx >= min_pos.x
                && wx < max_x
                && wy >= min_pos.y
                && wy < max_y
                && wz >= min_pos.z
                && wz < max_z
        })
        .cloned()
        .collect();
    let state_hash = compute_sparse_state_hash_for_storage(storage, min_pos, size, dimension);

    // 4. Delegate to chunking assembly
    assemble_baseline_stream(
        min_pos,
        size,
        total_voxels,
        dimension,
        block_palette,
        voxel_indices,
        biome_palette,
        quart_biome_indices,
        block_entities,
        static_entities,
        state_hash,
        config,
    )
}

/// Encodes raw memory arrays into a canonical RFC v3.1 baseline stream (ideal for JNI / low-overhead FFI).
#[allow(clippy::too_many_arguments)]
pub fn encode_baseline_from_raw(
    min_pos: IVec3,
    size: IVec3,
    dimension: &str,
    raw_states: &[u32],
    state_to_name: &[String],
    raw_biomes: &[u32],
    biome_to_name: &[String],
    block_entities: &[(IVec3, Vec<u8>)], // Relative coords + raw uncompressed NBT bytes
    static_entities: &[mtk_model::StaticEntityData],
    config: &BaselineEncoderConfig,
) -> Result<BaselineStream, ProtocolError> {
    let total_voxels = validate_baseline_bounds(size)?;

    if raw_states.len() < total_voxels as usize {
        return Err(ProtocolError::TruncatedPayload {
            field: "raw_states length less than total voxels",
        });
    }

    // 1. Build compact block palette & mapped indices
    let mut block_builder = PaletteBuilder::new_block_palette();
    let mut id_remap: HashMap<u32, u16> = HashMap::new();
    let mut voxel_indices: Vec<u16> = Vec::with_capacity(total_voxels as usize);

    for &raw_id in raw_states.iter().take(total_voxels as usize) {
        if let Some(&p_idx) = id_remap.get(&raw_id) {
            voxel_indices.push(p_idx);
        } else {
            let state_str = state_to_name
                .get(raw_id as usize)
                .map(|s| s.as_str())
                .unwrap_or("minecraft:air");
            let normalized = if state_str.is_empty() || state_str == "minecraft:air" {
                "minecraft:air"
            } else {
                state_str
            };

            let p_idx = block_builder.get_or_insert(normalized);
            id_remap.insert(raw_id, p_idx);
            voxel_indices.push(p_idx);
        }
    }
    let block_palette = block_builder.finish(None);

    // 2. Build biome palette & mapped indices
    let mut biome_builder = PaletteBuilder::new_biome_palette();
    let mut biome_id_remap: HashMap<u32, u16> = HashMap::new();
    let mut quart_biome_indices: Vec<u16> = Vec::with_capacity(raw_biomes.len());

    for &raw_b_id in raw_biomes {
        if let Some(&b_idx) = biome_id_remap.get(&raw_b_id) {
            quart_biome_indices.push(b_idx);
        } else {
            let b_str = biome_to_name
                .get(raw_b_id as usize)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("minecraft:plains");
            let b_idx = biome_builder.get_or_insert(b_str);
            biome_id_remap.insert(raw_b_id, b_idx);
            quart_biome_indices.push(b_idx);
        }
    }
    let biome_palette = biome_builder.finish(Some("minecraft:plains"));

    // 3. Compute state hash using the canonical SSOT calculator (voxels + biomes + decoded
    //    BlockEntity visual JSON + sorted StaticEntity visual JSON).
    let raw_block_entities: Vec<(IVec3, Vec<u8>)> = block_entities
        .iter()
        .filter(|(_, nbt)| !nbt.is_empty())
        .cloned()
        .collect();

    let decoded_block_entities: HashMap<IVec3, String> = raw_block_entities
        .iter()
        .filter_map(|(rel_pos, nbt)| {
            if rel_pos.x < 0
                || rel_pos.x >= size.x
                || rel_pos.y < 0
                || rel_pos.y >= size.y
                || rel_pos.z < 0
                || rel_pos.z >= size.z
            {
                return None;
            }
            let mut be = mtk_save::decode_block_entity_nbt(nbt, i32::MAX)?;
            let idx = (rel_pos.y as usize * size.z as usize + rel_pos.z as usize) * size.x as usize
                + rel_pos.x as usize;
            if let Some(&raw_id) = raw_states.get(idx) {
                if let Some(state_str) = state_to_name.get(raw_id as usize) {
                    be.normalize_for_block_state(state_str);
                }
            }
            Some((*rel_pos, be.to_visual_json()))
        })
        .collect();
    let entity_refs: HashMap<IVec3, &str> = decoded_block_entities
        .iter()
        .map(|(&pos, json)| (pos, json.as_str()))
        .collect();

    let state_hash = compute_sparse_state_hash_from_raw(
        min_pos,
        size,
        dimension,
        raw_states,
        state_to_name,
        raw_biomes,
        biome_to_name,
        &entity_refs,
        static_entities,
    );

    // 4. Delegate to chunking assembly
    assemble_baseline_stream(
        min_pos,
        size,
        total_voxels,
        dimension,
        block_palette,
        voxel_indices,
        biome_palette,
        quart_biome_indices,
        raw_block_entities,
        static_entities.to_vec(),
        state_hash,
        config,
    )
}
