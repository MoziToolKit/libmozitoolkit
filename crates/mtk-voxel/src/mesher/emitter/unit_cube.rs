use glam::{IVec3, Vec3};
use mtk_core::{Direction, MeshData, UvLayout};

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::grid_pool::{GridVertexPool, UNIT_CUBE_CORNERS};
use crate::mesher::shading::ResolvedFaceShading;
use crate::types::MesherConfig;

use super::{emit_quad_shading_and_topology, unit_cube_face_vertices};

/// Emits a unit cube face into `MeshData` with AO shading and anisotropy diagonal flip.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn emit_unit_cube_face(
    mesh: &mut MeshData,
    dir: Direction,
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
    mut grid_context: Option<(&mut GridVertexPool, [usize; 3], Vec3)>,
) {
    mesh.uv_layout = UvLayout::PerLoop;
    let norm = config.transform_direction(dir.normal());
    let n = [norm.x, norm.y, norm.z];

    let (v0_idx, v1_idx, v2_idx, v3_idx) =
        if let Some((ref mut pool, local_pos, origin)) = grid_context {
            let dir_idx = dir.to_index();
            let corners = UNIT_CUBE_CORNERS[dir_idx];
            let idx0 = pool.get_or_create(
                mesh,
                config,
                origin,
                local_pos[0] + corners[0][0],
                local_pos[1] + corners[0][1],
                local_pos[2] + corners[0][2],
                dir_idx,
                n,
            );
            let idx1 = pool.get_or_create(
                mesh,
                config,
                origin,
                local_pos[0] + corners[1][0],
                local_pos[1] + corners[1][1],
                local_pos[2] + corners[1][2],
                dir_idx,
                n,
            );
            let idx2 = pool.get_or_create(
                mesh,
                config,
                origin,
                local_pos[0] + corners[2][0],
                local_pos[1] + corners[2][1],
                local_pos[2] + corners[2][2],
                dir_idx,
                n,
            );
            let idx3 = pool.get_or_create(
                mesh,
                config,
                origin,
                local_pos[0] + corners[3][0],
                local_pos[1] + corners[3][1],
                local_pos[2] + corners[3][2],
                dir_idx,
                n,
            );
            (idx0, idx1, idx2, idx3)
        } else {
            let base_idx = mesh.positions.len() as u32;
            for v in unit_cube_face_vertices(dir) {
                let p = config.transform_position(Vec3::new(wx + v.x, wy + v.y, wz + v.z));
                mesh.positions.push([p.x, p.y, p.z]);
                mesh.normals.push(n);
            }
            (base_idx, base_idx + 1, base_idx + 2, base_idx + 3)
        };

    for i in 0..4 {
        collector.ao_values.push(ao_brightness[i]);
    }

    if let Some(ref uvs) = shading.override_uvs {
        for uv in uvs {
            mesh.uvs.push([uv.x, uv.y]);
        }
    } else {
        mesh.uvs.push([0.0, 1.0]);
        mesh.uvs.push([0.0, 0.0]);
        mesh.uvs.push([1.0, 0.0]);
        mesh.uvs.push([1.0, 1.0]);
    }

    emit_quad_shading_and_topology(
        mesh,
        collector,
        [v0_idx, v1_idx, v2_idx, v3_idx],
        ao_brightness,
        shading,
        final_tint_data,
        corner_tint_colors,
        block_pos,
        -1,
    );
}
