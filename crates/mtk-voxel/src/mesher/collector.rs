//! # Face Attributes Collector
//!
//! High-throughput collector for canonical per-face attributes needed for Atlas
//! materials, UV tiling transforms, and dynamic Biome Tinting.

use std::collections::HashMap;

use glam::IVec3;
use mtk_core::attribute_constants::*;
use mtk_core::MeshData;
use mtk_core::{AttributeData, AttributeDomain, MeshAttribute};

#[derive(Debug, Clone, Default)]
pub(crate) struct FaceAttributesCollector {
    pub source_texture_palette: Vec<String>,
    pub source_texture_indices: Vec<i32>,
    pub atlas_chunk_ids: Vec<i32>,
    pub uv_transforms: Vec<[f32; 4]>,
    pub uv_rotations: Vec<f32>,
    pub biome_tint_data: Vec<[f32; 4]>,
    pub biome_tint_colors: Vec<[f32; 4]>,
    pub block_xs: Vec<i32>,
    pub block_ys: Vec<i32>,
    pub block_zs: Vec<i32>,
    pub anim_timings: Vec<[f32; 3]>,
    pub anim_frame_sizes: Vec<[f32; 3]>,
    pub ao_values: Vec<f32>,
    pub last_texture_idx: Option<i32>,
    source_texture_map: HashMap<String, i32>,
}

impl FaceAttributesCollector {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            source_texture_palette: Vec::with_capacity(16),
            source_texture_indices: Vec::with_capacity(capacity),
            atlas_chunk_ids: Vec::with_capacity(capacity),
            uv_transforms: Vec::with_capacity(capacity),
            uv_rotations: Vec::with_capacity(capacity),
            biome_tint_data: Vec::with_capacity(capacity),
            biome_tint_colors: Vec::with_capacity(capacity * 4),
            block_xs: Vec::with_capacity(capacity),
            block_ys: Vec::with_capacity(capacity),
            block_zs: Vec::with_capacity(capacity),
            anim_timings: Vec::with_capacity(capacity),
            anim_frame_sizes: Vec::with_capacity(capacity),
            ao_values: Vec::with_capacity(capacity * 4),
            last_texture_idx: None,
            source_texture_map: HashMap::with_capacity(16),
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn push_face(
        &mut self,
        source_texture_key: &str,
        atlas_chunk_id: i32,
        uv_transform: [f32; 4],
        uv_rotation: f32,
        tint_data: [f32; 4],
        corner_tint_colors: [[f32; 4]; 4],
        block_pos: IVec3,
        anim_timing: [f32; 3],
        anim_frame_size: [f32; 3],
    ) {
        self.push_face_with_corners(
            source_texture_key,
            atlas_chunk_id,
            uv_transform,
            uv_rotation,
            tint_data,
            &corner_tint_colors,
            block_pos,
            anim_timing,
            anim_frame_size,
        );
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn push_tri_face(
        &mut self,
        source_texture_key: &str,
        atlas_chunk_id: i32,
        uv_transform: [f32; 4],
        uv_rotation: f32,
        tint_data: [f32; 4],
        corner_tint_colors: [[f32; 4]; 3],
        block_pos: IVec3,
        anim_timing: [f32; 3],
        anim_frame_size: [f32; 3],
    ) {
        self.push_face_with_corners(
            source_texture_key,
            atlas_chunk_id,
            uv_transform,
            uv_rotation,
            tint_data,
            &corner_tint_colors,
            block_pos,
            anim_timing,
            anim_frame_size,
        );
    }

    #[inline]
    pub(crate) fn intern_texture(&mut self, source_texture_key: &str) -> i32 {
        let idx = if let Some(&existing) = self.source_texture_map.get(source_texture_key) {
            existing
        } else {
            let next = self.source_texture_palette.len() as i32;
            let key_owned = source_texture_key.to_string();
            self.source_texture_palette.push(key_owned.clone());
            self.source_texture_map.insert(key_owned, next);
            next
        };
        self.last_texture_idx = Some(idx);
        idx
    }

    #[inline]
    pub(crate) fn push_face_interned(
        &mut self,
        texture_idx: i32,
        atlas_chunk_id: i32,
        uv_transform: [f32; 4],
        uv_rotation: f32,
        tint_data: [f32; 4],
        corner_tint_colors: [[f32; 4]; 4],
        block_pos: IVec3,
        anim_timing: [f32; 3],
        anim_frame_size: [f32; 3],
    ) {
        self.last_texture_idx = Some(texture_idx);
        self.source_texture_indices.push(texture_idx);
        self.atlas_chunk_ids.push(atlas_chunk_id);
        self.uv_transforms.push(uv_transform);
        self.uv_rotations.push(uv_rotation);
        self.biome_tint_data.push(tint_data);
        self.biome_tint_colors
            .extend_from_slice(&corner_tint_colors);
        self.block_xs.push(block_pos.x);
        self.block_ys.push(block_pos.y);
        self.block_zs.push(block_pos.z);
        self.anim_timings.push(anim_timing);
        self.anim_frame_sizes.push(anim_frame_size);
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn push_face_with_corners(
        &mut self,
        source_texture_key: &str,
        atlas_chunk_id: i32,
        uv_transform: [f32; 4],
        uv_rotation: f32,
        tint_data: [f32; 4],
        corner_tint_colors: &[[f32; 4]],
        block_pos: IVec3,
        anim_timing: [f32; 3],
        anim_frame_size: [f32; 3],
    ) {
        let pal_idx = if let Some(last_idx) = self.last_texture_idx {
            if self
                .source_texture_palette
                .get(last_idx as usize)
                .map(String::as_str)
                == Some(source_texture_key)
            {
                last_idx
            } else {
                self.intern_texture(source_texture_key)
            }
        } else {
            self.intern_texture(source_texture_key)
        };
        self.source_texture_indices.push(pal_idx);
        self.atlas_chunk_ids.push(atlas_chunk_id);
        self.uv_transforms.push(uv_transform);
        self.uv_rotations.push(uv_rotation);
        self.biome_tint_data.push(tint_data);
        self.biome_tint_colors.extend_from_slice(corner_tint_colors);
        self.block_xs.push(block_pos.x);
        self.block_ys.push(block_pos.y);
        self.block_zs.push(block_pos.z);
        self.anim_timings.push(anim_timing);
        self.anim_frame_sizes.push(anim_frame_size);
    }

    pub fn attach_to_mesh(self, mesh: &mut MeshData) {
        if self.source_texture_indices.is_empty() {
            return;
        }

        // Provenance is emitted strictly as `palette + indices` (Golden Rule 8).
        // The legacy per-face `ATTR_SOURCE_TEXTURE_KEY` string layer is listed in
        // `mtk_core::RETIRED_MESH_ATTRIBUTES` and must never be written
        // again: it cost one heap-allocated String per face and every host had to
        // purge it right after ingestion.
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_SOURCE_TEXTURE_IDX,
            AttributeDomain::Face,
            AttributeData::Int32(self.source_texture_indices),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_SOURCE_TEXTURE_PALETTE,
            AttributeDomain::Mesh,
            AttributeData::String(self.source_texture_palette),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_ATLAS_CHUNK_ID,
            AttributeDomain::Face,
            AttributeData::Int32(self.atlas_chunk_ids),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_UV_TRANSFORM,
            AttributeDomain::Face,
            AttributeData::Float4(self.uv_transforms),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_UV_ROTATION,
            AttributeDomain::Face,
            AttributeData::Float(self.uv_rotations),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_BIOME_TINT_DATA,
            AttributeDomain::Face,
            AttributeData::Float4(self.biome_tint_data),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_BIOME_TINT_COLOR,
            AttributeDomain::Corner,
            AttributeData::Float4(self.biome_tint_colors),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_BLOCK_X,
            AttributeDomain::Face,
            AttributeData::Int32(self.block_xs),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_BLOCK_Y,
            AttributeDomain::Face,
            AttributeData::Int32(self.block_ys),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_BLOCK_Z,
            AttributeDomain::Face,
            AttributeData::Int32(self.block_zs),
        ));
        // Keep the attribute set homogeneous across every Section. Static
        // sections carry default timing values; the merged world mesh prunes
        // these attributes once if nothing in the world is animated.
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_ANIM_TIMING,
            AttributeDomain::Face,
            AttributeData::Float3(self.anim_timings),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_ANIM_FRAME_SIZE,
            AttributeDomain::Face,
            AttributeData::Float3(self.anim_frame_sizes),
        ));
        if !self.ao_values.is_empty() {
            mesh.add_custom_attribute(MeshAttribute::new(
                ATTR_AO,
                AttributeDomain::Corner,
                AttributeData::Float(self.ao_values),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtk_core::attribute_constants::{
        ATTR_ANIM_FRAME_SIZE, ATTR_ANIM_TIMING, ATTR_BLOCK_X, ATTR_BLOCK_Y, ATTR_BLOCK_Z,
    };

    fn collector_with(anim_timing: [f32; 3]) -> FaceAttributesCollector {
        let mut collector = FaceAttributesCollector::with_capacity(1);
        collector.push_face(
            "minecraft:block/stone",
            0,
            [1.0, 1.0, 0.0, 0.0],
            0.0,
            [1.0, 0.0, 0.0, 0.0],
            [[1.0, 1.0, 1.0, 1.0]; 4],
            glam::IVec3::new(1, 2, 3),
            anim_timing,
            [16.0, 16.0, 0.0],
        );
        collector
    }

    #[test]
    fn static_faces_keep_animation_attributes_for_merge() {
        let mut mesh = MeshData::new();
        collector_with([1.0, 1.0, 0.0]).attach_to_mesh(&mut mesh);

        assert_eq!(
            mesh.get_custom_attribute(ATTR_ANIM_TIMING)
                .expect("static section must carry default timing")
                .len(),
            1
        );
        assert!(mesh.get_custom_attribute(ATTR_ANIM_FRAME_SIZE).is_some());
        assert!(mesh.get_custom_attribute(ATTR_BLOCK_X).is_some());
        assert!(mesh.get_custom_attribute(ATTR_BLOCK_Y).is_some());
        assert!(mesh.get_custom_attribute(ATTR_BLOCK_Z).is_some());
    }

    #[test]
    fn static_faces_keep_animation_attributes() {
        let mut mesh = MeshData::new();
        collector_with([4.0, 2.0, 1.0]).attach_to_mesh(&mut mesh);

        assert!(mesh.get_custom_attribute(ATTR_ANIM_TIMING).is_some());
        assert!(mesh.get_custom_attribute(ATTR_ANIM_FRAME_SIZE).is_some());
    }

    #[test]
    fn texture_palette_deduplicates_with_fast_and_map_paths() {
        let mut collector = FaceAttributesCollector::with_capacity(4);
        for key in [
            "minecraft:block/stone",
            "minecraft:block/stone",
            "minecraft:block/dirt",
            "minecraft:block/stone",
        ] {
            collector.push_face(
                key,
                0,
                [1.0, 1.0, 0.0, 0.0],
                0.0,
                [1.0, 0.0, 0.0, 0.0],
                [[1.0, 1.0, 1.0, 1.0]; 4],
                glam::IVec3::ZERO,
                [1.0, 1.0, 0.0],
                [16.0, 16.0, 0.0],
            );
        }

        let mut mesh = MeshData::new();
        collector.attach_to_mesh(&mut mesh);

        let palette = mesh
            .get_custom_attribute(ATTR_SOURCE_TEXTURE_PALETTE)
            .expect("palette attr");
        assert_eq!(
            palette.data,
            AttributeData::String(vec![
                "minecraft:block/stone".to_string(),
                "minecraft:block/dirt".to_string(),
            ])
        );
        let idx = mesh
            .get_custom_attribute(ATTR_SOURCE_TEXTURE_IDX)
            .expect("idx attr");
        assert_eq!(idx.data, AttributeData::Int32(vec![0, 0, 1, 0]));
    }
}
