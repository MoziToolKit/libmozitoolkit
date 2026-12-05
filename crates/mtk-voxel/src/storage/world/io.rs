//! `VoxelReader` / `VoxelWriter` trait implementations and cross-section queries.

use glam::IVec3;

use super::container::VoxelStorage;
use crate::storage::SectionStorage;

impl crate::source::VoxelReader for VoxelStorage {
    fn get_block(&self, x: i32, y: i32, z: i32) -> &str {
        VoxelStorage::get_block(self, x, y, z)
    }

    fn get_section(&self, sx: i32, sy: i32, sz: i32) -> Option<&SectionStorage> {
        self.sections.get(&IVec3::new(sx, sy, sz))
    }

    fn contains_section(&self, sx: i32, sy: i32, sz: i32) -> bool {
        self.sections.contains_key(&IVec3::new(sx, sy, sz))
    }

    fn block_bounds(&self) -> Option<(IVec3, IVec3)> {
        if self.size_x > 0 && self.size_y > 0 && self.size_z > 0 {
            Some((
                IVec3::new(self.min_x, self.min_y, self.min_z),
                IVec3::new(
                    self.min_x + self.size_x,
                    self.min_y + self.size_y,
                    self.min_z + self.size_z,
                ),
            ))
        } else {
            None
        }
    }

    fn get_biome(&self, x: i32, y: i32, z: i32) -> &str {
        VoxelStorage::get_biome(self, x, y, z)
    }
}

impl VoxelStorage {
    /// Counts non-air voxels strictly inside `[min_block, max_block]` (inclusive).
    pub fn count_non_air_in_bounds(&self, min_block: IVec3, max_block: IVec3) -> usize {
        let true_min = min_block.min(max_block);
        let true_max = min_block.max(max_block);
        let mut count = 0usize;
        for (&coord, section) in &self.sections {
            if section.non_air_count == 0 {
                continue;
            }
            let base = coord * 16;
            let sec_max = base + IVec3::splat(15);
            if sec_max.x < true_min.x
                || base.x > true_max.x
                || sec_max.y < true_min.y
                || base.y > true_max.y
                || sec_max.z < true_min.z
                || base.z > true_max.z
            {
                continue;
            }
            if base.x >= true_min.x
                && sec_max.x <= true_max.x
                && base.y >= true_min.y
                && sec_max.y <= true_max.y
                && base.z >= true_min.z
                && sec_max.z <= true_max.z
            {
                count += section.non_air_count as usize;
                continue;
            }
            let min_lx = (true_min.x - base.x).clamp(0, 15) as usize;
            let max_lx = (true_max.x - base.x).clamp(0, 15) as usize;
            let min_ly = (true_min.y - base.y).clamp(0, 15) as usize;
            let max_ly = (true_max.y - base.y).clamp(0, 15) as usize;
            let min_lz = (true_min.z - base.z).clamp(0, 15) as usize;
            let max_lz = (true_max.z - base.z).clamp(0, 15) as usize;
            for x in min_lx..=max_lx {
                for y in min_ly..=max_ly {
                    for z in min_lz..=max_lz {
                        let idx = crate::storage::block_index(x, y, z);
                        if section.voxels[idx] != 0 {
                            count += 1;
                        }
                    }
                }
            }
        }
        count
    }

    /// Scans the supplied chunk sections for unknown blockstates lacking both models and textures.
    ///
    /// Cells carrying `BlockEntityData::TransformedBlocks` (whose host cube is suppressed by
    /// `SectionMesher`) skip their host blockstate and instead scan each child `layer.block_state`.
    pub fn scan_unknown_blocks_in_sections<'a, I>(
        sections: I,
        model_db: Option<&mtk_model::BakedModelDatabase>,
        atlas: Option<&mtk_texture::AtlasAddressMap>,
        custom_aliases: Option<&std::collections::HashMap<String, Vec<String>>>,
    ) -> Vec<String>
    where
        I: IntoIterator<Item = &'a SectionStorage>,
    {
        let mut unique_states: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for sec in sections {
            let has_transformed = sec
                .block_entities
                .values()
                .any(|be| matches!(be, mtk_model::BlockEntityData::TransformedBlocks { .. }));
            if !has_transformed {
                unique_states.extend(sec.palette.iter().map(String::as_str));
                continue;
            }
            for be in sec.block_entities.values() {
                if let mtk_model::BlockEntityData::TransformedBlocks { layers } = be {
                    for layer in layers {
                        unique_states.insert(layer.block_state.as_str());
                    }
                }
            }
            for (idx, &pal_idx) in sec.voxels.iter().enumerate() {
                if pal_idx == 0 {
                    continue;
                }
                if matches!(
                    sec.block_entities.get(&(idx as u16)),
                    Some(mtk_model::BlockEntityData::TransformedBlocks { .. })
                ) {
                    continue;
                }
                if let Some(state) = sec.palette.get(pal_idx as usize) {
                    unique_states.insert(state.as_str());
                }
            }
        }
        crate::storage::scan_unknown_blockstates(unique_states, model_db, atlas, custom_aliases)
    }

    /// Scans all chunk section palettes for unknown blockstates lacking both models and textures.
    ///
    /// Cells carrying `BlockEntityData::TransformedBlocks` (whose host cube is suppressed by
    /// `SectionMesher`) skip their host blockstate and instead scan each child `layer.block_state`.
    pub fn scan_unknown_blocks(
        &self,
        model_db: Option<&mtk_model::BakedModelDatabase>,
        atlas: Option<&mtk_texture::AtlasAddressMap>,
        custom_aliases: Option<&std::collections::HashMap<String, Vec<String>>>,
    ) -> Vec<String> {
        Self::scan_unknown_blocks_in_sections(
            self.sections.values(),
            model_db,
            atlas,
            custom_aliases,
        )
    }
}

impl crate::source::VoxelWriter for VoxelStorage {
    fn set_block(&mut self, x: i32, y: i32, z: i32, state: &str, biome: Option<&str>) {
        VoxelStorage::set_block(self, x, y, z, state, biome);
    }

    fn set_section(&mut self, sx: i32, sy: i32, sz: i32, section: SectionStorage) {
        let coord = IVec3::new(sx, sy, sz);
        self.sections.insert(coord, section);
        self.dirty_sections.insert(coord);
        self.known_empty_sections.remove(&coord);
    }

    fn mark_section_dirty(&mut self, sx: i32, sy: i32, sz: i32) {
        self.dirty_sections.insert(IVec3::new(sx, sy, sz));
    }

    fn set_bounds(
        &mut self,
        min_x: i32,
        min_y: i32,
        min_z: i32,
        size_x: i32,
        size_y: i32,
        size_z: i32,
    ) {
        VoxelStorage::set_bounds(self, min_x, min_y, min_z, size_x, size_y, size_z);
    }

    fn clear(&mut self) {
        VoxelStorage::clear(self);
    }
}
