//! # Mesh Merging Algorithms
//!
//! Provides batch merging of multiple `MeshData` buffers into a single unified mesh,
//! including zero-copy reference merging and streaming single-pass boundary welding.

mod welded;

use std::borrow::Cow;
use std::collections::HashMap;

use super::merge_attributes::seed_custom_attributes;
use super::{MeshData, UvLayout};

struct MergedMeshPrealloc {
    merged: MeshData,
    total_verts: usize,
    has_colors: bool,
    has_custom_attrs: bool,
}

impl MergedMeshPrealloc {
    fn new(meshes: &[&MeshData]) -> Self {
        let mut total_verts = 0;
        let mut total_normals = 0;
        let mut total_uvs = 0;
        let mut total_indices = 0;
        let mut total_quads = 0;
        let mut total_faces = 0;
        let mut total_colors = 0;
        let mut total_sec_uvs = 0;
        let mut has_sec_uvs = false;
        let mut has_colors = false;
        let mut has_custom_attrs = false;

        for &m in meshes {
            total_verts += m.positions.len();
            total_normals += m.normals.len();
            total_uvs += m.uvs.len();
            total_indices += m.indices.len();
            if let Some(ref q) = m.quad_indices {
                total_quads += q.len();
            }
            total_faces += m.face_materials.len();
            if let Some(ref s) = m.secondary_uvs {
                total_sec_uvs += s.len();
                has_sec_uvs = true;
            }
            if let Some(ref c) = m.colors {
                total_colors += c.len();
                has_colors = true;
            }
            if !m.custom_attributes.is_empty() {
                has_custom_attrs = true;
            }
        }

        let total_corners = if total_quads > 0 {
            total_quads.max(total_uvs).max(total_faces * 4)
        } else {
            total_indices.max(total_uvs).max(total_faces * 3)
        };

        let uv_layout = if meshes.iter().any(|m| m.uv_layout == UvLayout::PerLoop) {
            UvLayout::PerLoop
        } else if meshes.iter().any(|m| m.uv_layout == UvLayout::PerVertex) {
            UvLayout::PerVertex
        } else {
            UvLayout::None
        };

        let mut merged = MeshData {
            positions: Vec::with_capacity(total_verts),
            normals: Vec::with_capacity(total_normals),
            uvs: Vec::with_capacity(total_uvs),
            uv_layout,
            secondary_uvs: if has_sec_uvs {
                Some(Vec::with_capacity(total_sec_uvs.max(total_uvs)))
            } else {
                None
            },
            colors: if has_colors {
                Some(Vec::with_capacity(total_colors.max(total_corners)))
            } else {
                None
            },
            indices: Vec::with_capacity(total_indices),
            quad_indices: if total_quads > 0 {
                Some(Vec::with_capacity(total_quads))
            } else {
                None
            },
            face_materials: Vec::with_capacity(total_faces),
            face_tint_indices: Vec::with_capacity(total_faces),
            custom_attributes: HashMap::new(),
        };

        if has_custom_attrs {
            seed_custom_attributes(
                &mut merged.custom_attributes,
                meshes,
                total_faces,
                total_verts,
                total_corners,
            );
        }

        Self {
            merged,
            total_verts,
            has_colors,
            has_custom_attrs,
        }
    }
}

fn normalize_for_homogeneous_merge<'a>(meshes: &[&'a MeshData]) -> Option<Vec<Cow<'a, MeshData>>> {
    let all_quads = meshes
        .iter()
        .all(|m| m.positions.is_empty() || m.is_quad_topology());
    if all_quads {
        return None;
    }
    Some(
        meshes
            .iter()
            .map(|m| {
                if !m.positions.is_empty() && m.is_quad_topology() {
                    Cow::Owned(m.to_triangles())
                } else {
                    Cow::Borrowed(*m)
                }
            })
            .collect(),
    )
}

impl MeshData {
    /// Appends another `MeshData` into this mesh data buffer.
    pub fn append_mesh(&mut self, other: &MeshData) {
        let self_was_quad = self.positions.is_empty() || self.is_quad_topology();
        let other_is_quad = other.positions.is_empty() || other.is_quad_topology();
        let other_cow: Cow<'_, MeshData> =
            if (self_was_quad && other_is_quad) || other.positions.is_empty() {
                Cow::Borrowed(other)
            } else {
                self.convert_to_triangles();
                if other_is_quad {
                    Cow::Owned(other.to_triangles())
                } else {
                    Cow::Borrowed(other)
                }
            };
        let other = other_cow.as_ref();

        let prev_faces = self.face_count();
        let prev_verts = self.vertex_count();
        let prev_corners = self.loop_count();

        let base_idx = self.positions.len() as u32;
        if self.uv_layout != UvLayout::PerLoop && other.uv_layout == UvLayout::PerLoop {
            if !self.positions.is_empty() {
                self.uvs = self.loop_uvs_expanded();
            }
            self.uv_layout = UvLayout::PerLoop;
        } else if self.uv_layout == UvLayout::None {
            self.uv_layout = other.uv_layout;
        }

        if self_was_quad && other_is_quad {
            if self.quad_indices.is_none()
                && other.quad_indices.is_some()
                && !self.indices.is_empty()
            {
                self.quad_indices = Some(self.reconstruct_quad_indices());
            }
            if let Some(ref o_quads) = other.quad_indices {
                let quads = self.quad_indices.get_or_insert_with(Vec::new);
                let old_quad_len = quads.len();
                quads.extend_from_slice(o_quads);
                for idx in &mut quads[old_quad_len..] {
                    *idx += base_idx;
                }
            } else if self.quad_indices.is_some() && !other.indices.is_empty() {
                let reconstructed = other.reconstruct_quad_indices();
                let quads = self.quad_indices.get_or_insert_with(Vec::new);
                quads.extend(reconstructed.into_iter().map(|idx| idx + base_idx));
            }
        } else {
            self.quad_indices = None;
        }

        self.positions.extend_from_slice(&other.positions);
        self.normals.extend_from_slice(&other.normals);
        if self.uv_layout == UvLayout::PerLoop && other.uv_layout != UvLayout::PerLoop {
            self.uvs.extend(other.loop_uvs_expanded());
        } else {
            self.uvs.extend_from_slice(&other.uvs);
        }

        let old_idx_len = self.indices.len();
        self.indices.extend_from_slice(&other.indices);
        for idx in &mut self.indices[old_idx_len..] {
            *idx += base_idx;
        }

        self.face_materials.extend_from_slice(&other.face_materials);
        self.face_tint_indices
            .extend_from_slice(&other.face_tint_indices);

        if let Some(ref other_sec) = other.secondary_uvs {
            let sec = self.secondary_uvs.get_or_insert_with(Vec::new);
            sec.extend_from_slice(other_sec);
        }

        if self.colors.is_some() || other.colors.is_some() {
            let col = self.colors.get_or_insert_with(Vec::new);
            let prev_target = if let Some(ref q) = self.quad_indices {
                let other_q_len = other
                    .quad_indices
                    .as_ref()
                    .map_or_else(|| other.loop_count(), |v| v.len());
                q.len().saturating_sub(other_q_len)
            } else if !self.uvs.is_empty() {
                self.uvs.len().saturating_sub(other.uvs.len())
            } else {
                base_idx as usize
            };
            while col.len() < prev_target {
                col.push([1.0, 1.0, 1.0, 1.0]);
            }
            if let Some(ref other_col) = other.colors {
                col.extend_from_slice(other_col);
            }
            let total_target = if let Some(ref q) = self.quad_indices {
                q.len()
            } else if !self.uvs.is_empty() {
                self.uvs.len()
            } else {
                self.positions.len()
            };
            while col.len() < total_target {
                col.push([1.0, 1.0, 1.0, 1.0]);
            }
        }

        if prev_faces > 0 || prev_verts > 0 || prev_corners > 0 {
            for (name, attr) in &other.custom_attributes {
                if !self.custom_attributes.contains_key(name)
                    && attr.domain != crate::attributes::AttributeDomain::Mesh
                {
                    self.custom_attributes.insert(
                        name.clone(),
                        crate::attributes::MeshAttribute::new(
                            name.clone(),
                            attr.domain,
                            attr.data.empty_with_capacity(0),
                        ),
                    );
                }
            }
            Self::pad_custom_attributes_to_counts(
                &mut self.custom_attributes,
                prev_faces,
                prev_verts,
                prev_corners,
            );
        }

        Self::extend_custom_attributes(&mut self.custom_attributes, &other.custom_attributes);

        let total_faces = self.face_count();
        let total_verts = self.vertex_count();
        let total_corners = self.loop_count();
        Self::pad_custom_attributes_to_counts(
            &mut self.custom_attributes,
            total_faces,
            total_verts,
            total_corners,
        );
    }

    /// Efficiently merges multiple `MeshData` references into a single unified `MeshData`,
    /// pre-allocating exact capacities upfront to eliminate vector reallocations and cloning.
    pub fn merge_all_refs(meshes: &[&MeshData]) -> Self {
        if meshes.is_empty() {
            return Self::new();
        }
        if meshes.len() == 1 {
            return (*meshes[0]).clone();
        }

        let normalized = normalize_for_homogeneous_merge(meshes);
        let norm_refs: Vec<&MeshData>;
        let meshes = match normalized.as_ref() {
            Some(vec) => {
                norm_refs = vec.iter().map(|c| c.as_ref()).collect();
                norm_refs.as_slice()
            }
            None => meshes,
        };

        let pre = MergedMeshPrealloc::new(meshes);
        let mut merged = pre.merged;
        let has_colors = pre.has_colors;
        let has_custom_attrs = pre.has_custom_attrs;

        for &m in meshes {
            let base_idx = merged.positions.len() as u32;
            merged.positions.extend_from_slice(&m.positions);
            merged.normals.extend_from_slice(&m.normals);
            if merged.uv_layout == UvLayout::PerLoop && m.uv_layout != UvLayout::PerLoop {
                merged.uvs.extend(m.loop_uvs_expanded());
            } else {
                merged.uvs.extend_from_slice(&m.uvs);
            }

            let old_idx_len = merged.indices.len();
            merged.indices.extend_from_slice(&m.indices);
            for idx in &mut merged.indices[old_idx_len..] {
                *idx += base_idx;
            }

            if let Some(ref o_quads) = m.quad_indices {
                let quads = merged.quad_indices.get_or_insert_with(Vec::new);
                let old_quad_len = quads.len();
                quads.extend_from_slice(o_quads);
                for idx in &mut quads[old_quad_len..] {
                    *idx += base_idx;
                }
            }

            merged.face_materials.extend_from_slice(&m.face_materials);
            merged
                .face_tint_indices
                .extend_from_slice(&m.face_tint_indices);

            if let Some(ref other_sec) = m.secondary_uvs {
                let sec = merged.secondary_uvs.get_or_insert_with(Vec::new);
                sec.extend_from_slice(other_sec);
            }

            if has_colors {
                let col = merged.colors.get_or_insert_with(Vec::new);
                let expected_count = if let Some(ref q) = m.quad_indices {
                    q.len()
                } else if !m.uvs.is_empty() {
                    m.uvs.len()
                } else {
                    m.positions.len()
                };
                if let Some(ref other_col) = m.colors {
                    col.extend_from_slice(other_col);
                    while col.len() < merged.uvs.len().max(merged.positions.len()) {
                        col.push([1.0, 1.0, 1.0, 1.0]);
                    }
                } else {
                    col.resize(col.len() + expected_count, [1.0, 1.0, 1.0, 1.0]);
                }
            }

            if has_custom_attrs {
                Self::extend_custom_attributes(&mut merged.custom_attributes, &m.custom_attributes);
            }
        }

        merged
    }
}
