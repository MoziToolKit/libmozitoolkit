use glam::{IVec3, Vec2};
use mtk_core::Direction;
use std::borrow::Cow;

use crate::biome::SmoothedBiomeColumn;
use crate::mesher::tint::compute_face_tint;
use crate::types::MesherConfig;

use super::anim::{extract_anim_metrics, lookup_animated_from_cache};
use super::types::{
    CompactSubQuad, PreResolvedFace, PreResolvedModelFace, ResolvedFaceOutput, ResolvedFaceShading,
};

const UNIT_CUBE_IMAGE_UVS: [Vec2; 4] = [
    Vec2::new(0.0, 0.0),
    Vec2::new(0.0, 1.0),
    Vec2::new(1.0, 1.0),
    Vec2::new(1.0, 0.0),
];

/// Builds a `ResolvedFaceShading` for a single resolved CTM tile with optional sprite-sheet
/// `uv_rect` (`[u0, v0, u1, v1]` in top-left image space) and per-corner image-space UVs.
fn build_ctm_tile_shading<'a>(
    tile: &mtk_resource::CtmTileRef,
    image_uvs: [Vec2; 4],
    is_subquad: bool,
    state_str: &str,
    tint_index: i16,
    pre_face: &'a PreResolvedFace,
    config: &MesherConfig,
) -> Option<ResolvedFaceShading<'a>> {
    let [ru0, rv0, ru1, rv1] = tile.uv_rect;
    let ru_span = ru1 - ru0;
    let rv_span = rv1 - rv0;
    let map_img = |uv: Vec2| -> (f32, f32) { (ru0 + uv.x * ru_span, rv0 + uv.y * rv_span) };

    if let Some(atlas) = &config.atlas_address_map {
        let mut atlas_loc = atlas.lookup(&tile.location)?;
        if config.enable_animated_textures {
            if let Some(anim_loc) = lookup_animated_from_cache(
                &tile.location.as_string(),
                config.custom_aliases.as_deref(),
                atlas,
            ) {
                atlas_loc = anim_loc;
            }
        } else if atlas_loc.is_animated {
            if let Some(static_loc) = atlas.lookup_static(&tile.location) {
                atlas_loc = static_loc;
            }
        }
        let base_bounds = if tile.uv_rect != [0.0, 0.0, 1.0, 1.0] {
            atlas_loc.uv_bounds
        } else {
            atlas_loc.frame_0_uv_bounds
        };
        let u_min = base_bounds[0];
        let v_min = base_bounds[1];
        let u_span = base_bounds[2] - u_min;
        let v_span = base_bounds[3] - v_min;
        let remapped = image_uvs.map(|uv| {
            let (su, sv) = map_img(uv);
            Vec2::new(u_min + su * u_span, v_min + (1.0 - sv) * v_span)
        });
        let ctm_key = tile.location.as_string();
        let effective_tint_index = tile.tint_index.map(|i| i as i16).unwrap_or(tint_index);
        let effective_tint_block = tile.tint_block.as_deref().unwrap_or(state_str);
        let (td, tc) = compute_face_tint(
            &ctm_key,
            effective_tint_block,
            effective_tint_index,
            config.biome_resolver.as_deref(),
            config.colormaps.as_deref(),
        );
        let (timing, fsize) = extract_anim_metrics(Some(atlas_loc));
        let avg_col = atlas_loc
            .average_color
            .as_deref()
            .map(mtk_material::hex_to_linear_rgba)
            .unwrap_or(pre_face.average_color);
        Some(ResolvedFaceShading {
            texture_key: Cow::Owned(ctm_key),
            override_uvs: Some(remapped),
            mat_slot: atlas_loc.chunk_id,
            chunk_id: atlas_loc.chunk_id as i32,
            tint_data: td,
            tint_color: tc,
            anim_timing: timing,
            anim_frame_size: fsize,
            average_color: avg_col,
        })
    } else {
        let ctm_key = tile.location.as_string();
        let effective_tint_index = tile.tint_index.map(|i| i as i16).unwrap_or(tint_index);
        let effective_tint_block = tile.tint_block.as_deref().unwrap_or(state_str);
        let (td, tc) = compute_face_tint(
            &ctm_key,
            effective_tint_block,
            effective_tint_index,
            config.biome_resolver.as_deref(),
            config.colormaps.as_deref(),
        );
        let has_subrect = tile.uv_rect != [0.0, 0.0, 1.0, 1.0];
        let override_uvs = if has_subrect || is_subquad {
            Some(image_uvs.map(|uv| {
                let (su, sv) = map_img(uv);
                Vec2::new(su, 1.0 - sv)
            }))
        } else {
            None
        };
        Some(ResolvedFaceShading {
            texture_key: Cow::Owned(ctm_key),
            override_uvs,
            mat_slot: pre_face.mat_slot,
            chunk_id: 0,
            tint_data: td,
            tint_color: tc,
            anim_timing: pre_face.anim_timing,
            anim_frame_size: pre_face.anim_frame_size,
            average_color: pre_face.average_color,
        })
    }
}

#[inline]
fn bilerp_vec2(uv: [Vec2; 4], a: f32, b: f32) -> Vec2 {
    let e0 = uv[0].lerp(uv[1], b);
    let e1 = uv[3].lerp(uv[2], b);
    e0.lerp(e1, a)
}

/// Finds the parameter `t in (0, 1)` where a quad edge pair crosses `0.5` along `u` or `v`.
fn find_axis_mid_split(c0: f32, c1: f32, d0: f32, d1: f32) -> Option<f32> {
    const EPS: f32 = 1e-5;
    let s0 = c0 - 0.5;
    let s1 = c1 - 0.5;
    let r0 = d0 - 0.5;
    let r1 = d1 - 0.5;
    if s0 * s1 < -EPS * EPS && r0 * r1 < -EPS * EPS {
        let t0 = (0.5 - c0) / (c1 - c0);
        let t1 = (0.5 - d0) / (d1 - d0);
        let t = ((t0 + t1) * 0.5).clamp(EPS, 1.0 - EPS);
        Some(t)
    } else {
        None
    }
}

/// Builds a fallback `ResolvedFaceShading` for a `<skip>` quadrant using the base `pre_face`
/// texture remapped onto the sub-quad's UV slice.
fn build_base_subquad_shading<'a>(
    sub_uv: [Vec2; 4],
    pre_face: &'a PreResolvedFace,
    config: &MesherConfig,
) -> ResolvedFaceShading<'a> {
    let override_uvs = if let Some(atlas) = &config.atlas_address_map {
        mtk_resource::ResourceLocation::parse(&pre_face.source_texture_key)
            .ok()
            .and_then(|loc| atlas.lookup(&loc))
            .map(|atlas_loc| {
                let b = atlas_loc.frame_0_uv_bounds;
                let u_span = b[2] - b[0];
                let v_span = b[3] - b[1];
                sub_uv.map(|uv| Vec2::new(b[0] + uv.x * u_span, b[1] + (1.0 - uv.y) * v_span))
            })
            .or(pre_face.override_uvs)
    } else {
        Some(sub_uv.map(|uv| Vec2::new(uv.x, 1.0 - uv.y)))
    };

    ResolvedFaceShading {
        texture_key: Cow::Borrowed(pre_face.source_texture_key.as_str()),
        override_uvs,
        mat_slot: pre_face.mat_slot,
        chunk_id: pre_face.chunk_id,
        tint_data: pre_face.tint_data,
        tint_color: pre_face.tint_color,
        anim_timing: pre_face.anim_timing,
        anim_frame_size: pre_face.anim_frame_size,
        average_color: pre_face.average_color,
    }
}

/// Resolves a `CtmResolvedFace` (`Single` or 4-quadrant `Quadrants`) into `ResolvedFaceOutput`,
/// clipping `Quadrants` only along the sprite's `u=0.5` / `v=0.5` center lines (Continuity
/// `CompactCtmQuadProcessor` parity for slabs, stairs, partial and rotated UVs).
fn resolve_ctm_face_output<'a>(
    resolved: &mtk_resource::CtmResolvedFace,
    face_image_uvs: [Vec2; 4],
    state_str: &str,
    tint_index: i16,
    pre_face: &'a PreResolvedFace,
    config: &MesherConfig,
) -> Option<ResolvedFaceOutput<'a>> {
    match resolved {
        mtk_resource::CtmResolvedFace::Single(tile) => build_ctm_tile_shading(
            tile,
            face_image_uvs,
            false,
            state_str,
            tint_index,
            pre_face,
            config,
        )
        .map(ResolvedFaceOutput::Single),
        mtk_resource::CtmResolvedFace::Quadrants(quads) => {
            let [u0, u1, u2, u3] = face_image_uvs;
            // `a` runs along 0->3 and 1->2; `b` runs along 0->1 and 3->2.
            let a_split = find_axis_mid_split(u0.x, u3.x, u1.x, u2.x)
                .or_else(|| find_axis_mid_split(u0.y, u3.y, u1.y, u2.y));
            let b_split = find_axis_mid_split(u0.y, u1.y, u3.y, u2.y)
                .or_else(|| find_axis_mid_split(u0.x, u1.x, u3.x, u2.x));

            let a_segs: &[(f32, f32)] = match a_split {
                Some(t) => &[(0.0, t), (t, 1.0)],
                None => &[(0.0, 1.0)],
            };
            let b_segs: &[(f32, f32)] = match b_split {
                Some(t) => &[(0.0, t), (t, 1.0)],
                None => &[(0.0, 1.0)],
            };

            let mut cells: Vec<([[f32; 2]; 4], [Vec2; 4], usize)> =
                Vec::with_capacity(a_segs.len() * b_segs.len());
            for &(a0, a1) in a_segs {
                for &(b0, b1) in b_segs {
                    let bary = [[a0, b0], [a0, b1], [a1, b1], [a1, b0]];
                    let sub_uv = [
                        bilerp_vec2(face_image_uvs, a0, b0),
                        bilerp_vec2(face_image_uvs, a0, b1),
                        bilerp_vec2(face_image_uvs, a1, b1),
                        bilerp_vec2(face_image_uvs, a1, b0),
                    ];
                    let centroid = (sub_uv[0] + sub_uv[1] + sub_uv[2] + sub_uv[3]) * 0.25;
                    let q_idx =
                        (if centroid.y >= 0.5 { 2 } else { 0 }) + usize::from(centroid.x >= 0.5);
                    cells.push((bary, sub_uv, q_idx));
                }
            }

            // Collapse to a single quad if all covered sub-regions pick the exact same tile.
            let first_tile = &quads[cells[0].2];
            if cells.iter().all(|(_, _, q)| &quads[*q] == first_tile) {
                return match first_tile {
                    Some(tile) => build_ctm_tile_shading(
                        tile,
                        face_image_uvs,
                        false,
                        state_str,
                        tint_index,
                        pre_face,
                        config,
                    )
                    .map(ResolvedFaceOutput::Single),
                    None => None,
                };
            }

            let mut out = Vec::with_capacity(cells.len());
            for (bary, sub_uv, q_idx) in cells {
                let shading = match &quads[q_idx] {
                    Some(tile) => build_ctm_tile_shading(
                        tile, sub_uv, true, state_str, tint_index, pre_face, config,
                    )?,
                    None => build_base_subquad_shading(sub_uv, pre_face, config),
                };
                out.push(CompactSubQuad { bary, shading });
            }
            Some(ResolvedFaceOutput::SubQuads(out))
        }
    }
}

/// Dynamically resolves CTM overrides for a BakedModel face, falling back to pre-resolved shading.
#[allow(clippy::too_many_arguments)]
pub fn resolve_model_face_shading<'a, 'b, F>(
    mf: &'a PreResolvedModelFace,
    state_str: &str,
    block_pos: IVec3,
    biome: Option<&str>,
    config: &MesherConfig,
    ctm_active: bool,
    get_neighbor_state: F,
    get_neighbor_tile: Option<mtk_resource::NeighborTileLookup<'_>>,
) -> ResolvedFaceOutput<'a>
where
    F: Fn(IVec3) -> Option<&'b str>,
{
    let face = &mf.face;
    let pre_face = &mf.pre;
    let face_dir = face.direction;

    if let Some(solver) = config.ctm_solver.as_ref().filter(|_| ctm_active) {
        let base_loc = if !face.texture.is_empty() {
            mtk_resource::ResourceLocation::parse(&face.texture).ok()
        } else {
            None
        };
        let tangents =
            mtk_core::derive_quad_face_tangents(&face.vertices, &face.uvs, face_dir, true);
        if let Some(resolved) = solver.resolve_face_with_tangents(
            state_str,
            face_dir,
            tangents,
            block_pos,
            base_loc.as_ref(),
            biome,
            get_neighbor_state,
            get_neighbor_tile,
        ) {
            if let Some(output) = resolve_ctm_face_output(
                &resolved,
                face.uvs,
                state_str,
                face.tint_index,
                pre_face,
                config,
            ) {
                return output;
            }
        }
    }

    ResolvedFaceOutput::Single(ResolvedFaceShading {
        texture_key: Cow::Borrowed(pre_face.source_texture_key.as_str()),
        override_uvs: pre_face.override_uvs,
        mat_slot: pre_face.mat_slot,
        chunk_id: pre_face.chunk_id,
        tint_data: pre_face.tint_data,
        tint_color: pre_face.tint_color,
        anim_timing: pre_face.anim_timing,
        anim_frame_size: pre_face.anim_frame_size,
        average_color: pre_face.average_color,
    })
}

/// Dynamically resolves CTM overrides for a unit cube face, falling back to pre-resolved shading.
#[allow(clippy::too_many_arguments)]
pub fn resolve_unit_cube_face_shading<'a, 'b, F>(
    pre_face: &'a PreResolvedFace,
    dir: Direction,
    state_str: &str,
    block_pos: IVec3,
    biome: Option<&str>,
    config: &MesherConfig,
    ctm_active: bool,
    get_neighbor_state: F,
    get_neighbor_tile: Option<mtk_resource::NeighborTileLookup<'_>>,
) -> ResolvedFaceOutput<'a>
where
    F: Fn(IVec3) -> Option<&'b str>,
{
    if let Some(solver) = config.ctm_solver.as_ref().filter(|_| ctm_active) {
        let block_name = mtk_resource::extract_block_name(state_str);
        let clean_block = block_name.strip_prefix("minecraft:").unwrap_or(block_name);
        let mut path = String::with_capacity(6 + clean_block.len());
        path.push_str("block/");
        path.push_str(clean_block);
        let base_loc = mtk_resource::ResourceLocation::new("minecraft", path);
        if let Some(resolved) = solver.resolve_face_with_tangents(
            state_str,
            dir,
            dir.canonical_face_tangents(),
            block_pos,
            Some(&base_loc),
            biome,
            get_neighbor_state,
            get_neighbor_tile,
        ) {
            if let Some(output) = resolve_ctm_face_output(
                &resolved,
                UNIT_CUBE_IMAGE_UVS,
                state_str,
                -1,
                pre_face,
                config,
            ) {
                return output;
            }
        }
    }

    ResolvedFaceOutput::Single(ResolvedFaceShading {
        texture_key: Cow::Borrowed(pre_face.source_texture_key.as_str()),
        override_uvs: pre_face.override_uvs,
        mat_slot: pre_face.mat_slot,
        chunk_id: pre_face.chunk_id,
        tint_data: pre_face.tint_data,
        tint_color: pre_face.tint_color,
        anim_timing: pre_face.anim_timing,
        anim_frame_size: pre_face.anim_frame_size,
        average_color: pre_face.average_color,
    })
}

/// Resolves any Continuity overlay CTM layers (`method=overlay`, `overlay_*`) to emit on top of
/// a BakedModel face.
#[allow(clippy::too_many_arguments)]
pub fn resolve_model_face_overlays<'a, 'b, F>(
    mf: &'a PreResolvedModelFace,
    resolved_texture_key: Option<&str>,
    state_str: &str,
    block_pos: IVec3,
    biome: Option<&str>,
    config: &MesherConfig,
    ctm_active: bool,
    get_neighbor_state: F,
    get_neighbor_tile: Option<mtk_resource::NeighborTileLookup<'_>>,
    get_neighbor_solid: Option<mtk_resource::NeighborSolidLookup<'_>>,
) -> Vec<ResolvedFaceShading<'a>>
where
    F: Fn(IVec3) -> Option<&'b str>,
{
    let Some(solver) = config.ctm_solver.as_ref().filter(|_| ctm_active) else {
        return Vec::new();
    };
    let face = &mf.face;
    let effective_tex = resolved_texture_key
        .filter(|s| !s.is_empty())
        .unwrap_or(face.texture.as_str());
    let base_loc = if !effective_tex.is_empty() {
        mtk_resource::ResourceLocation::parse(effective_tex).ok()
    } else {
        None
    };
    let tangents =
        mtk_core::derive_quad_face_tangents(&face.vertices, &face.uvs, face.direction, true);
    let tiles = solver.resolve_overlays_with_tangents(
        state_str,
        face.direction,
        tangents,
        block_pos,
        base_loc.as_ref(),
        biome,
        get_neighbor_state,
        get_neighbor_tile,
        get_neighbor_solid,
    );
    tiles
        .iter()
        .filter_map(|tile| {
            build_ctm_tile_shading(tile, face.uvs, false, state_str, -1, &mf.pre, config)
        })
        .collect()
}

/// Resolves any Continuity overlay CTM layers (`method=overlay`, `overlay_*`) to emit on top of
/// a unit-cube face.
#[allow(clippy::too_many_arguments)]
pub fn resolve_unit_cube_face_overlays<'a, 'b, F>(
    pre_face: &'a PreResolvedFace,
    resolved_texture_key: Option<&str>,
    dir: Direction,
    state_str: &str,
    block_pos: IVec3,
    biome: Option<&str>,
    config: &MesherConfig,
    ctm_active: bool,
    get_neighbor_state: F,
    get_neighbor_tile: Option<mtk_resource::NeighborTileLookup<'_>>,
    get_neighbor_solid: Option<mtk_resource::NeighborSolidLookup<'_>>,
) -> Vec<ResolvedFaceShading<'a>>
where
    F: Fn(IVec3) -> Option<&'b str>,
{
    let Some(solver) = config.ctm_solver.as_ref().filter(|_| ctm_active) else {
        return Vec::new();
    };
    let base_loc = resolved_texture_key
        .filter(|s| !s.is_empty())
        .and_then(|s| mtk_resource::ResourceLocation::parse(s).ok())
        .unwrap_or_else(|| {
            let block_name = mtk_resource::extract_block_name(state_str);
            let clean_block = block_name.strip_prefix("minecraft:").unwrap_or(block_name);
            mtk_resource::ResourceLocation::new("minecraft", format!("block/{clean_block}"))
        });
    let tiles = solver.resolve_overlays_with_tangents(
        state_str,
        dir,
        dir.canonical_face_tangents(),
        block_pos,
        Some(&base_loc),
        biome,
        get_neighbor_state,
        get_neighbor_tile,
        get_neighbor_solid,
    );
    tiles
        .iter()
        .filter_map(|tile| {
            build_ctm_tile_shading(
                tile,
                UNIT_CUBE_IMAGE_UVS,
                false,
                state_str,
                -1,
                pre_face,
                config,
            )
        })
        .collect()
}

/// Samples tint color from a single `SmoothedBiomeColumn` based on the tint type.
#[inline]
pub fn sample_column_tint_color(
    col: &SmoothedBiomeColumn,
    tint_type: u8,
    colormaps: Option<&mtk_material::VanillaColormaps>,
    default_tint_color: [f32; 4],
) -> ([f32; 4], bool) {
    match tint_type {
        mtk_material::TINT_TYPE_GRASS => {
            // Swamp replaces the colour entirely (position-dependent noise), `dark_forest` samples
            // and then transforms. Both are exact colours the host cannot reproduce - it has no
            // modifier logic - so they are reported as overrides and shipped as TINT_TYPE_HARDCODED.
            let modifier = col.grass_color_modifier;
            let is_modifier = modifier != mtk_material::GrassColorModifier::None;
            if modifier.is_swamp() || col.has_custom_grass {
                (col.grass_color, true)
            } else if let Some(cms) = colormaps {
                let sampled = cms.sample_grass_linear_uv(col.colormap_uv[0], col.colormap_uv[1]);
                (modifier.apply_linear(sampled), is_modifier)
            } else {
                (col.grass_color, is_modifier)
            }
        }
        mtk_material::TINT_TYPE_FOLIAGE => {
            if col.has_custom_foliage {
                (col.foliage_color, true)
            } else if let Some(cms) = colormaps {
                (
                    cms.sample_foliage_linear_uv(col.colormap_uv[0], col.colormap_uv[1]),
                    false,
                )
            } else {
                (col.foliage_color, false)
            }
        }
        mtk_material::TINT_TYPE_DRY_FOLIAGE => {
            if col.has_custom_dry_foliage {
                (col.dry_foliage_color, true)
            } else if let Some(cms) = colormaps {
                (
                    cms.sample_dry_foliage_linear_uv(col.colormap_uv[0], col.colormap_uv[1]),
                    false,
                )
            } else {
                (col.dry_foliage_color, false)
            }
        }
        mtk_material::TINT_TYPE_WATER => (col.water_color, false),
        mtk_material::TINT_TYPE_HARDCODED => (default_tint_color, true),
        _ => (default_tint_color, false),
    }
}

/// Samples per-column/3D quart biome tint colors based on face tint configuration.
fn sample_biome_tint(
    biome_data: Option<&[SmoothedBiomeColumn]>,
    lx: usize,
    ly: usize,
    lz: usize,
    mut tint_data: [f32; 4],
    default_tint_color: [f32; 4],
    colormaps: Option<&mtk_material::VanillaColormaps>,
) -> ([f32; 4], [f32; 4]) {
    if tint_data[2] <= 0.0 {
        return (tint_data, default_tint_color);
    }

    if let Some(biome_cols) = biome_data {
        let col_idx = if biome_cols.len() == 1024 {
            let qy = (ly >> 2) & 3;
            (qy << 8) | ((lx & 15) << 4) | (lz & 15)
        } else {
            (lx & 15) * 16 + (lz & 15)
        };
        if col_idx < biome_cols.len() {
            let col = &biome_cols[col_idx];
            let tt = tint_data[3] as u8;
            let (c, has_custom) = sample_column_tint_color(col, tt, colormaps, default_tint_color);
            if has_custom {
                tint_data[3] = mtk_material::TINT_TYPE_HARDCODED as f32;
            }
            (tint_data, c)
        } else {
            (tint_data, default_tint_color)
        }
    } else {
        (tint_data, default_tint_color)
    }
}

/// Samples 4-corner smoothed biome tint colors for a quad face.
///
/// When `smooth_blend` is true, each corner averages the dual-grid neighbor columns
/// around that vertex corner, producing C0 continuous, seamless color transitions across adjacent faces.
/// When `smooth_blend` is false, each corner receives the block's uniform column tint.
pub fn sample_quad_corner_biome_tints(
    biome_data: Option<&[SmoothedBiomeColumn]>,
    lx: usize,
    ly: usize,
    lz: usize,
    corner_offsets: &[[usize; 3]; 4],
    mut tint_data: [f32; 4],
    default_tint_color: [f32; 4],
    colormaps: Option<&mtk_material::VanillaColormaps>,
    smooth_blend: bool,
) -> ([f32; 4], [[f32; 4]; 4]) {
    if tint_data[2] <= 0.0 {
        return (tint_data, [default_tint_color; 4]);
    }
    let Some(biome_cols) = biome_data else {
        return (tint_data, [default_tint_color; 4]);
    };
    let tt = tint_data[3] as u8;
    if tt == mtk_material::TINT_TYPE_HARDCODED {
        return (tint_data, [default_tint_color; 4]);
    }

    if !smooth_blend {
        let (td, single_col) = sample_biome_tint(
            Some(biome_cols),
            lx,
            ly,
            lz,
            tint_data,
            default_tint_color,
            colormaps,
        );
        return (td, [single_col; 4]);
    }

    let is_3d = biome_cols.len() == 1024;
    let mut any_custom = false;
    let mut corners = [[0.0f32; 4]; 4];

    for (k, offset) in corner_offsets.iter().enumerate() {
        let cx = lx + offset[0];
        let cy = ly + offset[1];
        let cz = lz + offset[2];

        // `cy` is a local corner coordinate and can be 16 (ly = 15 plus the +1 corner
        // offset), so this must clamp rather than wrap modulo four.
        let qy = if is_3d { (cy >> 2).min(3) } else { 0 };

        // 4 dual-grid neighbor columns around this vertex corner
        let x0 = cx.saturating_sub(1).min(15);
        let x1 = cx.min(15);
        let z0 = cz.saturating_sub(1).min(15);
        let z1 = cz.min(15);

        let sample_indices = if x0 == x1 && z0 == z1 {
            [(x0, z0), (x0, z0), (x0, z0), (x0, z0)]
        } else if x0 == x1 {
            [(x0, z0), (x0, z1), (x0, z0), (x0, z1)]
        } else if z0 == z1 {
            [(x0, z0), (x1, z0), (x0, z0), (x1, z0)]
        } else {
            [(x0, z0), (x1, z0), (x0, z1), (x1, z1)]
        };

        let num_samples = if x0 == x1 && z0 == z1 {
            1
        } else if x0 == x1 || z0 == z1 {
            2
        } else {
            4
        };

        let mut sum_r = 0.0f32;
        let mut sum_g = 0.0f32;
        let mut sum_b = 0.0f32;
        let mut sum_a = 0.0f32;

        for &(sx, sz) in &sample_indices[..num_samples] {
            let col_idx = if is_3d {
                (qy << 8) | (sx << 4) | sz
            } else {
                sx * 16 + sz
            };
            if col_idx < biome_cols.len() {
                let col = &biome_cols[col_idx];
                let (c, has_cust) =
                    sample_column_tint_color(col, tt, colormaps, default_tint_color);
                if has_cust {
                    any_custom = true;
                }
                sum_r += c[0];
                sum_g += c[1];
                sum_b += c[2];
                sum_a += c[3];
            } else {
                sum_r += default_tint_color[0];
                sum_g += default_tint_color[1];
                sum_b += default_tint_color[2];
                sum_a += default_tint_color[3];
            }
        }

        let inv = 1.0 / (num_samples as f32);
        corners[k] = [sum_r * inv, sum_g * inv, sum_b * inv, sum_a * inv];
    }

    if any_custom {
        tint_data[3] = mtk_material::TINT_TYPE_HARDCODED as f32;
    }

    (tint_data, corners)
}

#[cfg(test)]
#[path = "resolver_tests.rs"]
mod tests;
