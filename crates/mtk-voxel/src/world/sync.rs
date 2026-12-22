//! Storage delta synchronization routines for VoxelWorld.

use std::collections::{HashMap, HashSet};

use glam::IVec3;

use mtk_voxel_storage::{SectionBiomes, SectionStorage, VoxelStorage};

use super::VoxelWorld;

/// Every section whose padded 18^3 array can observe a change in a neighbouring section.
///
/// The mesher samples a full 3x3x3 neighbourhood, so diagonal sections must be invalidated
/// too, not just the six orthogonal ones.
pub(crate) const NEIGHBOUR_OFFSETS_26: [IVec3; 26] = [
    IVec3::new(-1, -1, -1),
    IVec3::new(-1, -1, 0),
    IVec3::new(-1, -1, 1),
    IVec3::new(-1, 0, -1),
    IVec3::new(-1, 0, 0),
    IVec3::new(-1, 0, 1),
    IVec3::new(-1, 1, -1),
    IVec3::new(-1, 1, 0),
    IVec3::new(-1, 1, 1),
    IVec3::new(0, -1, -1),
    IVec3::new(0, -1, 0),
    IVec3::new(0, -1, 1),
    IVec3::new(0, 0, -1),
    IVec3::new(0, 0, 1),
    IVec3::new(0, 1, -1),
    IVec3::new(0, 1, 0),
    IVec3::new(0, 1, 1),
    IVec3::new(1, -1, -1),
    IVec3::new(1, -1, 0),
    IVec3::new(1, -1, 1),
    IVec3::new(1, 0, -1),
    IVec3::new(1, 0, 0),
    IVec3::new(1, 0, 1),
    IVec3::new(1, 1, -1),
    IVec3::new(1, 1, 0),
    IVec3::new(1, 1, 1),
];

/// Compares two optional 3D quart biome blocks semantically, ignoring palette ordering,
/// unused extra palette entries (e.g. when selection expands into a new biome), and
/// uniform vs. dense representation differences.
fn biomes_semantically_equal(a: &Option<SectionBiomes>, b: &Option<SectionBiomes>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
        (Some(sa), Some(sb)) => {
            if sa.palette == sb.palette && sa.indices == sb.indices {
                return true;
            }
            for qy in 0..4 {
                for qz in 0..4 {
                    for qx in 0..4 {
                        if sa.get_quart_biome(qx, qy, qz) != sb.get_quart_biome(qx, qy, qz) {
                            return false;
                        }
                    }
                }
            }
            true
        }
    }
}

/// Compares two 16x16x16 sections semantically, ignoring palette index reordering or
/// unreferenced stale palette entries left behind by prior delta edits.
fn sections_semantically_equal(a: &SectionStorage, b: &SectionStorage) -> bool {
    if a.coord != b.coord
        || a.non_air_count != b.non_air_count
        || a.block_entities != b.block_entities
        || a.static_entities != b.static_entities
        || !biomes_semantically_equal(&a.biomes, &b.biomes)
    {
        return false;
    }

    if a.palette == b.palette {
        return a.voxels == b.voxels;
    }

    // Build a lookup from `a`'s palette index to `b`'s palette index.
    let a_to_b: Vec<Option<u16>> = if b.palette.len() <= 32 {
        a.palette
            .iter()
            .map(|state| {
                b.palette
                    .iter()
                    .position(|other| other == state)
                    .map(|idx| idx as u16)
            })
            .collect()
    } else {
        let b_map: HashMap<&str, u16> = b
            .palette
            .iter()
            .enumerate()
            .map(|(idx, s)| (s.as_str(), idx as u16))
            .collect();
        a.palette
            .iter()
            .map(|state| b_map.get(state.as_str()).copied())
            .collect()
    };

    for (&ai, &bi) in a.voxels.iter().zip(b.voxels.iter()) {
        if a_to_b.get(ai as usize).copied().flatten() != Some(bi) {
            return false;
        }
    }
    true
}

#[inline]
fn mark_with_neighbors(dirty: &mut HashSet<IVec3>, coord: IVec3) {
    dirty.insert(coord);
    for offset in NEIGHBOUR_OFFSETS_26 {
        dirty.insert(coord + offset);
    }
}

impl VoxelWorld {
    /// Syncs world storage with an updated storage instance and marks only sections
    /// with modified section content (and their immediate boundary neighbors) as dirty.
    /// Returns the number of dirty sections requiring meshing.
    pub fn sync_from_storage(&mut self, new_storage: &VoxelStorage) -> usize {
        let mut dirty = HashSet::new();
        let mut storage_changed = false;

        // 1. Check sections removed in new_storage
        for &coord in self.storage.sections.keys() {
            if !new_storage.sections.contains_key(&coord) {
                storage_changed = true;
                mark_with_neighbors(&mut dirty, coord);
            }
        }

        // 2. Check sections added or semantically modified in new_storage
        for (&coord, new_sec) in &new_storage.sections {
            if let Some(old_sec) = self.storage.sections.get_mut(&coord) {
                if !sections_semantically_equal(old_sec, new_sec) {
                    storage_changed = true;
                    mark_with_neighbors(&mut dirty, coord);
                    *old_sec = new_sec.clone();
                }
            } else {
                storage_changed = true;
                mark_with_neighbors(&mut dirty, coord);
                self.storage.sections.insert(coord, new_sec.clone());
            }
        }

        // Remove sections from old storage that are missing in new_storage
        self.storage
            .sections
            .retain(|coord, _| new_storage.sections.contains_key(coord));

        // 3. Diff column biomes on existing overlapping columns (new/removed columns are
        //    already covered by added/removed sections + 26-neighbor invalidation).
        let mut dirty_biome_chunks: HashSet<(i32, i32)> = HashSet::new();
        for (&col, new_biome) in &new_storage.biome_column_map {
            if let Some(old_biome) = self.storage.biome_column_map.get(&col) {
                if old_biome != new_biome {
                    storage_changed = true;
                    let cx = col[0] >> 4;
                    let cz = col[1] >> 4;
                    for dz in -1..=1 {
                        for dx in -1..=1 {
                            dirty_biome_chunks.insert((cx + dx, cz + dz));
                        }
                    }
                }
            }
        }
        let primary_biome_changed = self.storage.primary_biome != new_storage.primary_biome;
        if primary_biome_changed {
            storage_changed = true;
        }
        if !dirty_biome_chunks.is_empty() || primary_biome_changed {
            for (&coord, sec) in &self.storage.sections {
                if dirty_biome_chunks.contains(&(coord.x, coord.z))
                    || (primary_biome_changed && sec.biomes.is_none())
                {
                    dirty.insert(coord);
                }
            }
        }

        // 4. Sync filled maps and dirty any section whose item frame references an updated map.
        let mut changed_map_ids: HashSet<i32> = HashSet::new();
        for (&map_id, new_rgba) in &new_storage.filled_maps {
            if self.storage.filled_maps.get(&map_id) != Some(new_rgba) {
                storage_changed = true;
                self.storage.filled_maps.insert(map_id, new_rgba.clone());
                changed_map_ids.insert(map_id);
            }
        }
        if !changed_map_ids.is_empty() {
            for (&coord, sec) in &self.storage.sections {
                let references_map = sec.static_entities.iter().any(|se| {
                    matches!(
                        &se.kind,
                        mtk_model::StaticEntityKind::ItemFrame {
                            item: Some(item),
                            ..
                        } if item.map_id.is_some_and(|id| changed_map_ids.contains(&id))
                    )
                });
                if references_map {
                    dirty.insert(coord);
                }
            }
        }

        // 5. Sync bounds, biome maps, and empty section bookkeeping
        let bounds_changed = self.storage.min_x != new_storage.min_x
            || self.storage.min_y != new_storage.min_y
            || self.storage.min_z != new_storage.min_z
            || self.storage.size_x != new_storage.size_x
            || self.storage.size_y != new_storage.size_y
            || self.storage.size_z != new_storage.size_z
            || self.storage.has_explicit_bounds != new_storage.has_explicit_bounds;
        if bounds_changed {
            storage_changed = true;
        }
        self.storage.min_x = new_storage.min_x;
        self.storage.min_y = new_storage.min_y;
        self.storage.min_z = new_storage.min_z;
        self.storage.size_x = new_storage.size_x;
        self.storage.size_y = new_storage.size_y;
        self.storage.size_z = new_storage.size_z;
        self.storage.has_explicit_bounds = new_storage.has_explicit_bounds;
        self.storage.primary_biome = new_storage.primary_biome.clone();
        self.storage.biome_column_map = new_storage.biome_column_map.clone();
        self.storage.known_empty_sections = new_storage.known_empty_sections.clone();
        if storage_changed {
            self.storage.advance_generation();
        }

        // Never drop dirt queued before this sync: a section edited locally between meshes
        // would otherwise keep its stale geometry until something else touched it.
        self.storage.dirty_sections.extend(dirty);
        self.sync_selection_bounds();
        self.storage.dirty_sections.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_with_one_section() -> (VoxelWorld, VoxelStorage) {
        let mut storage = VoxelStorage::new();
        storage.set_block(0, 0, 0, "minecraft:stone", None);
        let mut world = VoxelWorld::from_storage(storage.clone(), None, None, None);
        // Prime selection bounds once: the first sync of a fresh world legitimately marks
        // everything dirty, which would mask what the following edits do.
        world.sync_from_storage(&storage);
        world.storage.clear_dirty_sections();
        (world, storage)
    }

    #[test]
    fn sync_keeps_dirt_queued_before_the_sync() {
        let (mut world, storage) = world_with_one_section();

        // A local edit queues a section, then a sync arrives with identical content.
        world.storage.dirty_sections.insert(IVec3::new(0, 0, 0));

        let count = world.sync_from_storage(&storage);

        assert_eq!(count, 1, "the pre-existing dirty section must survive");
        assert!(world.storage.dirty_sections.contains(&IVec3::new(0, 0, 0)));
    }

    #[test]
    fn sync_dirties_diagonal_neighbours_of_a_changed_section() {
        let (mut world, storage) = world_with_one_section();

        let mut changed = storage.clone();
        changed.set_block(1, 0, 0, "minecraft:dirt", None);
        world.sync_from_storage(&changed);

        // Section (0,0,0) changed, so the diagonal section (-1,-1,-1) samples a stale
        // padded array unless it is invalidated as well.
        assert!(
            world
                .storage
                .dirty_sections
                .contains(&IVec3::new(-1, -1, -1)),
            "diagonal neighbour must be dirtied, got {:?}",
            world.storage.dirty_sections
        );
    }

    #[test]
    fn sync_ignores_palette_reordering_and_stale_entries() {
        let mut s1 = VoxelStorage::new();
        s1.set_bounds(0, 0, 0, 16, 16, 16);
        s1.set_block(0, 0, 0, "minecraft:oak_planks", None);
        s1.set_block(1, 0, 0, "minecraft:stone", None);
        // Break oak_planks: leaves an unused palette entry in s1's section.
        s1.set_block(0, 0, 0, "minecraft:air", None);

        let cfg = crate::MesherConfig {
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
            ..Default::default()
        };
        let mut world = VoxelWorld::from_storage(s1, Some(cfg), None, None);
        world.storage.clear_dirty_sections();

        // Build semantically identical storage with a clean, compact palette.
        let mut s2 = VoxelStorage::new();
        s2.set_bounds(0, 0, 0, 16, 16, 16);
        s2.set_block(1, 0, 0, "minecraft:stone", None);

        let dirty = world.sync_from_storage(&s2);
        assert_eq!(
            dirty, 0,
            "semantically identical section with different palette must not be marked dirty"
        );
    }

    #[test]
    fn sync_ignores_biome_palette_expansion_on_unchanged_section() {
        let mut s1 = VoxelStorage::new();
        s1.set_bounds(0, 0, 0, 16, 16, 16);
        s1.set_block(0, 0, 0, "minecraft:grass_block", Some("minecraft:plains"));
        if let Some(sec) = s1.sections.get_mut(&IVec3::ZERO) {
            sec.biomes = Some(SectionBiomes::uniform("minecraft:plains"));
        }

        let cfg = crate::MesherConfig {
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
            ..Default::default()
        };
        let mut world = VoxelWorld::from_storage(s1, Some(cfg), None, None);
        world.storage.clear_dirty_sections();

        // Simulate selection expanding into a desert biome: section (0,0,0) gets a dense
        // multi-entry biome palette even though every quart is still plains.
        let mut s2 = VoxelStorage::new();
        s2.set_bounds(0, 0, 0, 16, 16, 16);
        s2.set_block(0, 0, 0, "minecraft:grass_block", Some("minecraft:plains"));
        let mut sb = SectionBiomes::blank(vec![
            "minecraft:desert".to_string(),
            "minecraft:plains".to_string(),
        ]);
        for qy in 0..4 {
            for qz in 0..4 {
                for qx in 0..4 {
                    sb.set_sampled_quart_biome(qx, qy, qz, "minecraft:plains");
                }
            }
        }
        if let Some(sec) = s2.sections.get_mut(&IVec3::ZERO) {
            sec.biomes = Some(sb);
        }

        let dirty = world.sync_from_storage(&s2);
        assert_eq!(
            dirty, 0,
            "biome palette expansion without effective biome change must not dirty section"
        );
    }

    #[test]
    fn sync_dirties_item_frame_section_when_filled_map_changes() {
        let mut s1 = VoxelStorage::new();
        s1.set_bounds(0, 0, 0, 32, 16, 16);
        s1.set_block(0, 0, 0, "minecraft:stone", None);
        s1.set_block(20, 0, 0, "minecraft:stone", None);
        s1.add_static_entity(mtk_model::StaticEntityData {
            entity_uuid: Some("frame-1".to_string()),
            pos: [20.5, 1.5, 0.5],
            block_pos: [20, 1, 0],
            facing: mtk_core::Direction::North,
            kind: mtk_model::StaticEntityKind::ItemFrame {
                glowing: false,
                invisible: false,
                fixed: false,
                item_rotation: 0,
                item: Some(mtk_model::FramedItemData {
                    item_id: "minecraft:filled_map".to_string(),
                    item_model: None,
                    block_state_properties: Default::default(),
                    trim_material: None,
                    custom_model_data: None,
                    present_components: Default::default(),
                    block_entity: None,
                    dyed_color: None,
                    map_id: Some(7),
                }),
            },
        });
        s1.set_filled_map(7, vec![0u8; 128 * 128 * 4]);

        let cfg = crate::MesherConfig {
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
            ..Default::default()
        };
        let mut world = VoxelWorld::from_storage(s1.clone(), Some(cfg), None, None);
        world.storage.clear_dirty_sections();

        let mut s2 = s1;
        s2.set_filled_map(7, vec![255u8; 128 * 128 * 4]);

        let dirty = world.sync_from_storage(&s2);
        assert_eq!(dirty, 1);
        assert!(world.storage.dirty_sections.contains(&IVec3::new(1, 0, 0)));
        assert!(!world.storage.dirty_sections.contains(&IVec3::ZERO));
    }
}
