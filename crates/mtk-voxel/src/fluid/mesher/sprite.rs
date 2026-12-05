use glam::Vec3;
use mtk_core::{Direction, MeshData, UvLayout};
use mtk_texture::AtlasAddressMap;

use super::FluidType;
use crate::types::MesherConfig;

pub(super) struct FluidSpriteInfo {
    pub(super) name: String,
    pub(super) chunk_id: u16,
    pub(super) uv_bounds: [f32; 4],
    pub(super) anim_timing: [f32; 3],
    pub(super) anim_frame_size: [f32; 3],
}

pub(super) fn resolve_fluid_sprite(
    sprite_name: &str,
    config: &MesherConfig,
    atlas: &AtlasAddressMap,
) -> Option<FluidSpriteInfo> {
    let (res, mut sp) = mtk_material::MaterialResolver::resolve(
        sprite_name,
        config.custom_aliases.as_deref(),
        atlas,
    )?;
    if config.enable_animated_textures {
        if let Some(anim_sp) = crate::mesher::shading::lookup_animated_from_cache(
            &res.as_string(),
            config.custom_aliases.as_deref(),
            atlas,
        )
        .or_else(|| {
            crate::mesher::shading::lookup_animated_from_cache(
                sprite_name,
                config.custom_aliases.as_deref(),
                atlas,
            )
        }) {
            sp = anim_sp;
        }
    } else if sp.is_animated {
        if let Some(static_sp) = atlas
            .lookup_static(&res)
            .or_else(|| atlas.lookup_static_str(sprite_name))
        {
            sp = static_sp;
        }
    }
    let (anim_timing, anim_frame_size) = crate::mesher::shading::extract_anim_metrics(Some(sp));
    Some(FluidSpriteInfo {
        name: res.as_string(),
        chunk_id: sp.chunk_id,
        uv_bounds: sp.frame_0_uv_bounds,
        anim_timing,
        anim_frame_size,
    })
}

pub(super) fn resolve_fluid_sprites(
    fluid_type: FluidType,
    config: &MesherConfig,
) -> (Option<FluidSpriteInfo>, Option<FluidSpriteInfo>) {
    let Some(atlas) = &config.atlas_address_map else {
        return (None, None);
    };
    let (still_name, flow_name) = match fluid_type {
        FluidType::Water => ("block/water_still", "block/water_flow"),
        FluidType::Lava => ("block/lava_still", "block/lava_flow"),
    };
    (
        resolve_fluid_sprite(still_name, config, atlas),
        resolve_fluid_sprite(flow_name, config, atlas),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_fluid_quad(
    mesh: &mut MeshData,
    block_coords: [i32; 3],
    fluid_type: FluidType,
    config: &MesherConfig,
    material_slot: u16,
    still_sprite: Option<&FluidSpriteInfo>,
    flow_sprite: Option<&FluidSpriteInfo>,
    collector: &mut Option<&mut crate::mesher::FaceAttributesCollector>,
    tint_color: Option<[f32; 4]>,
    greedy_ctx: &mut Option<(
        (usize, usize, usize),
        &mut crate::mesher::greedy_fluid::FluidGreedyAccumulator,
    )>,
    dir: Direction,
    flat_top_height: Option<f32>,
    verts: [Vec3; 4],
    raw_uvs: [[f32; 2]; 4],
    norm: Vec3,
    face_flowing: bool,
) {
    let target_sprite = if face_flowing {
        flow_sprite.or(still_sprite)
    } else {
        still_sprite.or(flow_sprite)
    };

    let (final_mat_slot, uvs, chunk_id, source_key, anim_timing, anim_frame_size) =
        if let Some(info) = target_sprite {
            let [u_min, v_min, u_max, v_max] = info.uv_bounds;
            let u_span = u_max - u_min;
            let v_span = v_max - v_min;
            let mapped = raw_uvs.map(|uv| [u_min + uv[0] * u_span, v_min + (1.0 - uv[1]) * v_span]);
            (
                info.chunk_id,
                mapped,
                info.chunk_id as i32,
                info.name.as_str(),
                info.anim_timing,
                info.anim_frame_size,
            )
        } else {
            let default_name = match (fluid_type, face_flowing) {
                (FluidType::Water, true) => "minecraft:block/water_flow",
                (FluidType::Water, false) => "minecraft:block/water_still",
                (FluidType::Lava, true) => "minecraft:block/lava_flow",
                (FluidType::Lava, false) => "minecraft:block/lava_still",
            };
            let mapped_fallback = raw_uvs.map(|uv| [uv[0], 1.0 - uv[1]]);
            (
                material_slot,
                mapped_fallback,
                0,
                default_name,
                [1.0, 1.0, 0.0],
                [16.0, 16.0, 0.0],
            )
        };

    let tint_index = if fluid_type == FluidType::Water {
        0
    } else {
        -1
    };
    let fluid_color = if fluid_type == FluidType::Water {
        tint_color.unwrap_or([0.24, 0.44, 0.99, 1.0])
    } else {
        [0.95, 0.45, 0.05, 1.0]
    };
    let (f_tint_data, f_tint_color) = if fluid_type == FluidType::Water {
        (
            [1.0, 1.0, 1.0, 3.0],
            tint_color.unwrap_or([0.24, 0.44, 0.99, 1.0]),
        )
    } else {
        ([1.0, 1.0, 0.0, 0.0], [1.0, 1.0, 1.0, 1.0])
    };

    if let (Some(top_h), Some(((lx, ly, lz), acc)), Some(col)) =
        (flat_top_height, greedy_ctx.as_mut(), collector.as_mut())
    {
        if acc.try_insert(
            dir,
            *lx,
            *ly,
            *lz,
            glam::IVec3::from_array(block_coords),
            top_h,
            uvs,
            source_key,
            chunk_id,
            final_mat_slot,
            tint_index,
            f_tint_data,
            f_tint_color,
            fluid_color,
            anim_timing,
            anim_frame_size,
            col,
        ) {
            return;
        }
    }

    let base_idx = mesh.positions.len() as u32;
    let norm_transformed = config.transform_direction(norm);
    let n = [norm_transformed.x, norm_transformed.y, norm_transformed.z];

    mesh.uv_layout = UvLayout::PerLoop;
    for i in 0..4 {
        let p = config.transform_position(verts[i]);
        mesh.positions.push([p.x, p.y, p.z]);
        mesh.normals.push(n);
        mesh.uvs.push(uvs[i]);
    }

    mesh.quad_indices
        .get_or_insert_with(Vec::new)
        .extend_from_slice(&[base_idx, base_idx + 1, base_idx + 2, base_idx + 3]);

    mesh.indices.push(base_idx);
    mesh.indices.push(base_idx + 1);
    mesh.indices.push(base_idx + 2);

    mesh.indices.push(base_idx);
    mesh.indices.push(base_idx + 2);
    mesh.indices.push(base_idx + 3);

    mesh.face_materials.push(final_mat_slot);
    mesh.face_tint_indices.push(tint_index);

    mesh.colors
        .get_or_insert_with(Vec::new)
        .extend_from_slice(&[fluid_color; 4]);

    if let Some(col) = collector.as_mut() {
        col.ao_values.extend_from_slice(&[1.0, 1.0, 1.0, 1.0]);
        col.push_face(
            source_key,
            chunk_id,
            [1.0, 1.0, 0.0, 0.0],
            f_tint_data,
            [f_tint_color; 4],
            glam::IVec3::from_array(block_coords),
            anim_timing,
            anim_frame_size,
        );
    }
}
