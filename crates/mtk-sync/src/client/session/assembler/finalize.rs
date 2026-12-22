use std::collections::HashMap;

use glam::IVec3;
use mtk_voxel_storage::{
    compute_sparse_state_hash_for_storage, SectionBiomes, SectionStorage, VoxelStorage,
};

use super::BaselineAssembler;
use crate::protocol::*;

impl BaselineAssembler {
    /// Validates BASELINE_END, reconstructs VoxelStorage, and verifies state_hash SSOT.
    pub fn finalize(&self, end_pkt: &Packet) -> Result<VoxelStorage, ResyncReason> {
        self.finalize_with_slices(
            end_pkt,
            &self.raw_voxel_indices,
            &self.raw_quart_biome_indices,
            &self.block_entities,
            &self.static_entities,
            &self.filled_maps,
        )
    }

    /// Consumes `self`, freeing raw voxel/biome index buffers immediately after populating
    /// `VoxelStorage` and moving entity/map buffers without cloning.
    pub fn finalize_consuming(mut self, end_pkt: &Packet) -> Result<VoxelStorage, ResyncReason> {
        let raw_voxels = std::mem::take(&mut self.raw_voxel_indices);
        let raw_biomes = std::mem::take(&mut self.raw_quart_biome_indices);
        let block_entities = std::mem::take(&mut self.block_entities);
        let static_entities = std::mem::take(&mut self.static_entities);
        let filled_maps = std::mem::take(&mut self.filled_maps);
        self.finalize_with_owned_parts(
            end_pkt,
            raw_voxels,
            raw_biomes,
            block_entities,
            static_entities,
            filled_maps,
        )
    }

    fn validate_end_packet(&self, end_pkt: &Packet) -> Result<u64, ResyncReason> {
        let (epoch, snapshot_uuid, snapshot_seq, total_chunks_sent, final_state_hash, status) =
            match end_pkt {
                Packet::BaselineEnd {
                    epoch,
                    snapshot_uuid,
                    snapshot_seq,
                    total_chunks_sent,
                    final_state_hash,
                    status,
                } => (
                    *epoch,
                    *snapshot_uuid,
                    *snapshot_seq,
                    *total_chunks_sent,
                    *final_state_hash,
                    *status,
                ),
                _ => return Err(ResyncReason::ChunkCorrupted),
            };

        if status != 0 {
            return Err(ResyncReason::ChunkCorrupted);
        }

        if epoch != self.epoch
            || snapshot_uuid != self.snapshot_uuid
            || snapshot_seq != self.snapshot_seq
        {
            return Err(ResyncReason::ChunkCorrupted);
        }

        if total_chunks_sent != self.chunks_received {
            return Err(ResyncReason::SequenceGap);
        }

        Ok(final_state_hash)
    }

    fn populate_storage_voxels(
        &self,
        storage: &mut VoxelStorage,
        raw_voxel_indices: &[u16],
    ) -> Result<(), ResyncReason> {
        if raw_voxel_indices.len() < self.total_voxels {
            return Err(ResyncReason::ChunkCorrupted);
        }
        let p_len = self.block_palette.len();
        for (idx, &p_idx_raw) in raw_voxel_indices.iter().enumerate().take(self.total_voxels) {
            let p_idx = p_idx_raw as usize;
            if p_idx >= p_len {
                continue;
            }
            let state_str = &self.block_palette[p_idx];

            let (lx, ly, lz) = voxel_index_to_relative_coords(idx, self.size);
            let wx = self.min_pos.x + lx as i32;
            let wy = self.min_pos.y + ly as i32;
            let wz = self.min_pos.z + lz as i32;

            let sec_coord = IVec3::new(wx >> 4, wy >> 4, wz >> 4);
            let sec = storage
                .sections
                .entry(sec_coord)
                .or_insert_with(|| SectionStorage::new(sec_coord));

            let blx = (wx & 15) as usize;
            let bly = (wy & 15) as usize;
            let blz = (wz & 15) as usize;

            sec.set_local(blx, bly, blz, state_str);
        }
        Ok(())
    }

    fn populate_storage_biomes(&self, storage: &mut VoxelStorage, raw_quart_biome_indices: &[u16]) {
        let quart_grid = QuartGrid::from_bounds(self.min_pos, self.size);
        let mut section_biomes_map: HashMap<IVec3, SectionBiomes> = HashMap::new();
        let bp_len = self.biome_palette.len();

        if bp_len == 1 {
            let biome = self.biome_palette[0].clone();
            for sec in storage.sections.values_mut() {
                sec.biomes = Some(SectionBiomes::uniform(biome.clone()));
            }
            storage.finalize_biome_metadata();
        } else if bp_len > 1 && !raw_quart_biome_indices.is_empty() {
            for (q_idx, &b_idx_raw) in raw_quart_biome_indices
                .iter()
                .take(quart_grid.total_quarts)
                .enumerate()
            {
                let b_idx = b_idx_raw as usize;
                if b_idx >= bp_len {
                    continue;
                }
                let biome_str = &self.biome_palette[b_idx];

                let world_q = quart_grid.quart_index_to_world_coords(q_idx);
                let world_qx = world_q.x;
                let world_qy = world_q.y;
                let world_qz = world_q.z;

                let sec_coord = IVec3::new(
                    world_qx.div_euclid(4),
                    world_qy.div_euclid(4),
                    world_qz.div_euclid(4),
                );
                let sb = section_biomes_map
                    .entry(sec_coord)
                    .or_insert_with(|| SectionBiomes::blank(self.biome_palette.clone()));

                let sec_qx = world_qx.rem_euclid(4) as usize;
                let sec_qy = world_qy.rem_euclid(4) as usize;
                let sec_qz = world_qz.rem_euclid(4) as usize;
                sb.set_sampled_quart_biome(sec_qx, sec_qy, sec_qz, biome_str);
            }

            for (sec_coord, mut sb) in section_biomes_map {
                sb.fill_unwritten_nearest();
                if let Some(sec) = storage.sections.get_mut(&sec_coord) {
                    sec.biomes = Some(sb);
                }
            }

            storage.finalize_biome_metadata();
        }
    }

    fn init_storage_shell(&self) -> VoxelStorage {
        let mut storage = VoxelStorage::new();
        storage.min_x = self.min_pos.x;
        storage.min_y = self.min_pos.y;
        storage.min_z = self.min_pos.z;
        storage.size_x = self.size.x;
        storage.size_y = self.size.y;
        storage.size_z = self.size.z;
        storage.has_explicit_bounds = true;
        if let Some(first_biome) = self.biome_palette.first() {
            storage.primary_biome = Some(first_biome.clone());
        }
        storage
    }

    fn finalize_with_slices(
        &self,
        end_pkt: &Packet,
        raw_voxel_indices: &[u16],
        raw_quart_biome_indices: &[u16],
        block_entities: &HashMap<IVec3, mtk_model::BlockEntityData>,
        static_entities: &[mtk_model::StaticEntityData],
        filled_maps: &HashMap<i32, Vec<u8>>,
    ) -> Result<VoxelStorage, ResyncReason> {
        let final_state_hash = self.validate_end_packet(end_pkt)?;
        let mut storage = self.init_storage_shell();
        self.populate_storage_voxels(&mut storage, raw_voxel_indices)?;
        self.populate_storage_biomes(&mut storage, raw_quart_biome_indices);

        for (rel_pos, entity) in block_entities {
            if rel_pos.x < 0
                || rel_pos.x >= self.size.x
                || rel_pos.y < 0
                || rel_pos.y >= self.size.y
                || rel_pos.z < 0
                || rel_pos.z >= self.size.z
            {
                continue;
            }
            let wx = self.min_pos.x + rel_pos.x;
            let wy = self.min_pos.y + rel_pos.y;
            let wz = self.min_pos.z + rel_pos.z;
            let sec_coord = IVec3::new(wx >> 4, wy >> 4, wz >> 4);
            let sec = storage
                .sections
                .entry(sec_coord)
                .or_insert_with(|| SectionStorage::new(sec_coord));
            let blx = (wx & 15) as usize;
            let bly = (wy & 15) as usize;
            let blz = (wz & 15) as usize;
            let local_idx = mtk_voxel_storage::block_index(blx, bly, blz) as u16;
            sec.set_block_entity(local_idx, Some(entity.clone()));
        }

        for se in static_entities {
            storage.add_static_entity(se.clone());
        }

        for (&map_id, rgba) in filled_maps {
            storage.set_filled_map(map_id, rgba.clone());
        }

        let computed_hash = compute_sparse_state_hash_for_storage(
            &storage,
            self.min_pos,
            self.size,
            &self.dimension,
        );
        if computed_hash != final_state_hash {
            return Err(ResyncReason::StateHashMismatch);
        }
        Ok(storage)
    }

    fn finalize_with_owned_parts(
        &self,
        end_pkt: &Packet,
        raw_voxel_indices: Vec<u16>,
        raw_quart_biome_indices: Vec<u16>,
        block_entities: HashMap<IVec3, mtk_model::BlockEntityData>,
        static_entities: Vec<mtk_model::StaticEntityData>,
        filled_maps: HashMap<i32, Vec<u8>>,
    ) -> Result<VoxelStorage, ResyncReason> {
        let final_state_hash = self.validate_end_packet(end_pkt)?;
        let mut storage = self.init_storage_shell();

        self.populate_storage_voxels(&mut storage, &raw_voxel_indices)?;
        drop(raw_voxel_indices);

        self.populate_storage_biomes(&mut storage, &raw_quart_biome_indices);
        drop(raw_quart_biome_indices);

        for (rel_pos, entity) in block_entities {
            if rel_pos.x < 0
                || rel_pos.x >= self.size.x
                || rel_pos.y < 0
                || rel_pos.y >= self.size.y
                || rel_pos.z < 0
                || rel_pos.z >= self.size.z
            {
                continue;
            }
            let wx = self.min_pos.x + rel_pos.x;
            let wy = self.min_pos.y + rel_pos.y;
            let wz = self.min_pos.z + rel_pos.z;
            let sec_coord = IVec3::new(wx >> 4, wy >> 4, wz >> 4);
            let sec = storage
                .sections
                .entry(sec_coord)
                .or_insert_with(|| SectionStorage::new(sec_coord));
            let blx = (wx & 15) as usize;
            let bly = (wy & 15) as usize;
            let blz = (wz & 15) as usize;
            let local_idx = mtk_voxel_storage::block_index(blx, bly, blz) as u16;
            sec.set_block_entity(local_idx, Some(entity));
        }

        for se in static_entities {
            storage.add_static_entity(se);
        }

        for (map_id, rgba) in filled_maps {
            storage.set_filled_map(map_id, rgba);
        }

        let computed_hash = compute_sparse_state_hash_for_storage(
            &storage,
            self.min_pos,
            self.size,
            &self.dimension,
        );
        if computed_hash != final_state_hash {
            return Err(ResyncReason::StateHashMismatch);
        }

        Ok(storage)
    }
}
