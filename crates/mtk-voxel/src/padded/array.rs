use std::collections::HashMap;

use glam::IVec3;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use mtk_voxel_storage::VoxelError;

use super::{padded_index, PADDED_VOLUME};

/// 18x18x18 Padded Voxel Array for zero-branching face culling and neighbor inspection.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "PaddedVoxelArrayDef"))]
pub struct PaddedVoxelArray {
    /// Section coordinate in chunk grid.
    pub coord: IVec3,
    /// Unified palette for this section and its padded apron.
    pub palette: Vec<String>,
    /// 18x18x18 padded array indexed by `px * 324 + py * 18 + pz`.
    pub padded_voxels: Vec<u16>,
    /// Whether the core section contains only air and no static entities.
    pub is_empty: bool,
    /// Precomputed smoothed biome columns (lx * 16 + lz in 0..256), if available.
    #[cfg_attr(feature = "serde", serde(default))]
    pub biome_data: Option<Vec<crate::biome::SmoothedBiomeColumn>>,
    /// Compact `(palette, indices)` of center biome names per column (`lx * 16 + lz` in `0..256`)
    /// for CTM `biomes=` rule matching.
    #[cfg_attr(feature = "serde", serde(default))]
    pub biome_column_names: Option<(Vec<String>, Vec<u16>)>,
    /// RFC v3.2: Sparse block entities from the core 16x16x16 section.
    #[cfg_attr(feature = "serde", serde(default))]
    pub block_entities: HashMap<u16, mtk_model::BlockEntityData>,
    /// Static entities (paintings, item frames) anchored in the core 16x16x16 section.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub static_entities: Vec<mtk_model::StaticEntityData>,
}

#[cfg(feature = "serde")]
#[derive(Deserialize)]
struct PaddedVoxelArrayDef {
    coord: IVec3,
    palette: Vec<String>,
    padded_voxels: Vec<u16>,
    is_empty: bool,
    #[serde(default)]
    biome_data: Option<Vec<crate::biome::SmoothedBiomeColumn>>,
    #[serde(default)]
    biome_column_names: Option<(Vec<String>, Vec<u16>)>,
    #[serde(default)]
    block_entities: HashMap<u16, mtk_model::BlockEntityData>,
    #[serde(default)]
    static_entities: Vec<mtk_model::StaticEntityData>,
}

#[cfg(feature = "serde")]
impl TryFrom<PaddedVoxelArrayDef> for PaddedVoxelArray {
    type Error = String;

    fn try_from(def: PaddedVoxelArrayDef) -> Result<Self, Self::Error> {
        let arr = PaddedVoxelArray {
            coord: def.coord,
            palette: def.palette,
            padded_voxels: def.padded_voxels,
            is_empty: def.is_empty,
            biome_data: def.biome_data,
            biome_column_names: def.biome_column_names,
            block_entities: def.block_entities,
            static_entities: def.static_entities,
        };
        arr.validate().map_err(|e| e.to_string())?;
        Ok(arr)
    }
}

impl PaddedVoxelArray {
    /// Returns the center biome identifier at local block `(lx, ly, lz)` (`0..16`), supporting
    /// both 2D (256-entry) and 3D (1024-entry, 4x4x4 quart) biome arrays.
    #[inline]
    pub fn biome_name_at(&self, lx: usize, ly: usize, lz: usize) -> Option<&str> {
        let (palette, indices) = self.biome_column_names.as_ref()?;
        let flat_idx = if indices.len() == 1024 {
            (ly >> 2) * 256 + lx * 16 + lz
        } else {
            lx * 16 + lz
        };
        let &idx = indices.get(flat_idx)?;
        palette.get(idx as usize).map(String::as_str)
    }

    /// Validates internal integrity of padded array palette and voxel indices.
    pub fn validate(&self) -> Result<(), VoxelError> {
        if self.palette.is_empty() {
            return Err(VoxelError::MalformedSnapshot(
                "PaddedVoxelArray palette cannot be empty".to_string(),
            ));
        }
        if self.palette.len() > (u16::MAX as usize + 1) {
            return Err(VoxelError::MalformedSnapshot(format!(
                "PaddedVoxelArray palette length {} exceeds maximum representable size 65536",
                self.palette.len()
            )));
        }
        if self.padded_voxels.len() != PADDED_VOLUME {
            return Err(VoxelError::MalformedSnapshot(format!(
                "PaddedVoxelArray padded_voxels.len() ({}) != PADDED_VOLUME ({})",
                self.padded_voxels.len(),
                PADDED_VOLUME
            )));
        }
        let pal_len = self.palette.len();
        for (idx, &pal_idx) in self.padded_voxels.iter().enumerate() {
            if (pal_idx as usize) >= pal_len {
                return Err(VoxelError::MalformedSnapshot(format!(
                    "PaddedVoxelArray voxel at index {} has out-of-range palette index {} (palette size {})",
                    idx, pal_idx, pal_len
                )));
            }
        }
        Ok(())
    }

    /// Returns the blockstate string at padded coordinate `px, py, pz` in `0..18`.
    #[inline(always)]
    pub fn get_padded_state(&self, px: usize, py: usize, pz: usize) -> &str {
        let pad_idx = padded_index(px, py, pz);
        if pad_idx >= self.padded_voxels.len() {
            return "minecraft:air";
        }
        let pal_idx = self.padded_voxels[pad_idx] as usize;
        if pal_idx < self.palette.len() {
            &self.palette[pal_idx]
        } else {
            "minecraft:air"
        }
    }

    /// Returns the palette index at padded coordinate `px, py, pz` in `0..18`.
    #[inline(always)]
    pub fn get_padded_idx(&self, px: usize, py: usize, pz: usize) -> u16 {
        let pad_idx = padded_index(px, py, pz);
        if pad_idx < self.padded_voxels.len() {
            self.padded_voxels[pad_idx]
        } else {
            0
        }
    }
}
