//! # Mesh Face Emitter
//!
//! Handles emitting baked faces, unit cube faces, compact CTM subquads, and Wavefront OBJ
//! faces into `MeshData` and `FaceAttributesCollector`.

mod baked;
mod obj;
mod unit_cube;

use glam::{IVec3, Vec3};
use mtk_core::{Direction, MeshData};

use crate::mesher::ao::should_flip_quad_diagonal;
use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::shading::ResolvedFaceShading;

pub use baked::emit_baked_face;
pub(crate) use baked::{emit_baked_face_transformed, emit_compact_subquads};
pub(crate) use obj::{emit_obj_quad_face, emit_obj_tri_faces};
pub use unit_cube::emit_unit_cube_face;

#[inline]
pub(crate) fn push_corner_colors(
    mesh: &mut MeshData,
    average_color: [f32; 4],
    final_tint_data: [f32; 4],
    corner_tint_colors: &[[f32; 4]],
) {
    let colors_vec = mesh.colors.get_or_insert_with(Vec::new);
    if final_tint_data[2] > 0.0 {
        let is_grayscale = (average_color[0] - average_color[1]).abs() < 0.03
            && (average_color[1] - average_color[2]).abs() < 0.03;
        for &c in corner_tint_colors {
            let col = if is_grayscale {
                c
            } else {
                [
                    average_color[0] * c[0],
                    average_color[1] * c[1],
                    average_color[2] * c[2],
                    1.0,
                ]
            };
            colors_vec.push(col);
        }
    } else {
        for _ in 0..corner_tint_colors.len() {
            colors_vec.push(average_color);
        }
    }
}

#[inline]
pub(crate) fn emit_quad_shading_and_topology(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    quad: [u32; 4],
    ao_brightness: [f32; 4],
    shading: &ResolvedFaceShading<'_>,
    final_tint_data: [f32; 4],
    corner_tint_colors: [[f32; 4]; 4],
    block_pos: IVec3,
    tint_index: i16,
) {
    push_corner_colors(
        mesh,
        shading.average_color,
        final_tint_data,
        &corner_tint_colors,
    );

    mesh.quad_indices
        .get_or_insert_with(Vec::new)
        .extend_from_slice(&quad);

    let [v0, v1, v2, v3] = quad;
    if should_flip_quad_diagonal(ao_brightness) {
        mesh.indices.push(v0);
        mesh.indices.push(v1);
        mesh.indices.push(v2);

        mesh.indices.push(v0);
        mesh.indices.push(v2);
        mesh.indices.push(v3);
    } else {
        mesh.indices.push(v1);
        mesh.indices.push(v2);
        mesh.indices.push(v3);

        mesh.indices.push(v0);
        mesh.indices.push(v1);
        mesh.indices.push(v3);
    }

    mesh.face_materials.push(shading.mat_slot);
    mesh.face_tint_indices.push(tint_index);

    collector.push_face(
        &shading.texture_key,
        shading.chunk_id,
        [1.0, 1.0, 0.0, 0.0],
        final_tint_data,
        corner_tint_colors,
        block_pos,
        shading.anim_timing,
        shading.anim_frame_size,
    );
}

/// Returns the 4 local-space `[0, 1]` vertex positions for a unit cube face in CCW order.
#[inline]
pub(crate) fn unit_cube_face_vertices(dir: Direction) -> [Vec3; 4] {
    match dir {
        Direction::East => [
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
        ],
        Direction::West => [
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 1.0),
        ],
        Direction::Up => [
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 0.0),
        ],
        Direction::Down => [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
        ],
        Direction::South => [
            Vec3::new(0.0, 1.0, 1.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
        ],
        Direction::North => [
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ],
    }
}

#[inline]
pub(super) fn bilerp_vec3(v: [Vec3; 4], a: f32, b: f32) -> Vec3 {
    let e0 = v[0].lerp(v[1], b);
    let e1 = v[3].lerp(v[2], b);
    e0.lerp(e1, a)
}

#[inline]
pub(super) fn bilerp_f32(v: [f32; 4], a: f32, b: f32) -> f32 {
    let e0 = v[0] + (v[1] - v[0]) * b;
    let e1 = v[3] + (v[2] - v[3]) * b;
    e0 + (e1 - e0) * a
}

#[inline]
pub(super) fn bilerp_rgba(v: [[f32; 4]; 4], a: f32, b: f32) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let e0 = v[0][c] + (v[1][c] - v[0][c]) * b;
        let e1 = v[3][c] + (v[2][c] - v[3][c]) * b;
        out[c] = e0 + (e1 - e0) * a;
    }
    out
}
