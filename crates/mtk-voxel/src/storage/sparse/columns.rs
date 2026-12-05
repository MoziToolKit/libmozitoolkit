#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::types::VoxelError;

/// Columnar arrays of sparse voxel coordinates and palette indices.
///
/// The contiguous memory layout provides optimal compression ratio under Zstd.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "SparseVoxelColumnsDef"))]
pub struct SparseVoxelColumns {
    pub x: Vec<i32>,
    pub y: Vec<i32>,
    pub z: Vec<i32>,
    pub state_indices: Vec<u32>,
    pub biome_indices: Vec<u32>,
    pub entity_indices: Vec<i32>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub light_levels: Option<Vec<u8>>,
}

#[cfg(feature = "serde")]
#[derive(Deserialize)]
struct SparseVoxelColumnsDef {
    x: Vec<i32>,
    y: Vec<i32>,
    z: Vec<i32>,
    state_indices: Vec<u32>,
    biome_indices: Vec<u32>,
    entity_indices: Vec<i32>,
    #[serde(default)]
    light_levels: Option<Vec<u8>>,
}

#[cfg(feature = "serde")]
impl TryFrom<SparseVoxelColumnsDef> for SparseVoxelColumns {
    type Error = String;

    fn try_from(def: SparseVoxelColumnsDef) -> Result<Self, Self::Error> {
        let cols = SparseVoxelColumns {
            x: def.x,
            y: def.y,
            z: def.z,
            state_indices: def.state_indices,
            biome_indices: def.biome_indices,
            entity_indices: def.entity_indices,
            light_levels: def.light_levels,
        };
        cols.validate().map_err(|e| e.to_string())?;
        Ok(cols)
    }
}

impl SparseVoxelColumns {
    /// Validates column length equality and internal invariants.
    pub fn validate(&self) -> Result<(), VoxelError> {
        let n = self.x.len();
        if self.y.len() != n {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged SparseVoxelColumns: y.len() ({}) != x.len() ({})",
                self.y.len(),
                n
            )));
        }
        if self.z.len() != n {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged SparseVoxelColumns: z.len() ({}) != x.len() ({})",
                self.z.len(),
                n
            )));
        }
        if self.state_indices.len() != n {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged SparseVoxelColumns: state_indices.len() ({}) != x.len() ({})",
                self.state_indices.len(),
                n
            )));
        }
        if self.biome_indices.len() != n {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged SparseVoxelColumns: biome_indices.len() ({}) != x.len() ({})",
                self.biome_indices.len(),
                n
            )));
        }
        if self.entity_indices.len() != n {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged SparseVoxelColumns: entity_indices.len() ({}) != x.len() ({})",
                self.entity_indices.len(),
                n
            )));
        }
        if let Some(ref l) = self.light_levels {
            if l.len() != n {
                return Err(VoxelError::InvalidPointCloud(format!(
                    "Ragged SparseVoxelColumns: light_levels.len() ({}) != x.len() ({})",
                    l.len(),
                    n
                )));
            }
        }
        Ok(())
    }
}
