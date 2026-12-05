//! Fluid mesh geometry emission (top, bottom, and 4 sides).

mod sprite;

use std::sync::Arc;

use glam::Vec3;
use mtk_core::{Direction, MeshData};
use mtk_cull::{BlockCullMeta, CullCategory, FaceCuller};

use sprite::{emit_fluid_quad, resolve_fluid_sprites};

use crate::fluid::uv::{get_fluid_side_uvs, get_fluid_top_uvs};
use crate::types::MesherConfig;

pub(crate) use super::height::*;

#[inline]
fn resolve_fluid_cull_meta(
    state_str: &str,
    resolved: Option<Arc<BlockCullMeta>>,
    culler: &FaceCuller,
) -> Arc<BlockCullMeta> {
    // Fast path: reuse pre-resolved section palette metadata without acquiring `FaceCuller`'s
    // shared RwLock for pure fluids and non-waterlogged full opaque cubes. Never fast-path
    // `Air` (empty-model blocks like `bubble_column` or `light[waterlogged=true]` overwrite
    // `meta.category = Air`) or `is_waterlogged` blocks (which may have parametric shapes).
    if let Some(ref meta) = resolved {
        if !meta.is_air
            && !meta.is_waterlogged
            && (meta.category == CullCategory::Fluid
                || (meta.category == CullCategory::SolidOpaque && meta.is_full_cube))
        {
            return Arc::clone(meta);
        }
    }
    let fallback = culler.get_meta(state_str, None, None);
    // Preserve vanilla parametric occlusion (e.g. slabs/stairs) when `culler` has a dedicated rule,
    // but let real baked non-cube/OBJ models override the blind `SolidOpaque` fallback for modded blocks.
    if fallback.category == CullCategory::SolidOpaque {
        if let Some(meta) = resolved {
            if meta.has_baked_model && !meta.is_full_cube {
                return meta;
            }
        }
    }
    fallback
}

#[inline]
fn probe_neighbor_fluid_cull_meta<'a, F, M>(
    get_state: &mut F,
    get_meta: &mut M,
    culler: &FaceCuller,
    nx: i32,
    ny: i32,
    nz: i32,
) -> Option<Arc<BlockCullMeta>>
where
    F: FnMut(i32, i32, i32) -> &'a str,
    M: FnMut(i32, i32, i32) -> Option<Arc<BlockCullMeta>>,
{
    let n_state = get_state(nx, ny, nz);
    if !n_state.is_empty() && n_state != "minecraft:air" {
        Some(resolve_fluid_cull_meta(
            n_state,
            get_meta(nx, ny, nz),
            culler,
        ))
    } else {
        None
    }
}

/// Fast early-exit for completely submerged fluid blocks (80-95% of ocean/river voxels):
/// if the block above is the same fluid and all 5 other direct neighbors are either the same
/// fluid or a full-cube opaque block, zero faces can be visible.
fn is_completely_submerged<'a, F, M>(
    get_state: &mut F,
    get_meta: &mut M,
    x: i32,
    y: i32,
    z: i32,
    fluid_type: FluidType,
) -> bool
where
    F: FnMut(i32, i32, i32) -> &'a str,
    M: FnMut(i32, i32, i32) -> Option<Arc<BlockCullMeta>>,
{
    let up_state = get_state(x, y + 1, z);
    if parse_fluid_info(up_state).0 != Some(fluid_type) {
        return false;
    }
    for (nx, ny, nz) in [
        (x, y - 1, z),
        (x, y, z - 1),
        (x, y, z + 1),
        (x - 1, y, z),
        (x + 1, y, z),
    ] {
        let n_state = get_state(nx, ny, nz);
        if parse_fluid_info(n_state).0 == Some(fluid_type) {
            continue;
        }
        let solid_full = get_meta(nx, ny, nz)
            .is_some_and(|m| m.category == CullCategory::SolidOpaque && m.is_full_cube);
        if !solid_full {
            return false;
        }
    }
    true
}

/// Emits complete fluid geometry (top, bottom, and 4 sides) for a block into `MeshData`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_fluid_geometry<'a, F, M>(
    mesh: &mut MeshData,
    x: i32,
    y: i32,
    z: i32,
    wx: f32,
    wy: f32,
    wz: f32,
    state_str: &str,
    mut get_state: F,
    mut get_meta: M,
    culler: &FaceCuller,
    config: &MesherConfig,
    material_slot: u16,
    mut collector: Option<&mut crate::mesher::FaceAttributesCollector>,
    tint_color: Option<[f32; 4]>,
    mut greedy_ctx: Option<(
        (usize, usize, usize),
        &mut crate::mesher::greedy_fluid::FluidGreedyAccumulator,
    )>,
) -> usize
where
    F: FnMut(i32, i32, i32) -> &'a str,
    M: FnMut(i32, i32, i32) -> Option<Arc<BlockCullMeta>>,
{
    let (fluid_type_opt, is_waterlogged, level_int) = parse_fluid_info(state_str);
    let Some(fluid_type) = fluid_type_opt else {
        return 0;
    };

    if is_completely_submerged(&mut get_state, &mut get_meta, x, y, z, fluid_type) {
        return 0;
    }

    let (c_nw, c_ne, c_se, c_sw) =
        calculate_fluid_corner_heights(&mut get_state, x, y, z, fluid_type);
    let own_height = get_fluid_base_height(state_str);
    let (flow_vx, flow_vz, flow_angle) =
        calculate_fluid_flow_vector(&mut get_state, x, y, z, fluid_type, own_height);
    let is_flowing = (level_int > 0 && !is_waterlogged)
        || flow_vx.abs() > 1e-4
        || flow_vz.abs() > 1e-4
        || state_str.contains("flowing_");

    let canonical_fluid_state = match fluid_type {
        FluidType::Water => "minecraft:water[level=0]",
        FluidType::Lava => "minecraft:lava[level=0]",
    };
    let fluid_meta = if !is_waterlogged {
        get_meta(x, y, z)
            .filter(|m| m.category == CullCategory::Fluid)
            .unwrap_or_else(|| culler.get_meta(canonical_fluid_state, None, None))
    } else {
        culler.get_meta(canonical_fluid_state, None, None)
    };
    // Vanilla self-occlusion only matters for the solid host state of waterlogged blocks.
    let self_meta =
        is_waterlogged.then(|| resolve_fluid_cull_meta(state_str, get_meta(x, y, z), culler));

    // Vanilla corner heights used for per-face occlusion:
    // top = min of all four corners, each side = max of its two corners.
    let up_height = c_nw.min(c_sw).min(c_se).min(c_ne);
    let (still_sprite, flow_sprite) = resolve_fluid_sprites(fluid_type, config);

    let mut faces_emitted = 0;

    // 1. TOP FACE (UP)
    let up_meta =
        probe_neighbor_fluid_cull_meta(&mut get_state, &mut get_meta, culler, x, y + 1, z);
    if culler.should_render_fluid_face(
        &fluid_meta,
        self_meta.as_deref(),
        up_meta.as_deref(),
        Direction::Up,
        up_height,
    ) {
        let v_nw = Vec3::new(wx, wy + c_nw, wz);
        let v_sw = Vec3::new(wx, wy + c_sw, wz + 1.0);
        let v_se = Vec3::new(wx + 1.0, wy + c_se, wz + 1.0);
        let v_ne = Vec3::new(wx + 1.0, wy + c_ne, wz);
        let top_flat = ((c_nw - c_ne).abs() < 1e-5
            && (c_nw - c_se).abs() < 1e-5
            && (c_nw - c_sw).abs() < 1e-5)
            .then_some(c_nw);
        let top_uvs = get_fluid_top_uvs(is_flowing, if is_flowing { flow_angle } else { 0.0 });
        emit_fluid_quad(
            mesh,
            [x, y, z],
            fluid_type,
            config,
            material_slot,
            still_sprite.as_ref(),
            flow_sprite.as_ref(),
            &mut collector,
            tint_color,
            &mut greedy_ctx,
            Direction::Up,
            top_flat,
            [v_nw, v_sw, v_se, v_ne],
            top_uvs,
            Vec3::Y,
            is_flowing,
        );
        faces_emitted += 1;
    }

    // 2. BOTTOM FACE (DOWN)
    let down_meta =
        probe_neighbor_fluid_cull_meta(&mut get_state, &mut get_meta, culler, x, y - 1, z);
    if culler.should_render_fluid_face(
        &fluid_meta,
        self_meta.as_deref(),
        down_meta.as_deref(),
        Direction::Down,
        MAX_FLUID_HEIGHT,
    ) {
        let v_sw = Vec3::new(wx, wy, wz + 1.0);
        let v_nw = Vec3::new(wx, wy, wz);
        let v_ne = Vec3::new(wx + 1.0, wy, wz);
        let v_se = Vec3::new(wx + 1.0, wy, wz + 1.0);
        emit_fluid_quad(
            mesh,
            [x, y, z],
            fluid_type,
            config,
            material_slot,
            still_sprite.as_ref(),
            flow_sprite.as_ref(),
            &mut collector,
            tint_color,
            &mut greedy_ctx,
            Direction::Down,
            Some(0.0),
            [v_sw, v_nw, v_ne, v_se],
            get_fluid_top_uvs(false, 0.0),
            -Vec3::Y,
            false,
        );
        faces_emitted += 1;
    }

    // 3. SIDE FACES (North, South, West, East)
    let sides = [
        (
            Direction::North,
            (x, y, z - 1),
            c_ne,
            c_nw,
            Vec3::new(wx + 1.0, wy, wz),
            Vec3::new(wx, wy, wz),
            -Vec3::Z,
        ),
        (
            Direction::South,
            (x, y, z + 1),
            c_sw,
            c_se,
            Vec3::new(wx, wy, wz + 1.0),
            Vec3::new(wx + 1.0, wy, wz + 1.0),
            Vec3::Z,
        ),
        (
            Direction::West,
            (x - 1, y, z),
            c_nw,
            c_sw,
            Vec3::new(wx, wy, wz),
            Vec3::new(wx, wy, wz + 1.0),
            -Vec3::X,
        ),
        (
            Direction::East,
            (x + 1, y, z),
            c_se,
            c_ne,
            Vec3::new(wx + 1.0, wy, wz + 1.0),
            Vec3::new(wx + 1.0, wy, wz),
            Vec3::X,
        ),
    ];

    for (dir, (nx, ny, nz), h_left, h_right, bot_left, bot_right, norm) in sides {
        let neighbor_meta =
            probe_neighbor_fluid_cull_meta(&mut get_state, &mut get_meta, culler, nx, ny, nz);
        if culler.should_render_fluid_face(
            &fluid_meta,
            self_meta.as_deref(),
            neighbor_meta.as_deref(),
            dir,
            h_left.max(h_right),
        ) {
            let top_left = Vec3::new(bot_left.x, wy + h_left, bot_left.z);
            let top_right = Vec3::new(bot_right.x, wy + h_right, bot_right.z);
            let side_flat = ((h_left - h_right).abs() < 1e-5).then_some(h_left);
            emit_fluid_quad(
                mesh,
                [x, y, z],
                fluid_type,
                config,
                material_slot,
                still_sprite.as_ref(),
                flow_sprite.as_ref(),
                &mut collector,
                tint_color,
                &mut greedy_ctx,
                dir,
                side_flat,
                [top_left, bot_left, bot_right, top_right],
                get_fluid_side_uvs(h_left, h_right),
                norm,
                true,
            );
            faces_emitted += 1;
        }
    }

    faces_emitted
}
