//! # High-Throughput Sparse Voxel Storage for Scene Interchange
//!
//! Provides a compact column-oriented (Structure-of-Arrays) voxel representation
//! with orthogonal discrete palettes (BlockState, Biome, BlockEntity/HangingEntity).

mod columns;
mod compact;

pub use columns::SparseVoxelColumns;

use mtk_model::BlockEntityData;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::point_cloud::VoxelPointCloud;
use crate::types::{OriginAnchor, VoxelError, VoxelTransform};
use crate::world::VoxelStorage;

use compact::{
    compact_entity_palette, compact_palette, compute_bounds, intern_string,
    MAX_SPARSE_PALETTE_INDEX, MAX_SPARSE_PALETTE_LEN,
};

/// High-throughput sparse voxel container optimized for scene interchange (`.mtkscene`).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "SparseVoxelPayloadDef"))]
pub struct SparseVoxelPayload {
    pub bounds: [i32; 6],
    pub state_palette: Vec<String>,
    pub biome_palette: Vec<String>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub entity_palette: Vec<String>,
    pub columns: SparseVoxelColumns,
}

#[cfg(feature = "serde")]
#[derive(Deserialize)]
struct SparseVoxelPayloadDef {
    bounds: [i32; 6],
    state_palette: Vec<String>,
    biome_palette: Vec<String>,
    #[serde(default)]
    entity_palette: Vec<String>,
    columns: SparseVoxelColumns,
}

#[cfg(feature = "serde")]
impl TryFrom<SparseVoxelPayloadDef> for SparseVoxelPayload {
    type Error = String;

    fn try_from(def: SparseVoxelPayloadDef) -> Result<Self, Self::Error> {
        let payload = SparseVoxelPayload {
            bounds: def.bounds,
            state_palette: def.state_palette,
            biome_palette: def.biome_palette,
            entity_palette: def.entity_palette,
            columns: def.columns,
        };
        payload.validate().map_err(|e| e.to_string())?;
        Ok(payload)
    }
}

impl SparseVoxelPayload {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bounds: [0; 6],
            state_palette: Vec::with_capacity(16),
            biome_palette: Vec::with_capacity(4),
            entity_palette: Vec::new(),
            columns: SparseVoxelColumns {
                x: Vec::with_capacity(capacity),
                y: Vec::with_capacity(capacity),
                z: Vec::with_capacity(capacity),
                state_indices: Vec::with_capacity(capacity),
                biome_indices: Vec::with_capacity(capacity),
                entity_indices: Vec::with_capacity(capacity),
                light_levels: None,
            },
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.columns.x.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.columns.x.is_empty()
    }

    pub fn push(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        state: &str,
        biome: &str,
        entity: Option<&BlockEntityData>,
        light: Option<u8>,
    ) {
        let e_json = entity.map(|e| e.to_visual_json());
        self.push_with_entity_json(x, y, z, state, biome, e_json.as_deref(), light);
    }

    pub fn push_with_entity_json(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        state: &str,
        biome: &str,
        entity_json: Option<&str>,
        light: Option<u8>,
    ) {
        let s_idx = intern_string(&mut self.state_palette, state);
        let b_idx = intern_string(&mut self.biome_palette, biome);
        let e_idx = match entity_json {
            Some(json) => intern_string(&mut self.entity_palette, json) as i32,
            None => -1,
        };

        self.columns.x.push(x);
        self.columns.y.push(y);
        self.columns.z.push(z);
        self.columns.state_indices.push(s_idx as u32);
        self.columns.biome_indices.push(b_idx as u32);
        self.columns.entity_indices.push(e_idx);

        if let Some(lvl) = light {
            let l_vec = self
                .columns
                .light_levels
                .get_or_insert_with(|| vec![0; self.columns.x.len() - 1]);
            l_vec.push(lvl);
        } else if let Some(ref mut l_vec) = self.columns.light_levels {
            l_vec.push(0);
        }
    }

    pub fn entity_data_at(&self, index: usize) -> Option<BlockEntityData> {
        let &e_idx = self.columns.entity_indices.get(index)?;
        if e_idx >= 0 {
            let json = self.entity_palette.get(e_idx as usize)?;
            BlockEntityData::from_visual_json(json)
        } else {
            None
        }
    }

    pub fn validate(&self) -> Result<(), VoxelError> {
        self.columns.validate()?;

        if self.state_palette.len() > MAX_SPARSE_PALETTE_LEN {
            return Err(VoxelError::InvalidPointCloud(format!(
                "State palette length {} exceeds maximum representable size {}",
                self.state_palette.len(),
                MAX_SPARSE_PALETTE_LEN
            )));
        }
        if self.biome_palette.len() > MAX_SPARSE_PALETTE_LEN {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Biome palette length {} exceeds maximum representable size {}",
                self.biome_palette.len(),
                MAX_SPARSE_PALETTE_LEN
            )));
        }

        let n = self.len();
        if n > 0 {
            if self.state_palette.is_empty() {
                return Err(VoxelError::InvalidPointCloud(
                    "SparseVoxelPayload contains voxels but state_palette is empty".to_string(),
                ));
            }
            if self.biome_palette.is_empty() {
                return Err(VoxelError::InvalidPointCloud(
                    "SparseVoxelPayload contains voxels but biome_palette is empty".to_string(),
                ));
            }
        }

        let s_len = self.state_palette.len();
        for (i, &s_idx) in self.columns.state_indices.iter().enumerate() {
            if s_idx > MAX_SPARSE_PALETTE_INDEX || (s_idx as usize) >= s_len {
                return Err(VoxelError::InvalidPointCloud(format!(
                    "SparseVoxelPayload state index {} at voxel {} out of range (state_palette len {})",
                    s_idx, i, s_len
                )));
            }
        }

        let b_len = self.biome_palette.len();
        for (i, &b_idx) in self.columns.biome_indices.iter().enumerate() {
            if b_idx > MAX_SPARSE_PALETTE_INDEX || (b_idx as usize) >= b_len {
                return Err(VoxelError::InvalidPointCloud(format!(
                    "SparseVoxelPayload biome index {} at voxel {} out of range (biome_palette len {})",
                    b_idx, i, b_len
                )));
            }
        }

        let e_len = self.entity_palette.len();
        for (i, &e_idx) in self.columns.entity_indices.iter().enumerate() {
            if e_idx < -1 || (e_idx >= 0 && (e_idx as usize) >= e_len) {
                return Err(VoxelError::InvalidPointCloud(format!(
                    "SparseVoxelPayload entity index {} at voxel {} out of range (entity_palette len {})",
                    e_idx, i, e_len
                )));
            }
        }

        Ok(())
    }

    pub fn from_point_cloud(cloud: &VoxelPointCloud) -> Result<Self, VoxelError> {
        let count = cloud.len();

        if cloud.state_palette.len() > MAX_SPARSE_PALETTE_LEN {
            return Err(VoxelError::InvalidPointCloud(format!(
                "State palette length {} exceeds maximum representable size {}",
                cloud.state_palette.len(),
                MAX_SPARSE_PALETTE_LEN
            )));
        }
        if cloud.biome_palette.len() > MAX_SPARSE_PALETTE_LEN {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Biome palette length {} exceeds maximum representable size {}",
                cloud.biome_palette.len(),
                MAX_SPARSE_PALETTE_LEN
            )));
        }

        if cloud.block_x.len() != count
            || cloud.block_y.len() != count
            || cloud.block_z.len() != count
            || cloud.state_indices.len() != count
            || cloud.biome_indices.len() != count
        {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged VoxelPointCloud: lengths x={}, y={}, z={}, state={}, biome={}",
                cloud.block_x.len(),
                cloud.block_y.len(),
                cloud.block_z.len(),
                cloud.state_indices.len(),
                cloud.biome_indices.len()
            )));
        }

        let (state_palette, state_indices) =
            compact_palette("state", &cloud.state_palette, &cloud.state_indices)?;
        let (biome_palette, biome_indices) =
            compact_palette("biome", &cloud.biome_palette, &cloud.biome_indices)?;

        let (entity_palette, entity_indices) = if cloud.entity_indices.len() == count {
            compact_entity_palette(&cloud.entity_palette, &cloud.entity_indices)?
        } else if cloud.entity_indices.is_empty() {
            (Vec::new(), vec![-1; count])
        } else {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged entity indices length {} != point count {}",
                cloud.entity_indices.len(),
                count
            )));
        };

        let light_levels = if cloud.light_levels.len() == count {
            Some(cloud.light_levels.clone())
        } else if cloud.light_levels.is_empty() {
            None
        } else {
            return Err(VoxelError::InvalidPointCloud(format!(
                "Ragged light levels length {} != point count {}",
                cloud.light_levels.len(),
                count
            )));
        };

        let bounds = cloud
            .bounds
            .unwrap_or_else(|| compute_bounds(&cloud.block_x, &cloud.block_y, &cloud.block_z));

        let payload = Self {
            bounds,
            state_palette,
            biome_palette,
            entity_palette,
            columns: SparseVoxelColumns {
                x: cloud.block_x.clone(),
                y: cloud.block_y.clone(),
                z: cloud.block_z.clone(),
                state_indices,
                biome_indices,
                entity_indices,
                light_levels,
            },
        };

        payload.validate()?;
        Ok(payload)
    }

    pub fn to_point_cloud(&self, transform: Option<&VoxelTransform>) -> VoxelPointCloud {
        let count = self
            .columns
            .x
            .len()
            .min(self.columns.y.len())
            .min(self.columns.z.len());
        let state_indices: Vec<i32> = self
            .columns
            .state_indices
            .iter()
            .take(count)
            .map(|&idx| idx as i32)
            .collect();

        let biome_indices: Vec<i32> = self
            .columns
            .biome_indices
            .iter()
            .take(count)
            .map(|&idx| idx as i32)
            .collect();

        let entity_indices = if self.columns.entity_indices.len() >= count {
            self.columns.entity_indices[..count].to_vec()
        } else {
            vec![-1; count]
        };

        let light_levels = if let Some(ref l) = self.columns.light_levels {
            if l.len() >= count {
                l[..count].to_vec()
            } else {
                vec![0; count]
            }
        } else {
            vec![0; count]
        };

        let mut positions = Vec::with_capacity(count * 3);
        let mut eff_config = transform.copied().unwrap_or_default();
        let (bx, by, bz, sx, sy, sz) = (
            self.bounds[0],
            self.bounds[1],
            self.bounds[2],
            self.bounds[3],
            self.bounds[4],
            self.bounds[5],
        );
        let has_bounds = sx > 0 && sy > 0 && sz > 0;
        if matches!(eff_config.origin_anchor, OriginAnchor::BoundsBottomCenter)
            && eff_config.selection_bounds.is_none()
        {
            if has_bounds {
                eff_config.selection_bounds = Some(([bx, by, bz], [sx, sy, sz]));
            } else if !self.columns.x.is_empty() {
                let computed = compute_bounds(&self.columns.x, &self.columns.y, &self.columns.z);
                if computed[3] > 0 && computed[4] > 0 && computed[5] > 0 {
                    eff_config.selection_bounds = Some((
                        [computed[0], computed[1], computed[2]],
                        [computed[3], computed[4], computed[5]],
                    ));
                }
            }
        }

        let static_entity_centers: Vec<Option<[f32; 3]>> = self
            .entity_palette
            .iter()
            .map(|json| {
                mtk_model::StaticEntityData::from_visual_json(json).map(|se| se.visual_center())
            })
            .collect();

        for i in 0..count {
            let e_idx = entity_indices[i];
            let center = if e_idx >= 0 {
                if let Some(Some(pos)) = static_entity_centers.get(e_idx as usize) {
                    glam::Vec3::from(*pos)
                } else {
                    glam::Vec3::new(
                        self.columns.x[i] as f32 + 0.5,
                        self.columns.y[i] as f32 + 0.5,
                        self.columns.z[i] as f32 + 0.5,
                    )
                }
            } else {
                glam::Vec3::new(
                    self.columns.x[i] as f32 + 0.5,
                    self.columns.y[i] as f32 + 0.5,
                    self.columns.z[i] as f32 + 0.5,
                )
            };
            let transformed = eff_config.transform_position(center);
            positions.push(transformed.x);
            positions.push(transformed.y);
            positions.push(transformed.z);
        }

        let effective_bounds = if has_bounds {
            self.bounds
        } else if !self.columns.x.is_empty() {
            compute_bounds(&self.columns.x, &self.columns.y, &self.columns.z)
        } else {
            self.bounds
        };

        VoxelPointCloud {
            positions,
            block_x: self.columns.x[..count].to_vec(),
            block_y: self.columns.y[..count].to_vec(),
            block_z: self.columns.z[..count].to_vec(),
            state_palette: self.state_palette.clone(),
            state_indices,
            biome_palette: self.biome_palette.clone(),
            biome_indices,
            entity_palette: self.entity_palette.clone(),
            entity_indices,
            light_levels,
            bounds: Some(effective_bounds),
        }
    }

    pub fn from_storage(
        storage: &VoxelStorage,
        config: &VoxelTransform,
    ) -> Result<Self, VoxelError> {
        let cloud = VoxelPointCloud::extract_from_storage(storage, config);
        Self::from_point_cloud(&cloud)
    }

    pub fn reconstruct_storage(&self) -> VoxelStorage {
        let cloud = self.to_point_cloud(None);
        cloud.reconstruct_storage()
    }

    #[cfg(feature = "serde")]
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    #[cfg(feature = "serde")]
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

impl TryFrom<&VoxelPointCloud> for SparseVoxelPayload {
    type Error = VoxelError;

    #[inline]
    fn try_from(cloud: &VoxelPointCloud) -> Result<Self, Self::Error> {
        Self::from_point_cloud(cloud)
    }
}
