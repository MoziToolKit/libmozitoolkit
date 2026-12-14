use std::collections::{BTreeMap, HashSet};

use mtk_core::attribute_constants::{
    ATTR_ANIM_FRAME_SIZE, ATTR_ANIM_TIMING, ATTR_AO, ATTR_ATLAS_CHUNK_ID, ATTR_BIOME_TINT_COLOR,
    ATTR_BIOME_TINT_DATA, ATTR_SOURCE_TEXTURE_IDX, ATTR_SOURCE_TEXTURE_PALETTE, ATTR_UV_TRANSFORM,
};
use mtk_core::{AttributeData, MeshData, UvLayout, WeldMode};
use mtk_texture::{is_known_translucent_texture_key, AtlasAddressMap};

use super::batch_builder::BatchBuilder;
use super::{RenderLayer, RenderScene};

#[inline]
fn quad_tri_corner_map(quad: &[u32; 4], tris: &[u32; 6]) -> [usize; 6] {
    if tris[0] == quad[0] && tris[1] == quad[1] && tris[2] == quad[2] {
        return [0, 1, 2, 0, 2, 3];
    }
    if tris[0] == quad[1] && tris[1] == quad[2] && tris[2] == quad[3] {
        return [1, 2, 3, 0, 1, 3];
    }
    let mut map = [0usize; 6];
    for k in 0..6 {
        let target = tris[k];
        map[k] = quad.iter().position(|&v| v == target).unwrap_or(k % 4);
    }
    map
}

#[inline]
fn sample_uv(mesh: &MeshData, vert_idx: usize, corner_idx: usize) -> [f32; 2] {
    match mesh.uv_layout {
        UvLayout::PerLoop => mesh.uvs.get(corner_idx).copied().unwrap_or([0.0, 0.0]),
        UvLayout::PerVertex => mesh.uvs.get(vert_idx).copied().unwrap_or([0.0, 0.0]),
        UvLayout::None => [0.0, 0.0],
    }
}

#[inline]
fn sample_color_and_ao(
    mesh: &MeshData,
    tint_colors: Option<&[[f32; 4]]>,
    ao_values: Option<&[f32]>,
    total_corners: usize,
    vert_idx: usize,
    corner_idx: usize,
) -> [f32; 4] {
    let rgb = if let Some(tc) = tint_colors {
        if tc.len() == total_corners {
            tc.get(corner_idx).copied().unwrap_or([1.0; 4])
        } else {
            tc.get(vert_idx).copied().unwrap_or([1.0; 4])
        }
    } else if let Some(colors) = mesh.colors.as_deref() {
        if colors.len() == total_corners {
            colors.get(corner_idx).copied().unwrap_or([1.0; 4])
        } else {
            colors.get(vert_idx).copied().unwrap_or([1.0; 4])
        }
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };

    let ao = ao_values
        .and_then(|arr| arr.get(corner_idx).copied())
        .unwrap_or(1.0);

    [rgb[0], rgb[1], rgb[2], ao]
}

struct FaceAttrRefs<'a> {
    mesh: &'a MeshData,
    chunk_ids: Option<&'a [i32]>,
    source_tex_indices: Option<&'a [i32]>,
    palette_static_layers: Vec<RenderLayer>,
    palette_anim_layers: Vec<RenderLayer>,
    animated_chunk_ids: HashSet<i32>,
    tint_colors: Option<&'a [[f32; 4]]>,
    tint_data: Option<&'a [[f32; 4]]>,
    uv_transforms: Option<&'a [[f32; 4]]>,
    ao_values: Option<&'a [f32]>,
    anim_timings: Option<&'a [[f32; 3]]>,
    anim_frame_sizes: Option<&'a [[f32; 3]]>,
    total_corners: usize,
}

fn classify_palette_layers(
    palette: Option<&[String]>,
    atlas_mapping: Option<&AtlasAddressMap>,
) -> (Vec<RenderLayer>, Vec<RenderLayer>) {
    let Some(keys) = palette else {
        return (Vec::new(), Vec::new());
    };
    let mut static_layers = Vec::with_capacity(keys.len());
    let mut anim_layers = Vec::with_capacity(keys.len());
    for key in keys {
        let fallback = if is_known_translucent_texture_key(key) {
            RenderLayer::Translucent
        } else {
            RenderLayer::Opaque
        };
        let (st, an) = if let Some(atlas) = atlas_mapping {
            let static_mode = atlas
                .lookup_static_str(key)
                .or_else(|| atlas.resolve_texture_key(key))
                .map(|sp| sp.effective_alpha_mode(key))
                .unwrap_or(fallback);
            let anim_mode = atlas
                .lookup_animated_str(key)
                .map(|sp| sp.effective_alpha_mode(key))
                .unwrap_or(static_mode);
            (static_mode, anim_mode)
        } else {
            (fallback, fallback)
        };
        static_layers.push(st);
        anim_layers.push(an);
    }
    (static_layers, anim_layers)
}

impl<'a> FaceAttrRefs<'a> {
    fn from_mesh(
        mesh: &'a MeshData,
        atlas_mapping: Option<&AtlasAddressMap>,
        total_corners: usize,
    ) -> Self {
        let source_tex_palette = mesh
            .get_custom_attribute(ATTR_SOURCE_TEXTURE_PALETTE)
            .and_then(|attr| match &attr.data {
                AttributeData::String(v) => Some(v.as_slice()),
                _ => None,
            });
        let (palette_static_layers, palette_anim_layers) =
            classify_palette_layers(source_tex_palette, atlas_mapping);
        let animated_chunk_ids = atlas_mapping
            .map(|m| {
                m.chunks
                    .iter()
                    .filter(|c| c.is_animated)
                    .map(|c| c.chunk_id as i32)
                    .collect()
            })
            .unwrap_or_default();

        Self {
            mesh,
            chunk_ids: mesh
                .get_custom_attribute(ATTR_ATLAS_CHUNK_ID)
                .and_then(|attr| match &attr.data {
                    AttributeData::Int32(v) => Some(v.as_slice()),
                    _ => None,
                }),
            source_tex_indices: mesh.get_custom_attribute(ATTR_SOURCE_TEXTURE_IDX).and_then(
                |attr| match &attr.data {
                    AttributeData::Int32(v) => Some(v.as_slice()),
                    _ => None,
                },
            ),
            palette_static_layers,
            palette_anim_layers,
            animated_chunk_ids,
            tint_colors: mesh
                .get_custom_attribute(ATTR_BIOME_TINT_COLOR)
                .and_then(|attr| match &attr.data {
                    AttributeData::Float4(v) => Some(v.as_slice()),
                    _ => None,
                }),
            tint_data: mesh
                .get_custom_attribute(ATTR_BIOME_TINT_DATA)
                .and_then(|attr| match &attr.data {
                    AttributeData::Float4(v) => Some(v.as_slice()),
                    _ => None,
                }),
            uv_transforms: mesh.get_custom_attribute(ATTR_UV_TRANSFORM).and_then(
                |attr| match &attr.data {
                    AttributeData::Float4(v) => Some(v.as_slice()),
                    _ => None,
                },
            ),
            ao_values: mesh
                .get_custom_attribute(ATTR_AO)
                .and_then(|attr| match &attr.data {
                    AttributeData::Float(v) => Some(v.as_slice()),
                    _ => None,
                }),
            anim_timings: mesh
                .get_custom_attribute(ATTR_ANIM_TIMING)
                .and_then(|attr| match &attr.data {
                    AttributeData::Float3(v) => Some(v.as_slice()),
                    _ => None,
                }),
            anim_frame_sizes: mesh
                .get_custom_attribute(ATTR_ANIM_FRAME_SIZE)
                .and_then(|attr| match &attr.data {
                    AttributeData::Float3(v) => Some(v.as_slice()),
                    _ => None,
                }),
            total_corners,
        }
    }

    #[inline]
    fn chunk_id(&self, face_idx: usize) -> i32 {
        self.chunk_ids
            .and_then(|ids| ids.get(face_idx).copied())
            .or_else(|| self.mesh.face_materials.get(face_idx).map(|&id| id as i32))
            .unwrap_or(0)
    }

    #[inline]
    fn render_layer(&self, face_idx: usize, chunk_id: i32) -> RenderLayer {
        let Some(tex_idx) = self
            .source_tex_indices
            .and_then(|ids| ids.get(face_idx).copied())
        else {
            return RenderLayer::Opaque;
        };
        if tex_idx < 0 {
            return RenderLayer::Opaque;
        }
        let idx = tex_idx as usize;
        if self.animated_chunk_ids.contains(&chunk_id) {
            self.palette_anim_layers
                .get(idx)
                .copied()
                .unwrap_or(RenderLayer::Opaque)
        } else {
            self.palette_static_layers
                .get(idx)
                .copied()
                .unwrap_or(RenderLayer::Opaque)
        }
    }

    #[inline]
    fn tint_weights(&self, face_idx: usize) -> [f32; 2] {
        self.tint_data
            .and_then(|arr| arr.get(face_idx).copied())
            .map(|td| [td[0] * td[2], td[1] * td[2]])
            .unwrap_or([0.0, 0.0])
    }

    #[inline]
    fn uv_transform(&self, face_idx: usize) -> [f32; 4] {
        self.uv_transforms
            .and_then(|arr| arr.get(face_idx).copied())
            .unwrap_or([1.0, 1.0, 0.0, 0.0])
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn push_corner(
        &self,
        builder: &mut BatchBuilder,
        v_idx: usize,
        corner_idx: usize,
        tint_w: [f32; 2],
        uv_tf: [f32; 4],
        anim_t: Option<[f32; 3]>,
        anim_s: Option<[f32; 3]>,
    ) -> u32 {
        let pos = self.mesh.positions.get(v_idx).copied().unwrap_or([0.0; 3]);
        let norm = self
            .mesh
            .normals
            .get(v_idx)
            .copied()
            .unwrap_or([0.0, 1.0, 0.0]);
        let uv = sample_uv(self.mesh, v_idx, corner_idx);
        let color = sample_color_and_ao(
            self.mesh,
            self.tint_colors,
            self.ao_values,
            self.total_corners,
            v_idx,
            corner_idx,
        );
        builder.push_vertex(pos, norm, uv, color, tint_w, uv_tf, anim_t, anim_s)
    }
}

/// Converts a `MeshData` buffer into per-`(render_layer, chunk_id)` `PerVertex` render batches.
pub fn build_render_scene(
    mesh: &MeshData,
    atlas_mapping: Option<&AtlasAddressMap>,
    weld_mode: WeldMode,
) -> RenderScene {
    if mesh.is_empty() || mesh.indices.is_empty() {
        return RenderScene::default();
    }

    let weld_per_vertex = weld_mode == WeldMode::PerVertex;
    let mut builders: BTreeMap<(RenderLayer, i32), BatchBuilder> = BTreeMap::new();

    if mesh.is_quad_topology() {
        let quad_count = mesh.quad_count().min(mesh.indices.len() / 6);
        let quads = mesh.reconstruct_quad_indices();
        let attrs = FaceAttrRefs::from_mesh(mesh, atlas_mapping, quad_count * 4);

        for f in 0..quad_count {
            let chunk_id = attrs.chunk_id(f);
            let render_layer = attrs.render_layer(f, chunk_id);
            let tint_w = attrs.tint_weights(f);
            let uv_tf = attrs.uv_transform(f);
            let anim_t = attrs.anim_timings.and_then(|arr| arr.get(f).copied());
            let anim_s = attrs.anim_frame_sizes.and_then(|arr| arr.get(f).copied());

            let builder = builders
                .entry((render_layer, chunk_id))
                .or_insert_with(|| BatchBuilder::new(weld_per_vertex));
            let q_base = f * 4;
            let t_base = f * 6;
            let quad: [u32; 4] = quads[q_base..q_base + 4].try_into().unwrap_or([0; 4]);
            let tris: [u32; 6] = mesh.indices[t_base..t_base + 6]
                .try_into()
                .unwrap_or([0; 6]);

            let mut corner_indices = [0u32; 4];
            for (c, &v_idx_u32) in quad.iter().enumerate() {
                corner_indices[c] = attrs.push_corner(
                    builder,
                    v_idx_u32 as usize,
                    q_base + c,
                    tint_w,
                    uv_tf,
                    anim_t,
                    anim_s,
                );
            }
            for c in quad_tri_corner_map(&quad, &tris) {
                builder.indices.push(corner_indices[c]);
            }
        }
    } else {
        let tri_count =
            (mesh.indices.len() / 3).min(mesh.face_materials.len().max(mesh.indices.len() / 3));
        let attrs = FaceAttrRefs::from_mesh(mesh, atlas_mapping, tri_count * 3);

        for f in 0..tri_count {
            let chunk_id = attrs.chunk_id(f);
            let render_layer = attrs.render_layer(f, chunk_id);
            let tint_w = attrs.tint_weights(f);
            let uv_tf = attrs.uv_transform(f);
            let anim_t = attrs.anim_timings.and_then(|arr| arr.get(f).copied());
            let anim_s = attrs.anim_frame_sizes.and_then(|arr| arr.get(f).copied());

            let builder = builders
                .entry((render_layer, chunk_id))
                .or_insert_with(|| BatchBuilder::new(weld_per_vertex));
            let t_base = f * 3;

            for c in 0..3 {
                let corner_idx = t_base + c;
                let v_idx = mesh.indices[corner_idx] as usize;
                let out_idx =
                    attrs.push_corner(builder, v_idx, corner_idx, tint_w, uv_tf, anim_t, anim_s);
                builder.indices.push(out_idx);
            }
        }
    }

    let mut total_vertices = 0usize;
    let mut total_triangles = 0usize;
    let mut batches = Vec::with_capacity(builders.len());

    for ((render_layer, chunk_id), builder) in builders {
        let meta =
            atlas_mapping.and_then(|map| map.chunks.iter().find(|c| c.chunk_id as i32 == chunk_id));
        let batch = builder.finish(chunk_id, render_layer, meta);
        total_vertices += batch.vertex_count();
        total_triangles += batch.triangle_count();
        batches.push(batch);
    }

    RenderScene {
        batches,
        total_vertices,
        total_triangles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtk_core::{AttributeDomain, MeshAttribute};
    use mtk_resource::ResourceLocation;
    use mtk_texture::{AtlasChunkMeta, AtlasSpriteLocation, SpriteAlphaMode};

    fn push_quad(mesh: &mut MeshData, y: f32) {
        let base = mesh.positions.len() as u32;
        mesh.positions.extend_from_slice(&[
            [0.0, y, 0.0],
            [0.0, y, 1.0],
            [1.0, y, 1.0],
            [1.0, y, 0.0],
        ]);
        mesh.normals.extend_from_slice(&[[0.0, 1.0, 0.0]; 4]);
        mesh.uvs
            .extend_from_slice(&[[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]);
        mesh.quad_indices
            .get_or_insert_with(Vec::new)
            .extend_from_slice(&[base, base + 1, base + 2, base + 3]);
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        mesh.face_materials.push(0);
    }

    #[test]
    fn splits_same_atlas_chunk_into_opaque_cutout_and_translucent_layers() {
        let mut mesh = MeshData::new();
        mesh.uv_layout = UvLayout::PerLoop;
        push_quad(&mut mesh, 0.0); // stone (opaque, chunk 0)
        push_quad(&mut mesh, 1.0); // oak_leaves (cutout, chunk 0)
        push_quad(&mut mesh, 2.0); // ice (translucent, chunk 0)
        push_quad(&mut mesh, 3.0); // lava_still (opaque, anim chunk 1)
        push_quad(&mut mesh, 4.0); // water_still (translucent, anim chunk 1)

        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_SOURCE_TEXTURE_PALETTE,
            AttributeDomain::Mesh,
            AttributeData::String(vec![
                "minecraft:block/stone".to_string(),
                "minecraft:block/oak_leaves".to_string(),
                "minecraft:block/ice".to_string(),
                "minecraft:block/lava_still".to_string(),
                "minecraft:block/water_still".to_string(),
            ]),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_SOURCE_TEXTURE_IDX,
            AttributeDomain::Face,
            AttributeData::Int32(vec![0, 1, 2, 3, 4]),
        ));
        mesh.add_custom_attribute(MeshAttribute::new(
            ATTR_ATLAS_CHUNK_ID,
            AttributeDomain::Face,
            AttributeData::Int32(vec![0, 0, 0, 1, 1]),
        ));

        let mut atlas = AtlasAddressMap::new();
        atlas.chunks.push(AtlasChunkMeta {
            chunk_id: 0,
            category: "blocks".to_string(),
            is_animated: false,
            category_chunk_index: 1,
            width: 64,
            height: 64,
            has_normal: false,
            has_specular: false,
            has_overlay: false,
            has_orm: false,
            has_aux: false,
            has_tint: true,
            pbr: None,
            textures: Vec::new(),
        });
        atlas.chunks.push(AtlasChunkMeta {
            chunk_id: 1,
            category: "blocks".to_string(),
            is_animated: true,
            category_chunk_index: 1,
            width: 64,
            height: 64,
            has_normal: false,
            has_specular: false,
            has_overlay: false,
            has_orm: false,
            has_aux: false,
            has_tint: true,
            pbr: None,
            textures: Vec::new(),
        });
        atlas.sprites.insert(
            ResourceLocation::new("minecraft", "block/stone"),
            AtlasSpriteLocation {
                chunk_id: 0,
                is_opaque: true,
                alpha_mode: Some(SpriteAlphaMode::Opaque),
                ..Default::default()
            },
        );
        atlas.sprites.insert(
            ResourceLocation::new("minecraft", "block/oak_leaves"),
            AtlasSpriteLocation {
                chunk_id: 0,
                is_opaque: false,
                alpha_mode: Some(SpriteAlphaMode::Cutout),
                ..Default::default()
            },
        );
        atlas.sprites.insert(
            ResourceLocation::new("minecraft", "block/ice"),
            AtlasSpriteLocation {
                chunk_id: 0,
                is_opaque: false,
                alpha_mode: Some(SpriteAlphaMode::Translucent),
                ..Default::default()
            },
        );
        atlas.anim_sprites.insert(
            ResourceLocation::new("minecraft", "block/lava_still"),
            AtlasSpriteLocation {
                chunk_id: 1,
                is_animated: true,
                is_opaque: true,
                alpha_mode: Some(SpriteAlphaMode::Opaque),
                ..Default::default()
            },
        );
        atlas.anim_sprites.insert(
            ResourceLocation::new("minecraft", "block/water_still"),
            AtlasSpriteLocation {
                chunk_id: 1,
                is_animated: true,
                is_opaque: false,
                alpha_mode: Some(SpriteAlphaMode::Translucent),
                ..Default::default()
            },
        );

        let scene = build_render_scene(&mesh, Some(&atlas), WeldMode::None);
        let layers: Vec<(RenderLayer, i32, bool)> = scene
            .batches
            .iter()
            .map(|b| (b.render_layer, b.chunk_id, b.is_animated))
            .collect();
        assert_eq!(
            layers,
            vec![
                (RenderLayer::Opaque, 0, false),
                (RenderLayer::Opaque, 1, true),
                (RenderLayer::Cutout, 0, false),
                (RenderLayer::Translucent, 0, false),
                (RenderLayer::Translucent, 1, true),
            ]
        );
    }
}
