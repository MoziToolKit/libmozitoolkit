use glam::{IVec3, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_cull::FaceCuller;

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::emitter::{emit_compact_subquads, emit_unit_cube_face, unit_cube_face_vertices};
use crate::mesher::greedy::GreedyPlaneAccumulator;
use crate::mesher::grid_pool::{GridVertexPool, UNIT_CUBE_CORNERS};
use crate::mesher::palette_entry::ResolvedPaletteEntry;
use crate::mesher::shading::{
    resolve_unit_cube_face_overlays, resolve_unit_cube_face_shading,
    sample_quad_corner_biome_tints, PaletteMeshingData, ResolvedFaceOutput,
};
use crate::types::MesherConfig;
use mtk_voxel_storage::padded_index;

use super::neighbors::PaddedNeighborView;
use super::VoxelEmitParams;

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_unit_cube_block(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    mut grid_pool: Option<&mut GridVertexPool>,
    mut greedy_acc: Option<&mut GreedyPlaneAccumulator>,
    has_non_grid_geometry: &mut bool,
    culler: &FaceCuller,
    config: &MesherConfig,
    neighbors: &PaddedNeighborView<'_>,
    entry: &ResolvedPaletteEntry,
    world_origin: Vec3,
    params: &VoxelEmitParams<'_>,
) {
    let cube_faces = match &*entry.meshing_data {
        PaletteMeshingData::UnitCube { faces } => faces,
        PaletteMeshingData::Empty => return,
        _ => unreachable!(),
    };

    let [lx, ly, lz] = params.local_coords;
    let [wx, wy, wz] = params.world_coords;
    let plant_offset = params.plant_offset;
    let get_state = |p: IVec3| neighbors.neighbor_state(p);
    let get_tile = |p: IVec3, d: Direction| neighbors.neighbor_tile(p, d);
    let get_solid = |p: IVec3| neighbors.neighbor_solid(p);

    for dir in Direction::ALL {
        let offset = dir.offset();
        let npx = (neighbors.px as i32 + offset.x) as usize;
        let npy = (neighbors.py as i32 + offset.y) as usize;
        let npz = (neighbors.pz as i32 + offset.z) as usize;

        let npal_idx = neighbors.padded.padded_voxels[padded_index(npx, npy, npz)] as usize;
        let n_meta = neighbors.palette_entries.get(npal_idx).map(|e| &*e.meta);
        let neighbor_pos = neighbors.block_pos + offset;

        if !culler.should_render_face(
            &entry.meta,
            n_meta,
            dir,
            None,
            Some(neighbors.block_pos),
            Some(neighbor_pos),
        ) {
            continue;
        }

        let ao_brightness =
            neighbors.compute_unit_cube_ao(dir, config.enable_ao && !entry.is_emissive);
        let pre_face = &cube_faces[dir.to_index()];
        let shading_out = resolve_unit_cube_face_shading(
            pre_face,
            dir,
            params.state_str,
            neighbors.block_pos,
            params.block_biome,
            config,
            entry.ctm_active,
            get_state,
            Some(&get_tile),
        );

        let dir_idx = dir.to_index();
        let corners = UNIT_CUBE_CORNERS[dir_idx];

        let mut resolved_unit_overlay_tex: Option<String> = None;
        match shading_out {
            ResolvedFaceOutput::Single(shading) => {
                if entry.ctm_overlay_active {
                    resolved_unit_overlay_tex = Some(shading.texture_key.to_string());
                }
                let (final_tint_data, corner_tint_colors) = sample_quad_corner_biome_tints(
                    neighbors.padded.biome_data.as_deref(),
                    lx,
                    ly,
                    lz,
                    &corners,
                    shading.tint_data,
                    shading.tint_color,
                    config.colormaps.as_deref(),
                    config.smooth_biome_blend,
                );

                let mut merged = false;
                if let Some(acc) = greedy_acc.as_deref_mut() {
                    if plant_offset == Vec3::ZERO
                        && acc.try_insert_unit_cube(
                            dir,
                            lx,
                            ly,
                            lz,
                            neighbors.block_pos,
                            ao_brightness,
                            &shading,
                            final_tint_data,
                            corner_tint_colors,
                            collector,
                        )
                    {
                        merged = true;
                    }
                }

                if !merged {
                    let grid_ctx = grid_pool
                        .as_deref_mut()
                        .map(|pool| (pool, [lx, ly, lz], world_origin));

                    emit_unit_cube_face(
                        mesh,
                        dir,
                        wx + plant_offset.x,
                        wy + plant_offset.y,
                        wz + plant_offset.z,
                        ao_brightness,
                        config,
                        collector,
                        &shading,
                        final_tint_data,
                        corner_tint_colors,
                        neighbors.block_pos,
                        grid_ctx,
                    );
                }
            }
            ResolvedFaceOutput::SubQuads(subquads) => {
                *has_non_grid_geometry = true;
                let (final_tint_data, corner_tint_colors) = sample_quad_corner_biome_tints(
                    neighbors.padded.biome_data.as_deref(),
                    lx,
                    ly,
                    lz,
                    &corners,
                    subquads[0].shading.tint_data,
                    subquads[0].shading.tint_color,
                    config.colormaps.as_deref(),
                    config.smooth_biome_blend,
                );
                emit_compact_subquads(
                    mesh,
                    unit_cube_face_vertices(dir),
                    dir.normal(),
                    wx + plant_offset.x,
                    wy + plant_offset.y,
                    wz + plant_offset.z,
                    ao_brightness,
                    config,
                    collector,
                    &subquads,
                    final_tint_data,
                    corner_tint_colors,
                    neighbors.block_pos,
                    -1,
                );
            }
        }

        if entry.ctm_overlay_active {
            let overlays = resolve_unit_cube_face_overlays(
                pre_face,
                resolved_unit_overlay_tex.as_deref(),
                dir,
                params.state_str,
                neighbors.block_pos,
                params.block_biome,
                config,
                true,
                get_state,
                Some(&get_tile),
                Some(&get_solid),
            );
            if !overlays.is_empty() {
                *has_non_grid_geometry = true;
                let n = dir.normal();
                for (layer_idx, overlay_shading) in overlays.into_iter().enumerate() {
                    let (ov_tint_data, ov_corner_tints) = sample_quad_corner_biome_tints(
                        neighbors.padded.biome_data.as_deref(),
                        lx,
                        ly,
                        lz,
                        &corners,
                        overlay_shading.tint_data,
                        overlay_shading.tint_color,
                        config.colormaps.as_deref(),
                        config.smooth_biome_blend,
                    );
                    let eps = 0.0005 * (layer_idx + 1) as f32;
                    emit_unit_cube_face(
                        mesh,
                        dir,
                        wx + plant_offset.x + n.x * eps,
                        wy + plant_offset.y + n.y * eps,
                        wz + plant_offset.z + n.z * eps,
                        ao_brightness,
                        config,
                        collector,
                        &overlay_shading,
                        ov_tint_data,
                        ov_corner_tints,
                        neighbors.block_pos,
                        None,
                    );
                }
            }
        }
    }
}
