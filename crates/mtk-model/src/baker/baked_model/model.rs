use std::borrow::Cow;

use glam::Vec3;
use mtk_core::Direction;
use serde::{Deserialize, Serialize};

pub use super::element::{BakedElement, BakedFace};
use crate::baker::planar::preferred_planar_keep_dir;
use crate::parser::json::{GuiLight, ItemTransforms};
use crate::parser::obj::BakedObjFace;

/// Options for configuring mesh generation and face de-overlapping from baked models.
#[derive(Debug, Clone)]
pub(crate) struct ModelMeshOptions {
    /// Whether to clip faces occluded by interior element geometry via 2D boolean difference.
    pub clip_hidden_volume: bool,
    /// Whether to cull duplicate overlapping faces with the same normal (eliminating Z-fighting).
    pub cull_duplicates: bool,
    /// Whether to cull contacting interior faces with opposite normals.
    pub cull_coplanar_opposite: bool,
    /// Numerical tolerance for geometric equality.
    pub tolerance: f32,
}

impl Default for ModelMeshOptions {
    fn default() -> Self {
        Self {
            clip_hidden_volume: true,
            cull_duplicates: true,
            cull_coplanar_opposite: true,
            tolerance: 1e-3,
        }
    }
}

/// Fully baked model containing all elements, directional faces summary, and metadata.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct BakedModel {
    pub block_state: String,
    pub elements: Vec<BakedElement>,
    #[serde(default)]
    pub obj_faces: Vec<BakedObjFace>,
    pub faces: [BakedFace; 6],
    pub is_cube: bool,
    pub is_opaque: bool,
    pub is_emissive: bool,
    #[serde(default)]
    pub cull_meta: Option<mtk_cull::BlockCullMeta>,
    #[serde(default)]
    pub transforms: ItemTransforms,
    #[serde(default)]
    pub gui_light: Option<GuiLight>,
    #[serde(default)]
    pub item_selector: Option<crate::item::ItemModelSelector>,
    #[serde(skip)]
    pub culled_faces: [Vec<BakedFace>; 6],
    #[serde(skip)]
    pub unculled_faces: Vec<BakedFace>,
}

impl<'de> Deserialize<'de> for BakedModel {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct BakedModelHelper {
            block_state: String,
            elements: Vec<BakedElement>,
            #[serde(default)]
            obj_faces: Vec<BakedObjFace>,
            faces: [BakedFace; 6],
            is_cube: bool,
            is_opaque: bool,
            is_emissive: bool,
            #[serde(default)]
            cull_meta: Option<mtk_cull::BlockCullMeta>,
            #[serde(default)]
            transforms: ItemTransforms,
            #[serde(default)]
            gui_light: Option<GuiLight>,
            #[serde(default)]
            item_selector: Option<crate::item::ItemModelSelector>,
        }

        let helper = BakedModelHelper::deserialize(deserializer)?;
        let mut model = BakedModel {
            block_state: helper.block_state,
            elements: helper.elements,
            obj_faces: helper.obj_faces,
            faces: helper.faces,
            is_cube: helper.is_cube,
            is_opaque: helper.is_opaque,
            is_emissive: helper.is_emissive,
            cull_meta: helper.cull_meta,
            transforms: helper.transforms,
            gui_light: helper.gui_light,
            item_selector: helper.item_selector,
            culled_faces: Default::default(),
            unculled_faces: Default::default(),
        };
        model.rebuild_face_buckets();
        Ok(model)
    }
}

impl BakedModel {
    /// Rebuilds `culled_faces` (indexed by cull direction) and `unculled_faces` from `elements`.
    /// Automatically filters out standalone overlay decal faces (`_overlay`, `side_overlay`).
    pub fn rebuild_face_buckets(&mut self) {
        let mut culled: [Vec<BakedFace>; 6] = Default::default();
        let mut unculled = Vec::new();

        for el in &self.elements {
            for dir in mtk_core::Direction::ALL {
                if let Some(face) = el.faces.get(&dir) {
                    if face.texture.ends_with("_overlay")
                        || face.texture.ends_with("_OVERLAY")
                        || face.texture.contains("side_overlay")
                    {
                        continue;
                    }
                    if let Some(cull_dir) = face.cullface {
                        culled[cull_dir.to_index()].push(face.clone());
                    } else {
                        unculled.push(face.clone());
                    }
                }
            }
        }
        self.culled_faces = culled;
        self.unculled_faces = unculled;
    }
}

impl BakedModel {
    /// Prepares this model for meshing according to the host's coplanar deduplication policy,
    /// returning `Cow::Borrowed(self)` with zero allocation whenever no faces need modification.
    ///
    /// - `deduplicate_coplanar_faces = true` (DCC hosts such as Blender): performs full coplanar
    ///   deduplication (collapsing zero-thickness planar back faces with canonical outward normals,
    ///   nudging distinct-texture dual-sided planes, removing solid internal contact faces,
    ///   eliminating `_emissive` companion overlays, and deduplicating OBJ double-sided cards).
    /// - `deduplicate_coplanar_faces = false` (hardware backface-culled realtime hosts such as
    ///   Web/Three.js and `mtk-selector`/wgpu): preserves Minecraft's native double-sided planar
    ///   and OBJ geometry untouched, stripping only exact same-direction `_emissive` companion
    ///   overlays that would Z-fight under `LessEqual` depth tests.
    pub fn prepare_for_meshing(&self, deduplicate_coplanar_faces: bool) -> Cow<'_, BakedModel> {
        if deduplicate_coplanar_faces {
            let has_plane_element = self.elements.iter().any(is_zero_thickness_element);
            let needs_element_pass = has_plane_element
                || !(self.elements.len() <= 1
                    && self.elements.first().map(|e| e.faces.len()).unwrap_or(0) <= 6);
            if !needs_element_pass && self.obj_faces.is_empty() {
                return Cow::Borrowed(self);
            }
            let mut cloned = self.clone();
            cloned.deduplicate_faces();
            Cow::Owned(cloned)
        } else {
            let has_emissive_candidate = self.elements.len() > 1
                && self.elements.iter().any(|el| {
                    el.faces
                        .values()
                        .any(|f| is_emissive_overlay_texture(&f.texture))
                });
            if !has_emissive_candidate {
                return Cow::Borrowed(self);
            }
            let mut cloned = self.clone();
            if cloned.strip_same_direction_emissive_overlays() == 0 {
                return Cow::Borrowed(self);
            }
            Cow::Owned(cloned)
        }
    }

    /// Strips exact coplanar same-direction `_emissive` companion overlays (e.g.
    /// `firefly_bush_emissive` sitting on top of `firefly_bush`) while preserving all opposing
    /// back faces for hardware backface-culled renderers.
    fn strip_same_direction_emissive_overlays(&mut self) -> usize {
        let mut face_list = Vec::new();
        for (el_idx, el) in self.elements.iter().enumerate() {
            for dir in mtk_core::Direction::ALL {
                if let Some(f) = el.faces.get(&dir) {
                    face_list.push(((el_idx, dir), f.vertices, f.normal, &f.texture));
                }
            }
        }

        let mut to_remove = std::collections::HashSet::new();
        let tolerance = 1e-3;
        for i in 0..face_list.len() {
            let (key_a, verts_a, norm_a, tex_a) = &face_list[i];
            if to_remove.contains(key_a) {
                continue;
            }
            for (key_b, verts_b, norm_b, tex_b) in face_list.iter().skip(i + 1) {
                if key_a.0 == key_b.0 || to_remove.contains(key_b) {
                    continue;
                }
                if !is_emissive_overlay_of(tex_b, tex_a) && !is_emissive_overlay_of(tex_a, tex_b) {
                    continue;
                }
                if let Some(rel) =
                    mtk_cull::check_coplanar_overlap(verts_a, *norm_a, verts_b, *norm_b, tolerance)
                {
                    if rel.overlap == mtk_cull::CoplanarOverlap::Exact
                        && rel.alignment == mtk_cull::FaceAlignment::SameDirection
                    {
                        if is_emissive_overlay_of(tex_b, tex_a) {
                            to_remove.insert(*key_b);
                        } else {
                            to_remove.insert(*key_a);
                            break;
                        }
                    }
                }
            }
        }

        let removed = to_remove.len();
        if removed > 0 {
            for (el_idx, dir) in &to_remove {
                if let Some(el) = self.elements.get_mut(*el_idx) {
                    el.faces.remove(dir);
                }
            }
            self.rebuild_face_buckets();
        }
        removed
    }

    /// Eliminates overlapping, duplicate, zero-thickness opposing, and interior coplanar
    /// contacting faces for DCC renderers (e.g. Blender Cycles/EEVEE).
    ///
    /// Automatically rebuilds `culled_faces` and `unculled_faces` buckets.
    /// Returns the number of removed faces.
    pub fn deduplicate_faces(&mut self) -> usize {
        let mut culled_count = 0usize;
        let has_plane_element = self.elements.iter().any(is_zero_thickness_element);
        let run_elements = has_plane_element
            || !(self.elements.len() <= 1
                && self.elements.first().map(|e| e.faces.len()).unwrap_or(0) <= 6);

        if run_elements {
            let mut face_list = Vec::new();
            for (el_idx, el) in self.elements.iter().enumerate() {
                let is_plane = is_zero_thickness_element(el);
                let is_inverted = el.is_inverted();
                let keep_dir = if is_plane {
                    preferred_planar_keep_dir(el.from_pos, el.to_pos)
                } else {
                    None
                };
                for dir in mtk_core::Direction::ALL {
                    if let Some(f) = el.faces.get(&dir) {
                        face_list.push((
                            (el_idx, dir, is_plane, is_inverted, keep_dir),
                            f.vertices,
                            f.normal,
                            &f.texture,
                            f.tint_index,
                        ));
                    }
                }
            }

            let mut to_remove = std::collections::HashSet::new();
            let mut to_nudge = std::collections::HashSet::new();
            let tolerance = 1e-3;

            for i in 0..face_list.len() {
                if to_remove.contains(&(face_list[i].0 .0, face_list[i].0 .1)) {
                    continue;
                }
                let (
                    (el_a, dir_a, is_plane_a, is_inverted_a, keep_dir_a),
                    verts_a,
                    norm_a,
                    tex_a,
                    tint_a,
                ) = &face_list[i];

                for j in (i + 1)..face_list.len() {
                    let (
                        (el_b, dir_b, is_plane_b, is_inverted_b, _keep_dir_b),
                        verts_b,
                        norm_b,
                        tex_b,
                        tint_b,
                    ) = &face_list[j];
                    if (el_a == el_b && !*is_plane_a) || to_remove.contains(&(*el_b, *dir_b)) {
                        continue;
                    }

                    if let Some(rel) = mtk_cull::check_coplanar_overlap(
                        verts_a, *norm_a, verts_b, *norm_b, tolerance,
                    ) {
                        use mtk_cull::{CoplanarOverlap, FaceAlignment};
                        match rel.overlap {
                            CoplanarOverlap::Exact => {
                                if rel.alignment == FaceAlignment::SameDirection {
                                    // Exact duplicate face: only remove B if identical texture and tint
                                    if tex_a == tex_b && tint_a == tint_b {
                                        to_remove.insert((*el_b, *dir_b));
                                    } else if is_emissive_overlay_of(tex_b, tex_a) {
                                        // Face B is an emissive companion overlay (e.g. firefly_bush_emissive over firefly_bush)
                                        // Remove redundant coplanar face B to eliminate Z-fighting and shadow deadlock
                                        to_remove.insert((*el_b, *dir_b));
                                    } else if is_emissive_overlay_of(tex_a, tex_b) {
                                        // Face A is an emissive companion overlay over base face B
                                        to_remove.insert((*el_a, *dir_a));
                                        break;
                                    }
                                } else if *is_plane_a && *is_plane_b {
                                    // Zero-thickness back-to-back opposing faces (same or cross element):
                                    // - Emissive companion overlay over opposing base face: remove overlay.
                                    // - Identical texture/tint: cull back face using canonical outward
                                    //   orientation (DCC shaders are double-sided).
                                    // - Distinct front/back textures: keep both and nudge slightly along normals
                                    //   to eliminate coplanar Z-fighting in Cycles/EEVEE.
                                    if is_emissive_overlay_of(tex_b, tex_a) {
                                        to_remove.insert((*el_b, *dir_b));
                                    } else if is_emissive_overlay_of(tex_a, tex_b) {
                                        to_remove.insert((*el_a, *dir_a));
                                        break;
                                    } else if tex_a == tex_b && tint_a == tint_b {
                                        if el_a == el_b && *keep_dir_a == Some(*dir_b) {
                                            to_remove.insert((*el_a, *dir_a));
                                            break;
                                        } else {
                                            to_remove.insert((*el_b, *dir_b));
                                        }
                                    } else {
                                        to_nudge.insert((*el_a, *dir_a));
                                        to_nudge.insert((*el_b, *dir_b));
                                    }
                                } else if !*is_plane_a
                                    && !*is_plane_b
                                    && !*is_inverted_a
                                    && !*is_inverted_b
                                {
                                    // Solid cuboid back-to-back contacting faces: remove both
                                    to_remove.insert((*el_a, *dir_a));
                                    to_remove.insert((*el_b, *dir_b));
                                    break;
                                }
                            }
                            CoplanarOverlap::ContainedInA => {
                                if rel.alignment == FaceAlignment::SameDirection
                                    && !*is_plane_a
                                    && !*is_plane_b
                                    && tex_a == tex_b
                                    && tint_a == tint_b
                                {
                                    // Solid Face B is completely covered by coplanar same-direction solid Face A
                                    to_remove.insert((*el_b, *dir_b));
                                } else if rel.alignment == FaceAlignment::OppositeDirection
                                    && !*is_plane_a
                                    && !*is_plane_b
                                    && !*is_inverted_a
                                    && !*is_inverted_b
                                {
                                    // Solid cuboid back-to-back contacting faces: Face B is completely covered by Cuboid A
                                    to_remove.insert((*el_b, *dir_b));
                                }
                            }
                            CoplanarOverlap::ContainedInB => {
                                if rel.alignment == FaceAlignment::SameDirection
                                    && !*is_plane_a
                                    && !*is_plane_b
                                    && tex_a == tex_b
                                    && tint_a == tint_b
                                {
                                    // Solid Face A is completely covered by coplanar same-direction solid Face B
                                    to_remove.insert((*el_a, *dir_a));
                                    break;
                                } else if rel.alignment == FaceAlignment::OppositeDirection
                                    && !*is_plane_a
                                    && !*is_plane_b
                                    && !*is_inverted_a
                                    && !*is_inverted_b
                                {
                                    // Solid cuboid back-to-back contacting faces: Face A is completely covered by Cuboid B
                                    to_remove.insert((*el_a, *dir_a));
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            let elements_removed = to_remove.len();
            if elements_removed > 0 {
                for (el_idx, dir) in &to_remove {
                    if let Some(el) = self.elements.get_mut(*el_idx) {
                        el.faces.remove(dir);
                    }
                }
            }
            if !to_nudge.is_empty() {
                const TWO_SIDED_NUDGE: f32 = 1e-4;
                for (el_idx, dir) in to_nudge {
                    if to_remove.contains(&(el_idx, dir)) {
                        continue;
                    }
                    if let Some(face) = self
                        .elements
                        .get_mut(el_idx)
                        .and_then(|el| el.faces.get_mut(&dir))
                    {
                        let offset = face.normal * TWO_SIDED_NUDGE;
                        for v in &mut face.vertices {
                            *v += offset;
                        }
                    }
                }
            }
            self.rebuild_face_buckets();
            culled_count += elements_removed;
        }

        culled_count += deduplicate_obj_faces(&mut self.obj_faces);
        culled_count
    }

    /// Returns references to face buckets. If `culled_faces` and `unculled_faces` are empty
    /// but `elements` is non-empty (e.g. manually constructed in tests), computes them on the fly.
    pub fn get_face_buckets(&self) -> ([Vec<BakedFace>; 6], Vec<BakedFace>) {
        if self.culled_faces.iter().any(|v| !v.is_empty()) || !self.unculled_faces.is_empty() {
            return (self.culled_faces.clone(), self.unculled_faces.clone());
        }
        let mut culled: [Vec<BakedFace>; 6] = Default::default();
        let mut unculled = Vec::new();
        for el in &self.elements {
            for dir in mtk_core::Direction::ALL {
                if let Some(face) = el.faces.get(&dir) {
                    if face.texture.ends_with("_overlay")
                        || face.texture.ends_with("_OVERLAY")
                        || face.texture.contains("side_overlay")
                    {
                        continue;
                    }
                    if let Some(cull_dir) = face.cullface {
                        culled[cull_dir.to_index()].push(face.clone());
                    } else {
                        unculled.push(face.clone());
                    }
                }
            }
        }
        (culled, unculled)
    }

    /// Returns pre-baked culling metadata, or dynamically computes it if missing.
    pub fn get_or_compute_cull_meta(&self) -> mtk_cull::BlockCullMeta {
        if let Some(ref meta) = self.cull_meta {
            return meta.clone();
        }
        let mut quads: Vec<([Vec3; 4], Direction)> = Vec::new();
        if !self.elements.is_empty() {
            for elem in &self.elements {
                for face in elem.faces.values() {
                    quads.push((face.vertices, face.direction));
                }
            }
        } else if self.is_cube {
            for dir in Direction::ALL {
                quads.push((self.faces[dir.to_index()].vertices, dir));
            }
        }
        mtk_cull::compute_block_cull_meta(
            &self.block_state,
            Some(quads.as_slice()),
            Some(self.is_opaque && !quads.is_empty()),
        )
    }

    /// Returns the standard face for a given direction (from 6-face summary).
    pub fn get_face(&self, dir: Direction) -> &BakedFace {
        &self.faces[dir.to_index()]
    }

    /// Remaps all elements, faces, and OBJ faces in this model to atlas coordinates using a lookup closure.
    pub fn remap_to_atlas_with<F>(&mut self, mut lookup_fn: F)
    where
        F: FnMut(&str) -> Option<([f32; 4], u16, u32)>,
    {
        for elem in &mut self.elements {
            for face in elem.faces.values_mut() {
                if let Some((bounds, chunk_id, tex_id)) = lookup_fn(&face.texture) {
                    face.remap_to_atlas_bounds(bounds, chunk_id, tex_id);
                }
            }
        }
        for bucket in &mut self.culled_faces {
            for face in bucket {
                if let Some((bounds, chunk_id, tex_id)) = lookup_fn(&face.texture) {
                    face.remap_to_atlas_bounds(bounds, chunk_id, tex_id);
                }
            }
        }
        for face in &mut self.unculled_faces {
            if let Some((bounds, chunk_id, tex_id)) = lookup_fn(&face.texture) {
                face.remap_to_atlas_bounds(bounds, chunk_id, tex_id);
            }
        }
        for face in &mut self.faces {
            if let Some((bounds, chunk_id, tex_id)) = lookup_fn(&face.texture) {
                face.remap_to_atlas_bounds(bounds, chunk_id, tex_id);
            }
        }
        for obj_face in &mut self.obj_faces {
            if let Some((bounds, chunk_id, tex_id)) = lookup_fn(&obj_face.texture) {
                obj_face.remap_to_atlas_bounds(bounds, chunk_id, tex_id);
            }
        }
    }

    /// Re-evaluates model opacity and culling metadata against authoritative texture opacity.
    pub fn update_cull_meta_with_atlas<F>(&mut self, mut is_texture_opaque_fn: F)
    where
        F: FnMut(&str) -> Option<bool>,
    {
        let mut all_textures_opaque = true;
        let mut checked_any = false;

        for elem in &self.elements {
            for face in elem.faces.values() {
                if let Some(is_opaque) = is_texture_opaque_fn(&face.texture) {
                    checked_any = true;
                    if !is_opaque {
                        all_textures_opaque = false;
                        break;
                    }
                }
            }
            if !all_textures_opaque {
                break;
            }
        }

        if all_textures_opaque && self.elements.is_empty() && self.is_cube {
            for face in &self.faces {
                if let Some(is_opaque) = is_texture_opaque_fn(&face.texture) {
                    checked_any = true;
                    if !is_opaque {
                        all_textures_opaque = false;
                        break;
                    }
                }
            }
        }

        if checked_any {
            let new_is_opaque = self.obj_faces.is_empty()
                && (!self.elements.is_empty() || self.is_cube)
                && all_textures_opaque;
            if self.is_opaque != new_is_opaque {
                self.is_opaque = new_is_opaque;
                let mut quads: Vec<([glam::Vec3; 4], mtk_core::Direction)> = Vec::new();
                if !self.elements.is_empty() {
                    for elem in &self.elements {
                        for face in elem.faces.values() {
                            quads.push((face.vertices, face.direction));
                        }
                    }
                } else if self.is_cube {
                    for dir in mtk_core::Direction::ALL {
                        quads.push((self.faces[dir.to_index()].vertices, dir));
                    }
                }
                let quads_slice = if !quads.is_empty() || !self.obj_faces.is_empty() {
                    Some(quads.as_slice())
                } else {
                    None
                };
                self.cull_meta = Some(mtk_cull::compute_block_cull_meta(
                    &self.block_state,
                    quads_slice,
                    Some(self.is_opaque),
                ));
            }
        }
    }
}

#[inline]
fn is_zero_thickness_element(el: &BakedElement) -> bool {
    (el.from_pos[0] - el.to_pos[0]).abs() < 1e-4
        || (el.from_pos[1] - el.to_pos[1]).abs() < 1e-4
        || (el.from_pos[2] - el.to_pos[2]).abs() < 1e-4
}

#[inline]
fn is_emissive_overlay_texture(tex: &str) -> bool {
    tex.ends_with("_emissive") || tex.ends_with("_e") || tex.contains("cross_emissive")
}

/// Helper detecting if `emissive_tex` is an emissive companion overlay of `base_tex`.
#[inline]
fn is_emissive_overlay_of(emissive_tex: &str, base_tex: &str) -> bool {
    if let Some(stripped) = emissive_tex.strip_suffix("_emissive") {
        stripped == base_tex
    } else if let Some(stripped) = emissive_tex.strip_suffix("_e") {
        stripped == base_tex
    } else {
        emissive_tex.contains("cross_emissive") && !base_tex.contains("cross_emissive")
    }
}

/// Removes coplanar or duplicate `BakedObjFace` cards that share vertices and texture/tint
/// (such as opposite-winding double-sided planes), preserving multi-texture overlays.
fn deduplicate_obj_faces(obj_faces: &mut Vec<BakedObjFace>) -> usize {
    if obj_faces.is_empty() {
        return 0;
    }
    let orig_len = obj_faces.len();
    let mut seen: std::collections::HashSet<(Vec<[i32; 3]>, String, i16)> =
        std::collections::HashSet::with_capacity(orig_len);
    obj_faces.retain(|face| {
        let mut key_verts: Vec<[i32; 3]> = face
            .vertices
            .iter()
            .map(|p| {
                [
                    (p.x * 10_000.0).round() as i32,
                    (p.y * 10_000.0).round() as i32,
                    (p.z * 10_000.0).round() as i32,
                ]
            })
            .collect();
        key_verts.sort_unstable();
        key_verts.dedup();
        if key_verts.len() < 3 {
            return false;
        }
        seen.insert((key_verts, face.texture.clone(), face.tint_index))
    });
    orig_len - obj_faces.len()
}
