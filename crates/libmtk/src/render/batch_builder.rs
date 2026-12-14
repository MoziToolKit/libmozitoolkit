use std::collections::HashMap;

use mtk_core::constants::atlas::DEFAULT_DYNAMIC_MAPS_CHUNK_ID;
use mtk_core::quantize_normal;
use mtk_texture::{dynamic_chunk_texture_id, AtlasChunkMeta};

use super::{RenderBatch, RenderLayer};
use mtk_package::chunks;

#[inline]
fn norm_f32_bits(v: f32) -> u32 {
    if v == 0.0 {
        0
    } else {
        v.to_bits()
    }
}

#[derive(Hash, PartialEq, Eq)]
struct GpuVertexKey {
    pos: [i32; 3],
    norm: [i32; 3],
    uv: [u32; 2],
    color: [u32; 4],
    tint_weight: [u32; 2],
    uv_transform: [u32; 4],
    anim_timing: Option<[u32; 3]>,
    anim_frame_size: Option<[u32; 3]>,
}

impl GpuVertexKey {
    #[allow(clippy::too_many_arguments)]
    fn new(
        pos: [f32; 3],
        norm: [f32; 3],
        uv: [f32; 2],
        color: [f32; 4],
        tint_weight: [f32; 2],
        uv_transform: [f32; 4],
        anim_timing: Option<[f32; 3]>,
        anim_frame_size: Option<[f32; 3]>,
    ) -> Self {
        const INV_POS_TOL: f32 = 10_000.0;
        Self {
            pos: [
                (pos[0] * INV_POS_TOL).round() as i32,
                (pos[1] * INV_POS_TOL).round() as i32,
                (pos[2] * INV_POS_TOL).round() as i32,
            ],
            norm: quantize_normal(norm),
            uv: [norm_f32_bits(uv[0]), norm_f32_bits(uv[1])],
            color: [
                norm_f32_bits(color[0]),
                norm_f32_bits(color[1]),
                norm_f32_bits(color[2]),
                norm_f32_bits(color[3]),
            ],
            tint_weight: [norm_f32_bits(tint_weight[0]), norm_f32_bits(tint_weight[1])],
            uv_transform: [
                norm_f32_bits(uv_transform[0]),
                norm_f32_bits(uv_transform[1]),
                norm_f32_bits(uv_transform[2]),
                norm_f32_bits(uv_transform[3]),
            ],
            anim_timing: anim_timing.map(|t| {
                [
                    norm_f32_bits(t[0]),
                    norm_f32_bits(t[1]),
                    norm_f32_bits(t[2]),
                ]
            }),
            anim_frame_size: anim_frame_size.map(|s| {
                [
                    norm_f32_bits(s[0]),
                    norm_f32_bits(s[1]),
                    norm_f32_bits(s[2]),
                ]
            }),
        }
    }
}

pub(super) struct BatchBuilder {
    positions: Vec<f32>,
    normals: Vec<f32>,
    uvs: Vec<f32>,
    colors: Vec<f32>,
    tint_weights: Vec<f32>,
    uv_transforms: Vec<f32>,
    pub(super) indices: Vec<u32>,
    anim_timings: Vec<f32>,
    anim_frame_sizes: Vec<f32>,
    has_animated_faces: bool,
    weld_per_vertex: bool,
    vertex_map: HashMap<GpuVertexKey, u32>,
}

impl BatchBuilder {
    pub(super) fn new(weld_per_vertex: bool) -> Self {
        Self {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            colors: Vec::new(),
            tint_weights: Vec::new(),
            uv_transforms: Vec::new(),
            indices: Vec::new(),
            anim_timings: Vec::new(),
            anim_frame_sizes: Vec::new(),
            has_animated_faces: false,
            weld_per_vertex,
            vertex_map: HashMap::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_vertex(
        &mut self,
        pos: [f32; 3],
        norm: [f32; 3],
        uv: [f32; 2],
        color: [f32; 4],
        tint_weight: [f32; 2],
        uv_transform: [f32; 4],
        anim_timing: Option<[f32; 3]>,
        anim_frame_size: Option<[f32; 3]>,
    ) -> u32 {
        if self.weld_per_vertex {
            let key = GpuVertexKey::new(
                pos,
                norm,
                uv,
                color,
                tint_weight,
                uv_transform,
                anim_timing,
                anim_frame_size,
            );
            if let Some(&existing) = self.vertex_map.get(&key) {
                return existing;
            }
            let new_idx = (self.positions.len() / 3) as u32;
            self.vertex_map.insert(key, new_idx);
            self.append_vertex_attrs(
                pos,
                norm,
                uv,
                color,
                tint_weight,
                uv_transform,
                anim_timing,
                anim_frame_size,
            );
            return new_idx;
        }

        let new_idx = (self.positions.len() / 3) as u32;
        self.append_vertex_attrs(
            pos,
            norm,
            uv,
            color,
            tint_weight,
            uv_transform,
            anim_timing,
            anim_frame_size,
        );
        new_idx
    }

    #[allow(clippy::too_many_arguments)]
    fn append_vertex_attrs(
        &mut self,
        pos: [f32; 3],
        norm: [f32; 3],
        uv: [f32; 2],
        color: [f32; 4],
        tint_weight: [f32; 2],
        uv_transform: [f32; 4],
        anim_timing: Option<[f32; 3]>,
        anim_frame_size: Option<[f32; 3]>,
    ) {
        self.positions.extend_from_slice(&pos);
        self.normals.extend_from_slice(&norm);
        self.uvs.extend_from_slice(&uv);
        self.colors.extend_from_slice(&color);
        self.tint_weights.extend_from_slice(&tint_weight);
        self.uv_transforms.extend_from_slice(&uv_transform);
        if let Some(timing) = anim_timing {
            if timing[0] > 1.0 {
                self.has_animated_faces = true;
            }
            self.anim_timings.extend_from_slice(&timing);
            self.anim_frame_sizes
                .extend_from_slice(&anim_frame_size.unwrap_or([16.0, 16.0, 0.0]));
        }
    }

    pub(super) fn finish(
        self,
        chunk_id: i32,
        render_layer: RenderLayer,
        meta: Option<&AtlasChunkMeta>,
    ) -> RenderBatch {
        let (
            albedo_chunk_id,
            overlay_chunk_id,
            normal_chunk_id,
            orm_chunk_id,
            aux_chunk_id,
            meta_animated,
        ) = resolve_chunk_textures(chunk_id, meta);

        let keep_anim = self.has_animated_faces;
        RenderBatch {
            chunk_id,
            render_layer,
            is_animated: meta_animated || keep_anim,
            albedo_chunk_id,
            overlay_chunk_id,
            normal_chunk_id,
            orm_chunk_id,
            aux_chunk_id,
            positions: self.positions,
            normals: self.normals,
            uvs: self.uvs,
            colors: self.colors,
            tint_weights: self.tint_weights,
            uv_transforms: self.uv_transforms,
            indices: self.indices,
            anim_timings: if keep_anim {
                self.anim_timings
            } else {
                Vec::new()
            },
            anim_frame_sizes: if keep_anim {
                self.anim_frame_sizes
            } else {
                Vec::new()
            },
        }
    }
}

fn resolve_chunk_textures(
    chunk_id: i32,
    meta: Option<&AtlasChunkMeta>,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
) {
    if chunk_id >= DEFAULT_DYNAMIC_MAPS_CHUNK_ID as i32 {
        return (
            Some(dynamic_chunk_texture_id(chunk_id as u16)),
            None,
            None,
            None,
            None,
            false,
        );
    }

    let Some(meta) = meta else {
        let fallback = (chunk_id >= 0)
            .then(|| chunks::atlas_texture(&format!("blocks_chunk_{:03}.png", chunk_id + 1)));
        return (fallback, None, None, None, None, false);
    };

    let mut albedo = None;
    let mut overlay = None;
    let mut normal = None;
    let mut orm = None;
    let mut aux = None;

    for slot in &meta.textures {
        let id = chunks::atlas_texture(&slot.file_name);
        match slot.role.as_str() {
            "albedo" => albedo = Some(id),
            "overlay" => overlay = Some(id),
            "normal" => normal = Some(id),
            "orm" => orm = Some(id),
            "aux" => aux = Some(id),
            _ => {}
        }
    }

    if albedo.is_none() {
        albedo = Some(chunks::atlas_texture(&format!("{}.png", meta.file_stem())));
    }

    (albedo, overlay, normal, orm, aux, meta.is_animated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_chunk_textures_routes_both_dynamic_maps_and_entities_chunks() {
        let (map_albedo, _, _, _, _, map_anim) =
            resolve_chunk_textures(DEFAULT_DYNAMIC_MAPS_CHUNK_ID as i32, None);
        assert_eq!(
            map_albedo.as_deref(),
            Some("dynamic/chunk_65504.png"),
            "0xFFE0 filled map chunk must resolve to dynamic texture ID"
        );
        assert!(!map_anim);

        let (ent_albedo, _, _, _, _, ent_anim) =
            resolve_chunk_textures(mtk_texture::DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID as i32, None);
        assert_eq!(
            ent_albedo.as_deref(),
            Some("dynamic/chunk_65520.png"),
            "0xFFF0 dynamic entity chunk must resolve to dynamic texture ID"
        );
        assert!(!ent_anim);
    }
}
