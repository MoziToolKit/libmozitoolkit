use glam::{IVec3, Vec3};
use mtk_core::{MeshData, UvLayout};
use mtk_model::BakedFace;

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::shading::{CompactSubQuad, ResolvedFaceShading};
use crate::types::MesherConfig;

use super::{bilerp_f32, bilerp_rgba, bilerp_vec3, emit_quad_shading_and_topology};

/// Emits a baked model face into `MeshData` with AO shading and anisotropy diagonal flip.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn emit_baked_face(
    mesh: &mut MeshData,
    face: &BakedFace,
    wx: f32,
    wy: f32,
    wz: f32,
    ao_brightness: [f32; 4],
    config: &MesherConfig,
    collector: &mut FaceAttributesCollector,
    shading: &ResolvedFaceShading<'_>,
    final_tint_data: [f32; 4],
    corner_tint_colors: [[f32; 4]; 4],
    block_pos: IVec3,
) {
    mesh.uv_layout = UvLayout::PerLoop;
    let base_idx = mesh.positions.len() as u32;
    let norm = config.transform_direction(face.normal);
    let n = [norm.x, norm.y, norm.z];

    for i in 0..4 {
        let v = face.vertices[i];
        let p = config.transform_position(Vec3::new(wx + v.x, wy + v.y, wz + v.z));
        mesh.positions.push([p.x, p.y, p.z]);
        mesh.normals.push(n);
        if let Some(ref uvs) = shading.override_uvs {
            mesh.uvs.push([uvs[i].x, uvs[i].y]);
        } else {
            mesh.uvs.push([face.uvs[i].x, 1.0 - face.uvs[i].y]);
        }

        collector.ao_values.push(ao_brightness[i]);
    }

    emit_quad_shading_and_topology(
        mesh,
        collector,
        [base_idx, base_idx + 1, base_idx + 2, base_idx + 3],
        ao_brightness,
        shading,
        final_tint_data,
        corner_tint_colors,
        block_pos,
        face.tint_index,
    );
}

/// Emits a baked model face transformed by a world-space 3D affine matrix (`Affine3A`).
#[inline]
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_baked_face_transformed(
    mesh: &mut MeshData,
    face: &BakedFace,
    transform: glam::Affine3A,
    ao_brightness: [f32; 4],
    config: &MesherConfig,
    collector: &mut FaceAttributesCollector,
    shading: &ResolvedFaceShading<'_>,
    final_tint_data: [f32; 4],
    corner_tint_colors: [[f32; 4]; 4],
    block_pos: IVec3,
) {
    mesh.uv_layout = UvLayout::PerLoop;
    let base_idx = mesh.positions.len() as u32;

    let mat3 = glam::Mat3::from(transform.matrix3);
    let det = mat3.determinant();
    let normal_mat = if det.abs() > 1e-8 {
        mat3.inverse().transpose()
    } else {
        mat3
    };
    let world_norm = (normal_mat * face.normal).normalize_or_zero();
    let norm = config.transform_direction(world_norm);
    let n = [norm.x, norm.y, norm.z];

    let order: [usize; 4] = if det < 0.0 {
        [3, 2, 1, 0]
    } else {
        [0, 1, 2, 3]
    };

    let mut ordered_ao = [1.0f32; 4];
    let mut ordered_tints = [[1.0f32; 4]; 4];

    for (out_i, &src_i) in order.iter().enumerate() {
        let world_v = transform.transform_point3(face.vertices[src_i]);
        let p = config.transform_position(world_v);
        mesh.positions.push([p.x, p.y, p.z]);
        mesh.normals.push(n);
        if let Some(ref uvs) = shading.override_uvs {
            mesh.uvs.push([uvs[src_i].x, uvs[src_i].y]);
        } else {
            mesh.uvs.push([face.uvs[src_i].x, 1.0 - face.uvs[src_i].y]);
        }
        ordered_ao[out_i] = ao_brightness[src_i];
        ordered_tints[out_i] = corner_tint_colors[src_i];
        collector.ao_values.push(ordered_ao[out_i]);
    }

    emit_quad_shading_and_topology(
        mesh,
        collector,
        [base_idx, base_idx + 1, base_idx + 2, base_idx + 3],
        ordered_ao,
        shading,
        final_tint_data,
        ordered_tints,
        block_pos,
        face.tint_index,
    );
}

/// Emits 2..=4 sprite-centered sub-quads produced by `ctm_compact` / Chisel `CTM` splitting.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_compact_subquads(
    mesh: &mut MeshData,
    vertices: [Vec3; 4],
    normal: Vec3,
    wx: f32,
    wy: f32,
    wz: f32,
    ao_brightness: [f32; 4],
    config: &MesherConfig,
    collector: &mut FaceAttributesCollector,
    subquads: &[CompactSubQuad<'_>],
    final_tint_data: [f32; 4],
    corner_tint_colors: [[f32; 4]; 4],
    block_pos: IVec3,
    tint_index: i16,
) {
    mesh.uv_layout = UvLayout::PerLoop;
    let norm = config.transform_direction(normal);
    let n = [norm.x, norm.y, norm.z];

    for sq in subquads {
        let base_idx = mesh.positions.len() as u32;
        let shading = &sq.shading;
        let uvs = shading.override_uvs.unwrap_or([
            glam::Vec2::new(0.0, 1.0),
            glam::Vec2::new(0.0, 0.0),
            glam::Vec2::new(1.0, 0.0),
            glam::Vec2::new(1.0, 1.0),
        ]);
        let mut sub_ao = [1.0f32; 4];
        let mut sub_tints = [[1.0f32; 4]; 4];
        for i in 0..4 {
            let [a, b] = sq.bary[i];
            let v = bilerp_vec3(vertices, a, b);
            let p = config.transform_position(Vec3::new(wx + v.x, wy + v.y, wz + v.z));
            mesh.positions.push([p.x, p.y, p.z]);
            mesh.normals.push(n);
            mesh.uvs.push([uvs[i].x, uvs[i].y]);
            sub_ao[i] = bilerp_f32(ao_brightness, a, b);
            sub_tints[i] = bilerp_rgba(corner_tint_colors, a, b);
            collector.ao_values.push(sub_ao[i]);
        }
        emit_quad_shading_and_topology(
            mesh,
            collector,
            [base_idx, base_idx + 1, base_idx + 2, base_idx + 3],
            sub_ao,
            shading,
            final_tint_data,
            sub_tints,
            block_pos,
            tint_index,
        );
    }
}
