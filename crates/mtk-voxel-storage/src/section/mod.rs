use std::collections::HashMap;

use glam::IVec3;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::types::VoxelError;

pub use mtk_core::constants::voxel::{block_index, padded_index, SECTION_SIZE, SECTION_VOLUME};

/// Extracts canonical Minecraft blockstate identifier from raw state or JSON-wrapped string.
/// Delegates to `mtk_model::normalize_canonical_blockstate` as the canonical SSOT.
#[inline]
pub(crate) fn extract_canonical_state_str(raw_state: &str) -> &str {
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

/// 16x16x16 Chunk Section with dense palette-indexed storage and non-air tracking.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "SectionStorageDef"))]
pub struct SectionStorage {
    /// Section coordinate in 16-block chunk grid (e.g. `[cx, cy, cz]`).
    pub coord: IVec3,
    /// Palette mapping index `u16` -> BlockState string (slot 0 is always "minecraft:air").
    pub palette: Vec<String>,
    /// Dense 4096-element palette-indexed array (`x * 256 + y * 16 + z`).
    #[cfg_attr(feature = "serde", serde(with = "serde_voxels"))]
    pub voxels: Box<[u16; SECTION_VOLUME]>,
    /// Number of non-air voxels currently in this section.
    pub non_air_count: u32,
    /// Optional 3D 4x4x4 quart paletted biomes for this section.
    #[cfg_attr(feature = "serde", serde(default))]
    pub biomes: Option<super::biome::SectionBiomes>,
    /// RFC v3.2: Sparse block entities in this 16x16x16 section.
    /// Key is local block index (0..4095: lx * 256 + ly * 16 + lz).
    #[cfg_attr(feature = "serde", serde(default))]
    pub block_entities: HashMap<u16, mtk_model::BlockEntityData>,
    /// Static entities (paintings, item frames) whose anchor falls inside this 16x16x16 section.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub static_entities: Vec<mtk_model::StaticEntityData>,
}

#[cfg(feature = "serde")]
#[derive(Deserialize)]
struct SectionStorageDef {
    coord: IVec3,
    palette: Vec<String>,
    #[serde(with = "serde_voxels")]
    voxels: Box<[u16; SECTION_VOLUME]>,
    non_air_count: u32,
    #[serde(default)]
    biomes: Option<super::biome::SectionBiomes>,
    #[serde(default)]
    block_entities: HashMap<u16, mtk_model::BlockEntityData>,
    #[serde(default)]
    static_entities: Vec<mtk_model::StaticEntityData>,
}

#[cfg(feature = "serde")]
impl TryFrom<SectionStorageDef> for SectionStorage {
    type Error = String;

    fn try_from(def: SectionStorageDef) -> Result<Self, Self::Error> {
        let storage = SectionStorage {
            coord: def.coord,
            palette: def.palette,
            voxels: def.voxels,
            non_air_count: def.non_air_count,
            biomes: def.biomes,
            block_entities: def.block_entities,
            static_entities: def.static_entities,
        };
        storage.validate().map_err(|e| e.to_string())?;
        Ok(storage)
    }
}

#[cfg(feature = "serde")]
mod serde_voxels {
    use super::*;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S>(
        voxels: &Box<[u16; SECTION_VOLUME]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        voxels.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Box<[u16; SECTION_VOLUME]>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let vec = Vec::<u16>::deserialize(deserializer)?;
        if vec.len() != SECTION_VOLUME {
            return Err(serde::de::Error::invalid_length(
                vec.len(),
                &"a 4096-element array",
            ));
        }
        let boxed_slice = vec.into_boxed_slice();
        let boxed_array: Box<[u16; SECTION_VOLUME]> = match boxed_slice.try_into() {
            Ok(arr) => arr,
            Err(_) => {
                return Err(serde::de::Error::custom(
                    "failed to convert boxed slice to fixed array",
                ))
            }
        };
        Ok(boxed_array)
    }
}

impl SectionStorage {
    /// Validates internal integrity of section palette and voxel palette indices.
    pub fn validate(&self) -> Result<(), VoxelError> {
        if self.palette.is_empty() {
            return Err(VoxelError::MalformedSnapshot(
                "SectionStorage palette cannot be empty".to_string(),
            ));
        }
        if self.palette.len() > (u16::MAX as usize + 1) {
            return Err(VoxelError::MalformedSnapshot(format!(
                "SectionStorage palette length {} exceeds maximum representable size 65536",
                self.palette.len()
            )));
        }
        let pal_len = self.palette.len();
        for (idx, &pal_idx) in self.voxels.iter().enumerate() {
            if (pal_idx as usize) >= pal_len {
                return Err(VoxelError::MalformedSnapshot(format!(
                    "SectionStorage voxel at index {} has out-of-range palette index {} (palette size {})",
                    idx, pal_idx, pal_len
                )));
            }
        }
        Ok(())
    }

    /// Creates an empty section filled with `minecraft:air` at coordinate `coord`.
    pub fn new(coord: IVec3) -> Self {
        Self {
            coord,
            palette: vec!["minecraft:air".to_string()],
            voxels: Box::new([0u16; SECTION_VOLUME]),
            non_air_count: 0,
            biomes: None,
            block_entities: HashMap::new(),
            static_entities: Vec::new(),
        }
    }

    /// Resets the section to empty air.
    pub fn clear(&mut self) {
        self.palette.truncate(1);
        self.voxels.fill(0);
        self.non_air_count = 0;
        self.biomes = None;
        self.block_entities.clear();
        self.static_entities.clear();
    }

    /// Retrieves the optional block entity associated with a local voxel index (0..4095).
    #[inline]
    pub fn get_block_entity(&self, local_idx: u16) -> Option<&mtk_model::BlockEntityData> {
        self.block_entities.get(&local_idx)
    }

    /// Sets or removes a block entity at a local voxel index (0..4095).
    /// Automatically normalizes blockstate-derived properties (banner color, skull kind) if needed.
    #[inline]
    pub fn set_block_entity(&mut self, local_idx: u16, data: Option<mtk_model::BlockEntityData>) {
        if let Some(mut d) = data {
            let lx = ((local_idx >> 8) & 15) as usize;
            let ly = ((local_idx >> 4) & 15) as usize;
            let lz = (local_idx & 15) as usize;
            let state_str = self.get_local_state(lx, ly, lz);
            d.normalize_for_block_state(state_str);
            self.block_entities.insert(local_idx, d);
        } else {
            self.block_entities.remove(&local_idx);
        }
    }

    /// Creates a section pre-populated from a 4096-element blockstate slice.
    pub fn from_slice(coord: IVec3, states: &[&str]) -> Self {
        let mut section = Self::new(coord);
        let mut palette_map = HashMap::<String, u16>::new();
        palette_map.insert("minecraft:air".to_string(), 0);

        let count = states.len().min(SECTION_VOLUME);
        for (idx, state) in states.iter().take(count).enumerate() {
            let state_canon = extract_canonical_state_str(state);
            let pal_idx = if let Some(&id) = palette_map.get(state_canon) {
                id
            } else {
                let id = section.palette.len() as u16;
                section.palette.push(state_canon.to_string());
                palette_map.insert(state_canon.to_string(), id);
                id
            };

            section.voxels[idx] = pal_idx;
            if pal_idx != 0 {
                section.non_air_count += 1;
            }
        }
        section
    }

    /// Checks if this section is known to be entirely empty (all air and no static entities).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.non_air_count == 0 && self.static_entities.is_empty()
    }

    /// Returns the palette index at local section coordinate `(x, y, z)` in `0..16`.
    #[inline]
    pub fn get_local_idx(&self, x: usize, y: usize, z: usize) -> u16 {
        if x < SECTION_SIZE && y < SECTION_SIZE && z < SECTION_SIZE {
            self.voxels[block_index(x, y, z)]
        } else {
            0
        }
    }

    /// Returns the blockstate string at local section coordinate `(x, y, z)` in `0..16`.
    #[inline]
    pub fn get_local_state(&self, x: usize, y: usize, z: usize) -> &str {
        let pal_idx = self.get_local_idx(x, y, z) as usize;
        if pal_idx < self.palette.len() {
            &self.palette[pal_idx]
        } else {
            "minecraft:air"
        }
    }

    /// Sets the blockstate at local section coordinate `(x, y, z)` in `0..16`.
    /// Returns `true` if the voxel changed state.
    pub fn set_local(&mut self, x: usize, y: usize, z: usize, state: &str) -> bool {
        if x >= SECTION_SIZE || y >= SECTION_SIZE || z >= SECTION_SIZE {
            return false;
        }

        let state_canon = extract_canonical_state_str(state);
        let idx = block_index(x, y, z);
        let old_pal_idx = self.voxels[idx];
        let old_state = match self.palette.get(old_pal_idx as usize) {
            Some(s) => s.as_str(),
            None => return false,
        };

        if old_state == state_canon {
            return false;
        }

        // Find or insert in palette
        let new_pal_idx = if let Some(pos) = self.palette.iter().position(|s| s == state_canon) {
            pos as u16
        } else {
            if self.palette.len() > u16::MAX as usize {
                return false;
            }
            let id = self.palette.len() as u16;
            self.palette.push(state_canon.to_string());
            id
        };

        if old_pal_idx == 0 && new_pal_idx != 0 {
            self.non_air_count += 1;
        } else if old_pal_idx != 0 && new_pal_idx == 0 {
            self.non_air_count = self.non_air_count.saturating_sub(1);
        }

        self.voxels[idx] = new_pal_idx;
        if !self.block_entities.is_empty() {
            self.block_entities.remove(&(idx as u16));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::extract_canonical_state_str;

    #[test]
    fn test_extract_canonical_state() {
        assert_eq!(extract_canonical_state_str(""), "minecraft:air");
        assert_eq!(
            extract_canonical_state_str("minecraft:cave_air"),
            "minecraft:air"
        );
        assert_eq!(
            extract_canonical_state_str("minecraft:stone"),
            "minecraft:stone"
        );
        assert_eq!(
            extract_canonical_state_str("{\"state\":\"minecraft:dirt\"}"),
            "minecraft:dirt"
        );
    }
}
