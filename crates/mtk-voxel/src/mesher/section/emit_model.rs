use glam::{IVec3, Vec3};
use mtk_core::{Direction, MeshData, UvLayout};
use mtk_cull::FaceCuller;

use crate::mesher::ao::is_face_cubic;
use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::emitter::{
    emit_baked_face, emit_compact_subquads, emit_obj_quad_face, emit_obj_tri_faces,
};
use crate::mesher::greedy::GreedyPlaneAccumulator;
use crate::mesher::palette_entry::{
    quad_corner_offsets, select_variant_faces, ResolvedPaletteEntry,
};
use crate::mesher::shading::{
    resolve_model_face_overlays, resolve_model_face_shading, sample_quad_corner_biome_tints,
    PaletteMeshingData, PreResolvedModelFace, PreResolvedObjFace, ResolvedFaceOutput,
};
use crate::types::MesherConfig;
use mtk_voxel_storage::padded_index;

use super::neighbors::PaddedNeighborView;
use super::VoxelEmitParams;

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_model_block(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    greedy_acc: Option<&mut GreedyPlaneAccumulator>,
    tri_ctx: &mut Option<(MeshData, FaceAttributesCollector)>,
    has_non_grid_geometry: &mut bool,
    culler: &FaceCuller,
    config: &MesherConfig,
    neighbors: &PaddedNeighborView<'_>,
    entry: &ResolvedPaletteEntry,
    entity_data: Option<&PaletteMeshingData>,
    params: &VoxelEmitParams<'_>,
) {
    let (culled_faces, unculled_faces, obj_faces) = if let Some(emd) = entity_data {
        match emd {
            PaletteMeshingData::Model {
                ref culled_faces,
                ref unculled_faces,
                ref obj_faces,
            } => (culled_faces, unculled_faces, obj_faces),
            PaletteMeshingData::Empty => return,
            _ => unreachable!(),
        }
    } else {
        match &*entry.meshing_data {
            PaletteMeshingData::Model {
                ref culled_faces,
                ref unculled_faces,
                ref obj_faces,
            } => (culled_faces, unculled_faces, obj_faces),
            PaletteMeshingData::VariantModel {
                ref variants,
                ref weights,
                total_weight,
            } => select_variant_faces(variants, weights, *total_weight, neighbors.block_pos),
            PaletteMeshingData::UnitCube { .. } | PaletteMeshingData::Empty => unreachable!(),
        }
    };

    let mut greedy_opt = greedy_acc;
    let can_greedy_block = entity_data.is_none() && params.plant_offset == Vec3::ZERO;

    for dir in Direction::ALL {
        let faces = &culled_faces[dir.to_index()];
        if faces.is_empty() {
            continue;
        }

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

        let greedy_dir = (can_greedy_block && faces.len() == 1).then_some(dir);
        for mf in faces {
            emit_model_face(
                mesh,
                collector,
                greedy_opt.as_deref_mut(),
                has_non_grid_geometry,
                config,
                neighbors,
                entry,
                params,
                mf,
                greedy_dir,
            );
        }
    }

    for mf in unculled_faces {
        emit_model_face(
            mesh,
            collector,
            None,
            has_non_grid_geometry,
            config,
            neighbors,
            entry,
            params,
            mf,
            None,
        );
    }

    if !obj_faces.is_empty() {
        *has_non_grid_geometry = true;
        emit_obj_faces(
            mesh, collector, tri_ctx, config, neighbors, entry, params, obj_faces,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_model_face(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    greedy_acc: Option<&mut GreedyPlaneAccumulator>,
    has_non_grid_geometry: &mut bool,
    config: &MesherConfig,
    neighbors: &PaddedNeighborView<'_>,
    entry: &ResolvedPaletteEntry,
    params: &VoxelEmitParams<'_>,
    mf: &PreResolvedModelFace,
    greedy_dir: Option<Direction>,
) {
    let face = &mf.face;
    let face_dir = face.direction;
    let face_cubic = is_face_cubic(face_dir, &face.vertices, entry.meta.is_full_cube);
    let ao_brightness =
        neighbors.compute_face_ao(face_dir, face_cubic, config.enable_ao && !entry.is_emissive);

    let get_state = |p: IVec3| neighbors.neighbor_state(p);
    let get_tile = |p: IVec3, d: Direction| neighbors.neighbor_tile(p, d);
    let get_solid = |p: IVec3| neighbors.neighbor_solid(p);

    let shading_out = resolve_model_face_shading(
        mf,
        params.state_str,
        neighbors.block_pos,
        params.block_biome,
        config,
        entry.ctm_active,
        get_state,
        Some(&get_tile),
    );

    let corner_offsets = quad_corner_offsets(&face.vertices);
    let [lx, ly, lz] = params.local_coords;
    let [wx, wy, wz] = params.world_coords;
    let plant_offset = params.plant_offset;

    let mut resolved_overlay_tex: Option<String> = None;
    match shading_out {
        ResolvedFaceOutput::Single(shading) => {
            if entry.ctm_overlay_active {
                resolved_overlay_tex = Some(shading.texture_key.to_string());
            }
            let (final_tint_data, corner_tint_colors) = sample_quad_corner_biome_tints(
                neighbors.padded.biome_data.as_deref(),
                lx,
                ly,
                lz,
                &corner_offsets,
                shading.tint_data,
                shading.tint_color,
                config.colormaps.as_deref(),
                config.smooth_biome_blend,
            );

            let mut merged = false;
            if let (Some(g_dir), Some(acc)) = (greedy_dir, greedy_acc) {
                if acc.try_insert_baked(
                    g_dir,
                    lx,
                    ly,
                    lz,
                    neighbors.block_pos,
                    face,
                    ao_brightness,
                    &shading,
                    final_tint_data,
                    corner_tint_colors,
                    collector,
                ) {
                    merged = true;
                }
            }

            if !merged {
                *has_non_grid_geometry = true;
                emit_baked_face(
                    mesh,
                    face,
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
                &corner_offsets,
                subquads[0].shading.tint_data,
                subquads[0].shading.tint_color,
                config.colormaps.as_deref(),
                config.smooth_biome_blend,
            );
            emit_compact_subquads(
                mesh,
                face.vertices,
                face.normal,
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
                face.tint_index,
            );
        }
    }

    if entry.ctm_overlay_active {
        let overlays = resolve_model_face_overlays(
            mf,
            resolved_overlay_tex.as_deref(),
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
        }
        for (layer_idx, overlay_shading) in overlays.into_iter().enumerate() {
            let (ov_tint_data, ov_corner_tints) = sample_quad_corner_biome_tints(
                neighbors.padded.biome_data.as_deref(),
                lx,
                ly,
                lz,
                &corner_offsets,
                overlay_shading.tint_data,
                overlay_shading.tint_color,
                config.colormaps.as_deref(),
                config.smooth_biome_blend,
            );
            let eps = 0.0005 * (layer_idx + 1) as f32;
            emit_baked_face(
                mesh,
                face,
                wx + plant_offset.x + face.normal.x * eps,
                wy + plant_offset.y + face.normal.y * eps,
                wz + plant_offset.z + face.normal.z * eps,
                ao_brightness,
                config,
                collector,
                &overlay_shading,
                ov_tint_data,
                ov_corner_tints,
                neighbors.block_pos,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_obj_faces(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    tri_ctx: &mut Option<(MeshData, FaceAttributesCollector)>,
    config: &MesherConfig,
    neighbors: &PaddedNeighborView<'_>,
    entry: &ResolvedPaletteEntry,
    params: &VoxelEmitParams<'_>,
    obj_faces: &[PreResolvedObjFace],
) {
    let [lx, ly, lz] = params.local_coords;
    let [wx, wy, wz] = params.world_coords;
    let plant_offset = params.plant_offset;

    for of in obj_faces {
        let n_verts = of.face.vertices.len();
        if n_verts < 3 {
            continue;
        }
        let ao_brightness = neighbors.compute_face_ao(
            of.face.direction,
            false,
            config.enable_ao && !entry.is_emissive,
        );

        if n_verts == 4 {
            let v4 = [
                of.face.vertices[0],
                of.face.vertices[1],
                of.face.vertices[2],
                of.face.vertices[3],
            ];
            let corner_offsets = quad_corner_offsets(&v4);
            let (final_tint_data, corner_tint_colors) = sample_quad_corner_biome_tints(
                neighbors.padded.biome_data.as_deref(),
                lx,
                ly,
                lz,
                &corner_offsets,
                of.pre.tint_data,
                of.pre.tint_color,
                config.colormaps.as_deref(),
                config.smooth_biome_blend,
            );
            emit_obj_quad_face(
                mesh,
                of,
                wx + plant_offset.x,
                wy + plant_offset.y,
                wz + plant_offset.z,
                ao_brightness,
                config,
                collector,
                final_tint_data,
                corner_tint_colors,
                neighbors.block_pos,
            );
        } else {
            let v4 = [
                of.face.vertices[0],
                of.face.vertices[1],
                of.face.vertices[2],
                of.face.vertices[2],
            ];
            let corner_offsets = quad_corner_offsets(&v4);
            let (final_tint_data, corner_tint_colors) = sample_quad_corner_biome_tints(
                neighbors.padded.biome_data.as_deref(),
                lx,
                ly,
                lz,
                &corner_offsets,
                of.pre.tint_data,
                of.pre.tint_color,
                config.colormaps.as_deref(),
                config.smooth_biome_blend,
            );
            let corner_tint_3 = [
                corner_tint_colors[0],
                corner_tint_colors[1],
                corner_tint_colors[2],
            ];
            let ao_mean =
                (ao_brightness[0] + ao_brightness[1] + ao_brightness[2] + ao_brightness[3]) * 0.25;
            let (tri_mesh, tri_collector) = tri_ctx.get_or_insert_with(|| {
                let mut m = MeshData::with_capacity(512, 512, 256);
                m.uv_layout = UvLayout::PerLoop;
                m.colors = Some(Vec::with_capacity(512));
                (m, FaceAttributesCollector::with_capacity(256))
            });
            emit_obj_tri_faces(
                tri_mesh,
                of,
                wx + plant_offset.x,
                wy + plant_offset.y,
                wz + plant_offset.z,
                ao_mean,
                config,
                tri_collector,
                final_tint_data,
                corner_tint_3,
                neighbors.block_pos,
            );
        }
    }
}
