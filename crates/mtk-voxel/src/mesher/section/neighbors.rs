use glam::IVec3;
use mtk_core::Direction;
use mtk_resource::ResourceLocation;

use crate::mesher::ao::{calculate_face_ao, calculate_face_ao_float};
use crate::mesher::palette_entry::{select_variant_faces, ResolvedPaletteEntry};
use crate::mesher::shading::PaletteMeshingData;
use crate::storage::PaddedVoxelArray;

/// Read-only view of a single voxel `(px, py, pz)` and its 18×18×18 padded neighborhood.
pub(super) struct PaddedNeighborView<'a> {
    pub padded: &'a PaddedVoxelArray,
    pub palette_entries: &'a [std::sync::Arc<ResolvedPaletteEntry>],
    pub block_pos: IVec3,
    pub px: usize,
    pub py: usize,
    pub pz: usize,
}

impl<'a> PaddedNeighborView<'a> {
    #[inline]
    pub fn is_solid_opaque(&self, sx: usize, sy: usize, sz: usize) -> bool {
        let idx = self.padded.get_padded_idx(sx, sy, sz) as usize;
        if idx < self.palette_entries.len() {
            let meta = &self.palette_entries[idx].meta;
            meta.is_full_cube && meta.is_opaque && !meta.is_air && !meta.is_fluid
        } else {
            false
        }
    }

    pub fn neighbor_state(&self, target_pos: IVec3) -> Option<&'a str> {
        let rel_x = target_pos.x - self.block_pos.x + self.px as i32;
        let rel_y = target_pos.y - self.block_pos.y + self.py as i32;
        let rel_z = target_pos.z - self.block_pos.z + self.pz as i32;
        if (0..18).contains(&rel_x) && (0..18).contains(&rel_y) && (0..18).contains(&rel_z) {
            Some(
                self.padded
                    .get_padded_state(rel_x as usize, rel_y as usize, rel_z as usize),
            )
        } else {
            None
        }
    }

    pub fn neighbor_tile(
        &self,
        target_pos: IVec3,
        face_dir: Direction,
    ) -> Option<ResourceLocation> {
        let rel_x = target_pos.x - self.block_pos.x + self.px as i32;
        let rel_y = target_pos.y - self.block_pos.y + self.py as i32;
        let rel_z = target_pos.z - self.block_pos.z + self.pz as i32;
        if !(0..18).contains(&rel_x) || !(0..18).contains(&rel_y) || !(0..18).contains(&rel_z) {
            return None;
        }
        let n_pid = self.padded.padded_voxels
            [(rel_x as usize) * 324 + (rel_y as usize) * 18 + (rel_z as usize)]
            as usize;
        let n_entry = self.palette_entries.get(n_pid)?;
        let d_idx = face_dir.to_index();
        let tex_key: &str = match &*n_entry.meshing_data {
            PaletteMeshingData::Model {
                culled_faces,
                unculled_faces,
                ..
            } => culled_faces[d_idx]
                .first()
                .or_else(|| unculled_faces.iter().find(|f| f.face.direction == face_dir))
                .map(|f| f.face.texture.as_str())?,
            PaletteMeshingData::VariantModel {
                variants,
                weights,
                total_weight,
            } => {
                let (culled_faces, unculled_faces, _) =
                    select_variant_faces(variants, weights, *total_weight, target_pos);
                culled_faces[d_idx]
                    .first()
                    .or_else(|| unculled_faces.iter().find(|f| f.face.direction == face_dir))
                    .map(|f| f.face.texture.as_str())?
            }
            PaletteMeshingData::UnitCube { faces, .. } => faces[d_idx].source_texture_key.as_str(),
            PaletteMeshingData::Empty => return None,
        };
        ResourceLocation::parse(tex_key).ok()
    }

    pub fn neighbor_solid(&self, target_pos: IVec3) -> (bool, bool) {
        let rel_x = target_pos.x - self.block_pos.x + self.px as i32;
        let rel_y = target_pos.y - self.block_pos.y + self.py as i32;
        let rel_z = target_pos.z - self.block_pos.z + self.pz as i32;
        if !(0..18).contains(&rel_x) || !(0..18).contains(&rel_y) || !(0..18).contains(&rel_z) {
            return (false, false);
        }
        let n_pid = self.padded.padded_voxels
            [(rel_x as usize) * 324 + (rel_y as usize) * 18 + (rel_z as usize)]
            as usize;
        if let Some(n_entry) = self.palette_entries.get(n_pid) {
            let m = &n_entry.meta;
            let is_full = m.is_full_cube && !m.is_air && !m.is_fluid;
            let is_solid = is_full && m.is_opaque;
            (is_full, is_solid)
        } else {
            (false, false)
        }
    }

    pub fn compute_face_ao(&self, dir: Direction, face_cubic: bool, enabled: bool) -> [f32; 4] {
        if !enabled {
            return [1.0, 1.0, 1.0, 1.0];
        }
        calculate_face_ao_float(dir, face_cubic, |dx, dy, dz| {
            let sx = self.px as i32 + dx;
            let sy = self.py as i32 + dy;
            let sz = self.pz as i32 + dz;
            if (0..18).contains(&sx) && (0..18).contains(&sy) && (0..18).contains(&sz) {
                self.is_solid_opaque(sx as usize, sy as usize, sz as usize)
            } else {
                false
            }
        })
    }

    pub fn compute_unit_cube_ao(&self, dir: Direction, enabled: bool) -> [f32; 4] {
        if !enabled {
            return [1.0, 1.0, 1.0, 1.0];
        }
        calculate_face_ao(dir, |dx, dy, dz| {
            let sx = (self.px as i32 + dx) as usize;
            let sy = (self.py as i32 + dy) as usize;
            let sz = (self.pz as i32 + dz) as usize;
            if sx < 18 && sy < 18 && sz < 18 {
                self.is_solid_opaque(sx, sy, sz)
            } else {
                false
            }
        })
    }
}
