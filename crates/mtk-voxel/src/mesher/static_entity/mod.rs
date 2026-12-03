//! Unified static entity and displayed-item meshing (`painting`, `item_frame`, `shelf`)
//! inside `mtk-voxel`.
//!
//! Emits static entities and displayed items through the exact same `FaceAttributesCollector`,
//! atlas UV remapping, biome/item tinting, and `MeshData` pipeline as regular blocks, using
//! `Affine3A` transforms translated 1:1 from vanilla `PaintingRenderer`, `ItemFrameRenderer`,
//! `ShelfRenderer`, and `ItemTransform.apply`.

mod item_frame;
mod painting;
mod shelf;
mod transformed_blocks;

use std::borrow::Cow;

use glam::{Affine3A, EulerRot, IVec3, Quat, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::{
    BuiltinModelRegistry, FramedItemData, ItemDisplayContext, ItemTransforms, ModelTransform,
    StaticEntityKind,
};

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::emitter::emit_baked_face_transformed;
use crate::mesher::shading::{
    resolve_palette_meshing_data_for_state, sample_quad_corner_biome_tints, ModelSource,
    PaletteMeshingData, PreResolvedModelFace, ResolvedFaceShading,
};
use crate::storage::PaddedVoxelArray;
use crate::types::MesherConfig;

pub(crate) use shelf::emit_section_shelf_items;
pub(crate) use transformed_blocks::emit_section_transformed_blocks;

/// Emits all static entities anchored inside `padded` into `mesh` and `collector`.
pub(crate) fn emit_section_static_entities<'a, F>(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    padded: &PaddedVoxelArray,
    get_model_source: &mut F,
    config: &MesherConfig,
) where
    F: FnMut(&str) -> ModelSource<'a>,
{
    for entity in &padded.static_entities {
        match &entity.kind {
            StaticEntityKind::Painting { variant } => {
                painting::emit_painting(mesh, collector, entity, variant, config);
            }
            StaticEntityKind::ItemFrame {
                glowing,
                invisible,
                item_rotation,
                item,
                ..
            } => {
                item_frame::emit_item_frame(
                    mesh,
                    collector,
                    padded,
                    entity,
                    *glowing,
                    *invisible,
                    *item_rotation,
                    item.as_ref(),
                    get_model_source,
                    config,
                );
            }
        }
    }
}

/// Computes `Direction::get2DDataValue()` (South=0, West=1, North=2, East=3).
#[inline]
pub(super) fn direction_2d_index(dir: Direction) -> f32 {
    match dir {
        Direction::South => 0.0,
        Direction::West => 1.0,
        Direction::North => 2.0,
        Direction::East => 3.0,
        _ => 0.0,
    }
}

/// Computes `Direction::toYRot()` in degrees (South=0, West=90, North=180, East=270).
#[inline]
pub(super) fn direction_y_rot_deg(dir: Direction) -> f32 {
    direction_2d_index(dir) * 90.0
}

/// Computes `Direction::getCounterClockWise()` for horizontal facings.
#[inline]
pub(super) fn direction_ccw(dir: Direction) -> Direction {
    match dir {
        Direction::North => Direction::West,
        Direction::West => Direction::South,
        Direction::South => Direction::East,
        Direction::East => Direction::North,
        other => other,
    }
}

#[inline]
pub(super) fn direction_vec3(dir: Direction) -> Vec3 {
    let off = dir.offset();
    Vec3::new(off.x as f32, off.y as f32, off.z as f32)
}

/// Composes Mojang's `ItemTransform.apply(false, pose)` into an `Affine3A`.
#[inline]
pub(super) fn item_apply_affine(transform: ModelTransform) -> Affine3A {
    let rot = Quat::from_euler(
        EulerRot::XYZ,
        transform.rotation[0].to_radians(),
        transform.rotation[1].to_radians(),
        transform.rotation[2].to_radians(),
    );
    Affine3A::from_translation(Vec3::from(transform.translation))
        * Affine3A::from_quat(rot)
        * Affine3A::from_scale(Vec3::from(transform.scale))
        * Affine3A::from_translation(Vec3::splat(-0.5))
}

/// Extracts a specific display slot (`fixed`, `on_shelf`, ...) from a resolved `ModelSource`.
#[inline]
pub(super) fn extract_display_transform(
    source: &ModelSource<'_>,
    select: impl FnOnce(&ItemTransforms) -> Option<ModelTransform>,
) -> Option<ModelTransform> {
    let model = match source {
        ModelSource::Single(m) => Some(*m),
        ModelSource::OwnedSingle(m) => Some(m.as_ref()),
        ModelSource::Variant(g) => Some(g.select_primary()),
        ModelSource::OwnedVariant(g) => Some(g.select_primary()),
        ModelSource::None => None,
    };
    model.and_then(|m| select(&m.transforms))
}

#[inline]
fn extract_item_selector<'a>(
    source: &'a ModelSource<'a>,
) -> Option<&'a mtk_model::ItemModelSelector> {
    let model = match source {
        ModelSource::Single(m) => Some(*m),
        ModelSource::OwnedSingle(m) => Some(m.as_ref()),
        ModelSource::Variant(g) => Some(g.select_primary()),
        ModelSource::OwnedVariant(g) => Some(g.select_primary()),
        ModelSource::None => None,
    };
    model.and_then(|m| m.item_selector.as_ref())
}

/// Returns `true` when `m_data` contains at least one concrete face to emit.
#[inline]
pub(super) fn has_meshing_faces(m_data: &PaletteMeshingData) -> bool {
    match m_data {
        PaletteMeshingData::Model {
            culled_faces,
            unculled_faces,
            ..
        } => !unculled_faces.is_empty() || culled_faces.iter().any(|bucket| !bucket.is_empty()),
        PaletteMeshingData::VariantModel { variants, .. } => variants.first().is_some_and(|v| {
            !v.unculled_faces.is_empty() || v.culled_faces.iter().any(|bucket| !bucket.is_empty())
        }),
        PaletteMeshingData::UnitCube { .. } | PaletteMeshingData::Empty => false,
    }
}

/// Resolves a displayed `FramedItemData` (used by both `ItemFrame` and `Shelf`) into its
/// `(ModelTransform, PaletteMeshingData)` pair, honoring:
/// 1. Explicit `minecraft:item_model` overrides (`framed.item_model_key()`);
/// 2. Data-driven 1.21.4+ `ItemModelSelector` trees (`block_state`, `display_context`,
///    `trim_material`, `custom_model_data`, `has_component`);
/// 3. Embedded block-entity overrides (player head skins, banner patterns, decorated pot sherds)
///    and stateful block overrides (`copper_golem_pose`, etc.) through `BakedModelDatabase` and
///    `BuiltinModelRegistry`.
pub(super) fn resolve_framed_item_meshing_data<'a, F>(
    framed: &FramedItemData,
    get_model_source: &mut F,
    context: ItemDisplayContext,
    config: &MesherConfig,
) -> Option<(ModelTransform, PaletteMeshingData)>
where
    F: FnMut(&str) -> ModelSource<'a>,
{
    let item_model_key = framed.item_model_key();
    let item_source = get_model_source(&item_model_key);
    let fallback_block_source = if matches!(item_source, ModelSource::None) {
        get_model_source(&framed.item_id)
    } else {
        ModelSource::None
    };
    let primary_source = if !matches!(item_source, ModelSource::None) {
        &item_source
    } else {
        &fallback_block_source
    };

    let base_transform = extract_display_transform(primary_source, |t| t.get(context));
    let display_transform = base_transform.unwrap_or_default();

    // 1. Declarative 1.21.4+ `items/*.json` selector evaluation (handles `light[level=0..15]`,
    //    `bee_nest[honey_level=5]`, armor trims, `display_context`, `custom_model_data`, etc.).
    if let Some(selector) = extract_item_selector(primary_source) {
        if let Some(target_key) = selector.evaluate(framed, context) {
            if target_key != item_model_key {
                let target_source = get_model_source(target_key);
                if !matches!(target_source, ModelSource::None) {
                    let target_tf = extract_display_transform(&target_source, |t| t.get(context))
                        .or(base_transform)
                        .unwrap_or_default();
                    let m_data =
                        resolve_palette_meshing_data_for_state(target_key, &target_source, config);
                    if has_meshing_faces(&m_data) {
                        return Some((target_tf, m_data));
                    }
                }
            }
        }
    }

    // 2. Unified block-entity / block-state override path (skulls, banners, decorated pots,
    //    copper golem statues, and stateful vanilla/modded blocks without an item selector).
    if framed.block_entity.is_some() || !framed.block_state_properties.is_empty() {
        let display_state = framed.display_block_state();

        if let Some(ref inner_be) = framed.block_entity {
            if let Some(baked_be) =
                BuiltinModelRegistry::bake_block_entity(&display_state, Some(inner_be))
            {
                let be_source = ModelSource::Single(&baked_be);
                let m_data =
                    resolve_palette_meshing_data_for_state(&display_state, &be_source, config);
                return Some((display_transform, m_data));
            }
        } else {
            let state_source = get_model_source(&display_state);
            if !matches!(state_source, ModelSource::None) {
                let m_data =
                    resolve_palette_meshing_data_for_state(&display_state, &state_source, config);
                if has_meshing_faces(&m_data) {
                    return Some((display_transform, m_data));
                }
            }
            if let Some(baked_builtin) =
                BuiltinModelRegistry::bake_block_entity(&display_state, None)
            {
                let builtin_source = ModelSource::Single(&baked_builtin);
                let m_data =
                    resolve_palette_meshing_data_for_state(&display_state, &builtin_source, config);
                return Some((display_transform, m_data));
            }
        }
    }

    if matches!(primary_source, ModelSource::None) {
        return None;
    }

    let m_data = resolve_palette_meshing_data_for_state(&framed.item_id, primary_source, config);
    Some((display_transform, m_data))
}

#[inline]
pub(super) fn rgb_u32_to_linear_rgba(rgb: u32) -> [f32; 4] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let buf = [
        HEX[((rgb >> 20) & 0xF) as usize],
        HEX[((rgb >> 16) & 0xF) as usize],
        HEX[((rgb >> 12) & 0xF) as usize],
        HEX[((rgb >> 8) & 0xF) as usize],
        HEX[((rgb >> 4) & 0xF) as usize],
        HEX[(rgb & 0xF) as usize],
    ];
    let hex = std::str::from_utf8(&buf).unwrap_or("ffffff");
    mtk_material::hex_to_linear_rgba(hex)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_meshing_data_transformed(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    m_data: &PaletteMeshingData,
    transform: Affine3A,
    block_pos: IVec3,
    padded: &PaddedVoxelArray,
    dyed_rgba: Option<[f32; 4]>,
    config: &MesherConfig,
) {
    let lx = (block_pos.x - padded.coord.x * 16).clamp(0, 15) as usize;
    let ly = (block_pos.y - padded.coord.y * 16).clamp(0, 15) as usize;
    let lz = (block_pos.z - padded.coord.z * 16).clamp(0, 15) as usize;

    let emit_face = |mf: &PreResolvedModelFace,
                     mesh: &mut MeshData,
                     collector: &mut FaceAttributesCollector| {
        let shading = ResolvedFaceShading {
            texture_key: Cow::Borrowed(&mf.pre.source_texture_key),
            override_uvs: mf.pre.override_uvs,
            mat_slot: mf.pre.mat_slot,
            chunk_id: mf.pre.chunk_id,
            tint_data: mf.pre.tint_data,
            tint_color: mf.pre.tint_color,
            anim_timing: mf.pre.anim_timing,
            anim_frame_size: mf.pre.anim_frame_size,
            average_color: mf.pre.average_color,
        };

        let (final_tint_data, corner_tint_colors) =
            if let (Some(col), true) = (dyed_rgba, mf.face.tint_index >= 0) {
                ([0.0, 0.0, 1.0, 1.0], [col; 4])
            } else {
                sample_quad_corner_biome_tints(
                    padded.biome_data.as_deref(),
                    lx,
                    ly,
                    lz,
                    &[[0, 0, 0]; 4],
                    shading.tint_data,
                    shading.tint_color,
                    config.colormaps.as_deref(),
                    false,
                )
            };

        emit_baked_face_transformed(
            mesh,
            &mf.face,
            transform,
            [1.0; 4],
            config,
            collector,
            &shading,
            final_tint_data,
            corner_tint_colors,
            block_pos,
        );
    };

    match m_data {
        PaletteMeshingData::Model {
            culled_faces,
            unculled_faces,
            ..
        } => {
            for bucket in culled_faces {
                for mf in bucket {
                    emit_face(mf, mesh, collector);
                }
            }
            for mf in unculled_faces {
                emit_face(mf, mesh, collector);
            }
        }
        PaletteMeshingData::VariantModel { variants, .. } => {
            if let Some(first) = variants.first() {
                for bucket in &first.culled_faces {
                    for mf in bucket {
                        emit_face(mf, mesh, collector);
                    }
                }
                for mf in &first.unculled_faces {
                    emit_face(mf, mesh, collector);
                }
            }
        }
        PaletteMeshingData::UnitCube { .. } | PaletteMeshingData::Empty => {}
    }
}
