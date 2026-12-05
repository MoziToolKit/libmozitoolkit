use super::{normalize_for_homogeneous_merge, MergedMeshPrealloc};
use crate::geometry::{quantize_normal, WeldMode};
use crate::mesh::{MeshData, UvLayout};

impl MeshData {
    /// Merges multiple internally-welded Section meshes into a single seamless unified mesh,
    /// deduplicating only co-located boundary vertices along chunk interfaces in a single streaming pass.
    pub fn merge_welded_sections(meshes: &[&MeshData], tolerance: f32, mode: WeldMode) -> Self {
        Self::merge_welded_sections_with(meshes, tolerance, mode, |_| true)
    }

    /// Merges multiple internally-welded Section meshes, welding only the vertices for which
    /// `is_weld_candidate` returns `true`.
    pub fn merge_welded_sections_filtered<F>(
        meshes: &[&MeshData],
        tolerance: f32,
        mode: WeldMode,
        is_weld_candidate: F,
    ) -> Self
    where
        F: Fn([i32; 3]) -> bool,
    {
        Self::merge_welded_sections_with(meshes, tolerance, mode, is_weld_candidate)
    }

    fn merge_welded_sections_with<F>(
        meshes: &[&MeshData],
        tolerance: f32,
        mode: WeldMode,
        is_weld_candidate: F,
    ) -> Self
    where
        F: Fn([i32; 3]) -> bool,
    {
        if meshes.is_empty() {
            return Self::new();
        }
        if meshes.len() == 1 {
            return (*meshes[0]).clone();
        }
        if mode == WeldMode::None || tolerance <= 0.0 {
            return Self::merge_all_refs(meshes);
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
        let total_verts = pre.total_verts;
        let has_colors = pre.has_colors;
        let has_custom_attrs = pre.has_custom_attrs;

        let match_normals = mode == WeldMode::PerVertex;
        let inv_dist = 1.0 / tolerance;
        // Spatial hash map mapping (position [, quantized normal]) to global vertex index in merged.positions.
        let mut coord_map =
            rustc_hash::FxHashMap::<([i32; 3], [i32; 3]), u32>::with_capacity_and_hasher(
                (total_verts / 4).max(64),
                Default::default(),
            );

        let mut local_remap = Vec::with_capacity(2048);

        for &m in meshes {
            if m.positions.is_empty() {
                continue;
            }

            local_remap.clear();
            local_remap.reserve(m.positions.len());

            for (i, &p) in m.positions.iter().enumerate() {
                let pos_key = [
                    (p[0] * inv_dist).round() as i32,
                    (p[1] * inv_dist).round() as i32,
                    (p[2] * inv_dist).round() as i32,
                ];

                if is_weld_candidate(pos_key) {
                    let norm_key = if match_normals {
                        quantize_normal(m.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]))
                    } else {
                        [0, 0, 0]
                    };
                    let map_key = (pos_key, norm_key);
                    if let Some(&existing_idx) = coord_map.get(&map_key) {
                        local_remap.push(existing_idx);
                        continue;
                    }
                    let new_idx = merged.positions.len() as u32;
                    coord_map.insert(map_key, new_idx);
                    local_remap.push(new_idx);
                } else {
                    local_remap.push(merged.positions.len() as u32);
                }

                merged.positions.push(p);
                if let Some(&norm) = m.normals.get(i) {
                    merged.normals.push(norm);
                }
            }

            // Remap and append triangle indices directly in a single streaming pass
            merged.indices.reserve(m.indices.len());
            for &idx in &m.indices {
                if let Some(&new_i) = local_remap.get(idx as usize) {
                    merged.indices.push(new_i);
                } else {
                    merged.indices.push(idx);
                }
            }

            // Remap and append quad indices directly in a single pass
            if let Some(ref o_quads) = m.quad_indices {
                let quads = merged.quad_indices.get_or_insert_with(Vec::new);
                quads.reserve(o_quads.len());
                for &idx in o_quads {
                    if let Some(&new_i) = local_remap.get(idx as usize) {
                        quads.push(new_i);
                    } else {
                        quads.push(idx);
                    }
                }
            }

            // Direct contiguous memory copies for per-loop and per-face attributes
            if merged.uv_layout == UvLayout::PerLoop && m.uv_layout != UvLayout::PerLoop {
                merged.uvs.extend(m.loop_uvs_expanded());
            } else {
                merged.uvs.extend_from_slice(&m.uvs);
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
