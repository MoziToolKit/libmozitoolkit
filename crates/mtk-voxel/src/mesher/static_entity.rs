//! Unified static entity meshing (paintings and item frames) inside `mtk-voxel`.
//!
//! Emits static entities through the exact same `FaceAttributesCollector`, atlas UV remapping,
//! biome/item tinting, and `MeshData` pipeline as regular blocks, using `Affine3A` transforms
//! translated 1:1 from vanilla `PaintingRenderer`, `ItemFrameRenderer`, and `ItemTransform.apply`.

use std::borrow::Cow;

use glam::{Affine3A, EulerRot, IVec3, Quat, Vec2, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::{
    BakedFace, BakedModel, FramedItemData, ModelTransform, StaticEntityData, StaticEntityKind,
};

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::emitter::emit_baked_face_transformed;
use crate::mesher::shading::{
    resolve_palette_meshing_data_for_state, sample_quad_corner_biome_tints, ModelSource,
    PaletteMeshingData, PreResolvedModelFace, ResolvedFaceShading,
};
use crate::storage::PaddedVoxelArray;
use crate::types::MesherConfig;

const PAINTING_HALF_DEPTH: f32 = 0.03125;
const HANGING_WALL_SHIFT: f32 = 0.46875;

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
                emit_painting(mesh, collector, entity, variant, config);
            }
            StaticEntityKind::ItemFrame {
                glowing,
                invisible,
                item_rotation,
                item,
                ..
            } => {
                emit_item_frame(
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
fn direction_2d_index(dir: Direction) -> f32 {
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
fn direction_y_rot_deg(dir: Direction) -> f32 {
    direction_2d_index(dir) * 90.0
}

/// Computes `Direction::getCounterClockWise()` for horizontal facings.
#[inline]
fn direction_ccw(dir: Direction) -> Direction {
    match dir {
        Direction::North => Direction::West,
        Direction::West => Direction::South,
        Direction::South => Direction::East,
        Direction::East => Direction::North,
        other => other,
    }
}

#[inline]
fn direction_vec3(dir: Direction) -> Vec3 {
    let off = dir.offset();
    Vec3::new(off.x as f32, off.y as f32, off.z as f32)
}

/// Computes the exact world-space `Affine3A` base pose for an `ItemFrame` at `block_pos` facing
/// `facing`, matching `ItemFrameRenderer.submit` lines 53-65.
pub(crate) fn item_frame_base_transform(block_pos: [i32; 3], facing: Direction) -> Affine3A {
    let center = Vec3::new(
        block_pos[0] as f32 + 0.5,
        block_pos[1] as f32 + 0.5,
        block_pos[2] as f32 + 0.5,
    );
    let (x_rot_deg, y_rot_deg) = match facing {
        Direction::Up => (-90.0f32, 180.0f32),
        Direction::Down => (90.0f32, 180.0f32),
        horiz => (0.0f32, 180.0f32 - direction_y_rot_deg(horiz)),
    };
    Affine3A::from_translation(center)
        * Affine3A::from_rotation_x(x_rot_deg.to_radians())
        * Affine3A::from_rotation_y(y_rot_deg.to_radians())
}

/// Computes the exact world-space `Affine3A` transform for an item displayed inside an `ItemFrame`,
/// matching `ItemFrameRenderer.submit` (lines 73-93) composed with `ItemTransform.apply(false, pose)`.
pub(crate) fn item_frame_item_transform(
    base_pose: Affine3A,
    invisible: bool,
    item_rotation: u8,
    fixed_transform: ModelTransform,
) -> Affine3A {
    let z_offset = if invisible { 0.5 } else { 0.4375 };
    let rot_z_rad = ((item_rotation & 7) as f32 * 45.0).to_radians();

    let fixed_rot = Quat::from_euler(
        EulerRot::XYZ,
        fixed_transform.rotation[0].to_radians(),
        fixed_transform.rotation[1].to_radians(),
        fixed_transform.rotation[2].to_radians(),
    );

    let item_apply = Affine3A::from_translation(Vec3::from(fixed_transform.translation))
        * Affine3A::from_quat(fixed_rot)
        * Affine3A::from_scale(Vec3::from(fixed_transform.scale))
        * Affine3A::from_translation(Vec3::splat(-0.5));

    base_pose
        * Affine3A::from_translation(Vec3::new(0.0, 0.0, z_offset))
        * Affine3A::from_rotation_z(rot_z_rad)
        * Affine3A::from_scale(Vec3::splat(0.5))
        * item_apply
}

fn item_apply_affine(transform: ModelTransform) -> Affine3A {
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

/// Emits displayed item geometry for all `BlockEntityData::Shelf` blocks inside a section,
/// matching vanilla `ShelfRenderer.submitItem` (1.21.9+ / 26.2).
pub(crate) fn emit_section_shelf_items<'a, F>(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    padded: &PaddedVoxelArray,
    get_model_source: &mut F,
    config: &MesherConfig,
) -> bool
where
    F: FnMut(&str) -> ModelSource<'a>,
{
    let mut emitted_any = false;
    for (&local_idx, be) in &padded.block_entities {
        let mtk_model::BlockEntityData::Shelf {
            align_items_to_bottom,
            items,
        } = be
        else {
            continue;
        };

        let lx = ((local_idx >> 8) & 0xF) as i32;
        let ly = ((local_idx >> 4) & 0xF) as i32;
        let lz = (local_idx & 0xF) as i32;
        let block_pos = IVec3::new(
            padded.coord.x * 16 + lx,
            padded.coord.y * 16 + ly,
            padded.coord.z * 16 + lz,
        );

        let pal_idx =
            padded.get_padded_idx((lx + 1) as usize, (ly + 1) as usize, (lz + 1) as usize) as usize;
        let state_str = padded
            .palette
            .get(pal_idx)
            .map(String::as_str)
            .unwrap_or("");
        let facing = extract_horizontal_facing(state_str);
        let y_rot_rad = match facing {
            Direction::South => 0.0f32,
            Direction::West => -std::f32::consts::FRAC_PI_2,
            Direction::North => std::f32::consts::PI,
            Direction::East => std::f32::consts::FRAC_PI_2,
            _ => std::f32::consts::PI,
        };

        for (slot, maybe_item) in items.iter().enumerate() {
            let Some(framed) = maybe_item.as_ref() else {
                continue;
            };
            let item_model_key = to_item_model_key(&framed.item_id);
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

            let on_shelf_transform = extract_on_shelf_transform(primary_source);
            let item_apply = item_apply_affine(on_shelf_transform);
            let dyed_rgba = framed.dyed_color.map(rgb_u32_to_linear_rgba);

            // Resolve meshing data (builtin block-entity override if skull/banner/pot, else item model).
            let m_data = if let Some(ref inner_be) = framed.block_entity {
                let bake_state = if matches!(inner_be, mtk_model::BlockEntityData::Skull { .. }) {
                    format!("{}[rotation=8]", framed.item_id)
                } else {
                    framed.item_id.clone()
                };
                if let Some(baked_be) =
                    mtk_model::BuiltinModelRegistry::bake_block_entity(&bake_state, inner_be)
                {
                    let be_source = ModelSource::Single(&baked_be);
                    resolve_palette_meshing_data_for_state(&framed.item_id, &be_source, config)
                } else if !matches!(primary_source, ModelSource::None) {
                    resolve_palette_meshing_data_for_state(&framed.item_id, primary_source, config)
                } else {
                    continue;
                }
            } else if !matches!(primary_source, ModelSource::None) {
                resolve_palette_meshing_data_for_state(&framed.item_id, primary_source, config)
            } else {
                continue;
            };

            let (min_y, max_y) = meshing_data_y_bounds(&m_data, item_apply);
            let offset_y = if min_y <= max_y {
                if *align_items_to_bottom {
                    -min_y
                } else {
                    -(min_y + max_y) * 0.5
                }
            } else {
                0.0
            };

            let slot_x = (slot as f32 - 1.0) * 0.3125;
            let slot_y = if *align_items_to_bottom { -0.25 } else { 0.0 };
            let shelf_pose = Affine3A::from_translation(block_pos.as_vec3() + Vec3::splat(0.5))
                * Affine3A::from_rotation_y(y_rot_rad)
                * Affine3A::from_translation(Vec3::new(slot_x, slot_y, -0.25))
                * Affine3A::from_scale(Vec3::splat(0.25))
                * Affine3A::from_translation(Vec3::new(0.0, offset_y, 0.0))
                * item_apply;

            emit_meshing_data_transformed(
                mesh, collector, &m_data, shelf_pose, block_pos, padded, dyed_rgba, config,
            );
            emitted_any = true;
        }
    }
    emitted_any
}

fn extract_horizontal_facing(state_str: &str) -> Direction {
    if let Some(rest) = state_str.split("facing=").nth(1) {
        let dir = rest.split([',', ']']).next().unwrap_or("");
        match dir {
            "south" => return Direction::South,
            "west" => return Direction::West,
            "east" => return Direction::East,
            "north" => return Direction::North,
            _ => {}
        }
    }
    Direction::North
}

fn meshing_data_y_bounds(m_data: &PaletteMeshingData, item_apply: Affine3A) -> (f32, f32) {
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    if let PaletteMeshingData::Model {
        culled_faces,
        unculled_faces,
        ..
    } = m_data
    {
        for face_list in culled_faces.iter().chain(std::iter::once(unculled_faces)) {
            for mf in face_list {
                for &v in &mf.face.vertices {
                    let y = item_apply.transform_point3(v).y;
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
    }
    (min_y, max_y)
}

#[allow(clippy::too_many_arguments)]
fn emit_item_frame<'a, F>(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    padded: &PaddedVoxelArray,
    entity: &StaticEntityData,
    glowing: bool,
    invisible: bool,
    item_rotation: u8,
    item: Option<&FramedItemData>,
    get_model_source: &mut F,
    config: &MesherConfig,
) where
    F: FnMut(&str) -> ModelSource<'a>,
{
    let block_pos = IVec3::from(entity.block_pos);
    let base_pose = item_frame_base_transform(entity.block_pos, entity.facing);
    let has_map = item.and_then(|i| i.map_id).is_some();

    // 1. Emit the wooden backing frame (unless invisible).
    if !invisible {
        let frame_state = match (glowing, has_map) {
            (false, false) => "minecraft:item_frame[map=false]",
            (false, true) => "minecraft:item_frame[map=true]",
            (true, false) => "minecraft:glow_item_frame[map=false]",
            (true, true) => "minecraft:glow_item_frame[map=true]",
        };
        let frame_source = get_model_source(frame_state);
        if !matches!(frame_source, ModelSource::None) {
            let frame_pose = base_pose * Affine3A::from_translation(Vec3::splat(-0.5));
            let m_data = resolve_palette_meshing_data_for_state(frame_state, &frame_source, config);
            emit_meshing_data_transformed(
                mesh, collector, &m_data, frame_pose, block_pos, padded, None, config,
            );
        }
    }

    // 2. Emit the displayed item inside the frame.
    let Some(framed) = item else {
        return;
    };

    let item_model_key = to_item_model_key(&framed.item_id);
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

    let fixed_transform = extract_fixed_transform(primary_source);
    let item_pose = item_frame_item_transform(base_pose, invisible, item_rotation, fixed_transform);

    let dyed_rgba = framed.dyed_color.map(rgb_u32_to_linear_rgba);

    // If the framed item carries block-entity visuals (player head skin, banner patterns, decorated pot),
    // bake its geometry through `BuiltinModelRegistry` so dynamic entity textures work identically to blocks.
    if let Some(ref be) = framed.block_entity {
        let bake_state = if matches!(be, mtk_model::BlockEntityData::Skull { .. }) {
            // Match vanilla `SkullSpecialRenderer` item orientation (+Z / 0° before `template_skull` fixed Y=180°).
            format!("{}[rotation=8]", framed.item_id)
        } else {
            framed.item_id.clone()
        };
        if let Some(baked_be) = mtk_model::BuiltinModelRegistry::bake_block_entity(&bake_state, be)
        {
            let be_source = ModelSource::Single(&baked_be);
            let m_data =
                resolve_palette_meshing_data_for_state(&framed.item_id, &be_source, config);
            emit_meshing_data_transformed(
                mesh, collector, &m_data, item_pose, block_pos, padded, dyed_rgba, config,
            );
            return;
        }
    }

    if matches!(primary_source, ModelSource::None) {
        return;
    }

    let m_data = resolve_palette_meshing_data_for_state(&framed.item_id, primary_source, config);
    emit_meshing_data_transformed(
        mesh, collector, &m_data, item_pose, block_pos, padded, dyed_rgba, config,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_meshing_data_transformed(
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

fn emit_painting(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    entity: &StaticEntityData,
    variant: &str,
    config: &MesherConfig,
) {
    let (width, height, asset_id) = resolve_painting_variant(variant, config);
    let w = width as f32;
    let h = height as f32;

    // 1. World center position matching `Painting.calculateBoundingBox` (lines 152-165).
    let block_center = Vec3::new(
        entity.block_pos[0] as f32 + 0.5,
        entity.block_pos[1] as f32 + 0.5,
        entity.block_pos[2] as f32 + 0.5,
    );
    let attached = block_center - direction_vec3(entity.facing) * HANGING_WALL_SHIFT;
    let h_off = if width % 2 == 0 { 0.5 } else { 0.0 };
    let v_off = if height % 2 == 0 { 0.5 } else { 0.0 };
    let left = direction_ccw(entity.facing);
    let center = attached + direction_vec3(left) * h_off + Vec3::Y * v_off;

    // 2. Orientation matching `PaintingRenderer.submit` (line 37).
    let y_rot_deg = 180.0 - direction_2d_index(entity.facing) * 90.0;
    let pose =
        Affine3A::from_translation(center) * Affine3A::from_rotation_y(y_rot_deg.to_radians());

    // 3. Build canonical 6-quad painting box in local space (x in [-w/2, w/2], y in [-h/2, h/2], z in [-d, d]).
    let hw = w * 0.5;
    let hh = h * 0.5;
    let d = PAINTING_HALF_DEPTH;

    let front_tex = painting_asset_to_texture(&asset_id);
    let back_tex = "minecraft:painting/back".to_string();

    let mut baked = BakedModel {
        block_state: "minecraft:painting".to_string(),
        ..Default::default()
    };
    baked.unculled_faces = vec![
        // Front face (z = -d, normal -Z)
        make_quad_face(
            Direction::North,
            [
                Vec3::new(hw, -hh, -d),
                Vec3::new(-hw, -hh, -d),
                Vec3::new(-hw, hh, -d),
                Vec3::new(hw, hh, -d),
            ],
            [
                Vec2::new(0.0, 1.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 0.0),
            ],
            front_tex,
        ),
        // Back face (z = +d, normal +Z)
        make_quad_face(
            Direction::South,
            [
                Vec3::new(-hw, -hh, d),
                Vec3::new(hw, -hh, d),
                Vec3::new(hw, hh, d),
                Vec3::new(-hw, hh, d),
            ],
            [
                Vec2::new(0.0, 1.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 0.0),
            ],
            back_tex.clone(),
        ),
        // Top border (y = +hh, normal +Y)
        make_quad_face(
            Direction::Up,
            [
                Vec3::new(hw, hh, -d),
                Vec3::new(-hw, hh, -d),
                Vec3::new(-hw, hh, d),
                Vec3::new(hw, hh, d),
            ],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 0.0625),
                Vec2::new(0.0, 0.0625),
            ],
            back_tex.clone(),
        ),
        // Bottom border (y = -hh, normal -Y)
        make_quad_face(
            Direction::Down,
            [
                Vec3::new(hw, -hh, d),
                Vec3::new(-hw, -hh, d),
                Vec3::new(-hw, -hh, -d),
                Vec3::new(hw, -hh, -d),
            ],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 0.0625),
                Vec2::new(0.0, 0.0625),
            ],
            back_tex.clone(),
        ),
        // Right border (x = +hw, normal +X)
        make_quad_face(
            Direction::East,
            [
                Vec3::new(hw, -hh, d),
                Vec3::new(hw, -hh, -d),
                Vec3::new(hw, hh, -d),
                Vec3::new(hw, hh, d),
            ],
            [
                Vec2::new(0.0, 1.0),
                Vec2::new(0.0625, 1.0),
                Vec2::new(0.0625, 0.0),
                Vec2::new(0.0, 0.0),
            ],
            back_tex.clone(),
        ),
        // Left border (x = -hw, normal -X)
        make_quad_face(
            Direction::West,
            [
                Vec3::new(-hw, -hh, -d),
                Vec3::new(-hw, -hh, d),
                Vec3::new(-hw, hh, d),
                Vec3::new(-hw, hh, -d),
            ],
            [
                Vec2::new(0.0, 1.0),
                Vec2::new(0.0625, 1.0),
                Vec2::new(0.0625, 0.0),
                Vec2::new(0.0, 0.0),
            ],
            back_tex,
        ),
    ];

    let source = ModelSource::Single(&baked);
    let m_data = resolve_palette_meshing_data_for_state("minecraft:painting", &source, config);
    let block_pos = IVec3::from(entity.block_pos);

    if let PaletteMeshingData::Model { unculled_faces, .. } = &m_data {
        for mf in unculled_faces {
            let shading = ResolvedFaceShading {
                texture_key: Cow::Borrowed(&mf.pre.source_texture_key),
                override_uvs: mf.pre.override_uvs,
                mat_slot: mf.pre.mat_slot,
                chunk_id: mf.pre.chunk_id,
                tint_data: [0.0; 4],
                tint_color: [1.0; 4],
                anim_timing: mf.pre.anim_timing,
                anim_frame_size: mf.pre.anim_frame_size,
                average_color: mf.pre.average_color,
            };
            emit_baked_face_transformed(
                mesh,
                &mf.face,
                pose,
                [1.0; 4],
                config,
                collector,
                &shading,
                [0.0; 4],
                [[1.0; 4]; 4],
                block_pos,
            );
        }
    }
}

fn make_quad_face(
    dir: Direction,
    vertices: [Vec3; 4],
    uvs: [Vec2; 4],
    texture: String,
) -> BakedFace {
    let normal = direction_vec3(dir);
    BakedFace {
        direction: dir,
        vertices,
        normal,
        uvs,
        texture,
        cullface: None,
        tint_index: -1,
        uv_rot: 0.0,
        uv_bounds: [0.0, 0.0, 1.0, 1.0],
        atlas_uvs: None,
        atlas_chunk_id: None,
        atlas_texture_id: None,
    }
}

fn to_item_model_key(item_id: &str) -> String {
    let (ns, path) = item_id.split_once(':').unwrap_or(("minecraft", item_id));
    if path.starts_with("item/") {
        format!("{ns}:{path}")
    } else {
        format!("{ns}:item/{path}")
    }
}

fn extract_fixed_transform(source: &ModelSource<'_>) -> ModelTransform {
    let model = match source {
        ModelSource::Single(m) => Some(*m),
        ModelSource::OwnedSingle(m) => Some(m.as_ref()),
        ModelSource::Variant(g) => Some(g.select_primary()),
        ModelSource::OwnedVariant(g) => Some(g.select_primary()),
        ModelSource::None => None,
    };
    model.and_then(|m| m.transforms.fixed).unwrap_or_default()
}

fn extract_on_shelf_transform(source: &ModelSource<'_>) -> ModelTransform {
    let model = match source {
        ModelSource::Single(m) => Some(*m),
        ModelSource::OwnedSingle(m) => Some(m.as_ref()),
        ModelSource::Variant(g) => Some(g.select_primary()),
        ModelSource::OwnedVariant(g) => Some(g.select_primary()),
        ModelSource::None => None,
    };
    model
        .and_then(|m| m.transforms.on_shelf)
        .unwrap_or_default()
}

fn rgb_u32_to_linear_rgba(rgb: u32) -> [f32; 4] {
    mtk_material::hex_to_linear_rgba(&format!("#{:06x}", rgb & 0x00FF_FFFF))
}

fn painting_asset_to_texture(asset_id: &str) -> String {
    let (ns, path) = asset_id.split_once(':').unwrap_or(("minecraft", asset_id));
    if path.starts_with("painting/") {
        format!("{ns}:{path}")
    } else {
        format!("{ns}:painting/{path}")
    }
}

/// Resolves `(width, height, asset_id)` for a painting variant, checking `config.painting_variants`
/// first and falling back to the built-in vanilla painting table.
fn resolve_painting_variant(variant: &str, config: &MesherConfig) -> (u8, u8, String) {
    if let Some(ref map) = config.painting_variants {
        if let Some((w, h, asset)) = map.get(variant) {
            return ((*w).max(1), (*h).max(1), asset.clone());
        }
    }
    let clean = variant.strip_prefix("minecraft:").unwrap_or(variant);
    let (w, h) = vanilla_painting_size(clean);
    (w, h, variant.to_string())
}

/// Built-in vanilla painting dimensions `(width, height)` in blocks (1.0 through 1.21+).
fn vanilla_painting_size(name: &str) -> (u8, u8) {
    match name {
        // 1x1
        "kebab" | "aztec" | "alban" | "aztec2" | "bomb" | "plant" | "wasteland" | "meditative" => {
            (1, 1)
        }
        // 2x1
        "pool" | "courbet" | "sea" | "sunset" | "creebet" => (2, 1),
        // 1x2
        "wanderer" | "graham" | "prairie_ride" => (1, 2),
        // 2x2
        "match" | "bust" | "stage" | "void" | "skull_and_roses" | "wither" | "baroque"
        | "humble" | "earth" | "wind" | "fire" | "water" => (2, 2),
        // 3x3
        "bouquet" | "cavebird" | "cotan" | "endboss" | "fern" | "owlemons" | "sunflowers"
        | "tides" | "dennis" => (3, 3),
        // 3x4
        "backyard" | "pond" => (3, 4),
        // 4x2
        "fighters" | "changing" | "finding" | "lowmist" | "passage" => (4, 2),
        // 4x3
        "donkey_kong" | "skeleton" => (4, 3),
        // 4x4
        "burning_skull" | "pigscene" | "pointer" | "orb" | "unpacked" => (4, 4),
        _ => (1, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesher::SectionMesher;
    use mtk_core::constants::voxel::PADDED_VOLUME;
    use mtk_cull::FaceCuller;

    #[test]
    fn item_frame_base_transform_matches_vanilla_for_all_six_directions() {
        // Local frame front lies at z = +0.5 (model space [0,1] shifted by -0.5).
        let local_wall_point = Vec3::new(0.0, 0.0, 0.5);
        let bp = [10, 20, 30];

        // North (-Z): attached to wall at z = 31 (bz + 1.0)
        let north =
            item_frame_base_transform(bp, Direction::North).transform_point3(local_wall_point);
        assert!(
            north.abs_diff_eq(Vec3::new(10.5, 20.5, 31.0), 1e-5),
            "north={north}"
        );

        // South (+Z): attached to wall at z = 30 (bz + 0.0)
        let south =
            item_frame_base_transform(bp, Direction::South).transform_point3(local_wall_point);
        assert!(
            south.abs_diff_eq(Vec3::new(10.5, 20.5, 30.0), 1e-5),
            "south={south}"
        );

        // Up (+Y): attached to floor at y = 20 (by + 0.0)
        let up = item_frame_base_transform(bp, Direction::Up).transform_point3(local_wall_point);
        assert!(up.abs_diff_eq(Vec3::new(10.5, 20.0, 30.5), 1e-5), "up={up}");

        // Down (-Y): attached to ceiling at y = 21 (by + 1.0)
        let down =
            item_frame_base_transform(bp, Direction::Down).transform_point3(local_wall_point);
        assert!(
            down.abs_diff_eq(Vec3::new(10.5, 21.0, 30.5), 1e-5),
            "down={down}"
        );

        // East (+X): attached to wall at x = 10 (bx + 0.0)
        let east =
            item_frame_base_transform(bp, Direction::East).transform_point3(local_wall_point);
        assert!(
            east.abs_diff_eq(Vec3::new(10.0, 20.5, 30.5), 1e-5),
            "east={east}"
        );

        // West (-X): attached to wall at x = 11 (bx + 1.0)
        let west =
            item_frame_base_transform(bp, Direction::West).transform_point3(local_wall_point);
        assert!(
            west.abs_diff_eq(Vec3::new(11.0, 20.5, 30.5), 1e-5),
            "west={west}"
        );
    }

    #[test]
    fn item_frame_item_transform_applies_fixed_scale_and_rotation() {
        let base = item_frame_base_transform([0, 0, 0], Direction::North);
        let block_fixed = ModelTransform {
            rotation: [0.0, 0.0, 0.0],
            translation: [0.0, 0.0, 0.0],
            scale: [0.5, 0.5, 0.5],
        };
        let tf = item_frame_item_transform(base, false, 0, block_fixed);
        // Center of [0,1]^3 model (0.5, 0.5, 0.5) should land at (0.5, 0.5, 0.5 + 0.4375)
        let center = tf.transform_point3(Vec3::splat(0.5));
        assert!(
            center.abs_diff_eq(Vec3::new(0.5, 0.5, 0.9375), 1e-5),
            "center={center}"
        );

        // Corner (1, 1, 1) is 0.5 away from center in model space -> 0.5 * 0.5 * 0.5 = 0.125 away in world space
        let corner = tf.transform_point3(Vec3::ONE);
        assert!(
            corner.abs_diff_eq(Vec3::new(0.625, 0.625, 0.9375 + 0.125), 1e-5),
            "corner={corner}"
        );
    }

    #[test]
    fn painting_in_air_section_emits_six_quads() {
        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec!["minecraft:air".to_string()],
            padded_voxels: vec![0u16; PADDED_VOLUME],
            is_empty: false,
            biome_data: None,
            block_entities: Default::default(),
            static_entities: vec![StaticEntityData {
                entity_uuid: None,
                pos: [2.5, 3.0, 4.96875],
                block_pos: [2, 3, 4],
                facing: Direction::North,
                kind: StaticEntityKind::Painting {
                    variant: "minecraft:pool".to_string(), // 2x1
                },
            }],
        };

        let culler = FaceCuller::default();
        let config = MesherConfig {
            origin_centered: false,
            ..Default::default()
        };
        let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
        assert_eq!(
            mesh.face_count(),
            6,
            "painting must emit 6 quads (front, back, 4 borders)"
        );
        assert_eq!(
            mesh.vertex_count(),
            8,
            "manifold welding collapses the 6-quad painting box into 8 shared vertices"
        );
    }

    #[test]
    fn item_frame_with_player_head_emits_skull_geometry_through_voxel_pipeline() {
        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec!["minecraft:air".to_string()],
            padded_voxels: vec![0u16; PADDED_VOLUME],
            is_empty: false,
            biome_data: None,
            block_entities: Default::default(),
            static_entities: vec![StaticEntityData {
                entity_uuid: None,
                pos: [1.5, 2.5, 3.96875],
                block_pos: [1, 2, 3],
                facing: Direction::North,
                kind: StaticEntityKind::ItemFrame {
                    glowing: false,
                    invisible: true,
                    fixed: false,
                    item_rotation: 2,
                    item: Some(FramedItemData {
                        item_id: "minecraft:player_head".to_string(),
                        block_entity: Some(mtk_model::BlockEntityData::new_skull(
                            mtk_model::SkullKind::Player,
                            None,
                            None,
                        )),
                        dyed_color: None,
                        map_id: None,
                    }),
                },
            }],
        };

        let culler = FaceCuller::default();
        let config = MesherConfig {
            origin_centered: false,
            ..Default::default()
        };
        let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
        assert!(
            mesh.face_count() >= 6,
            "framed player head must emit skull geometry via BuiltinModelRegistry"
        );
    }

    #[test]
    fn shelf_block_entity_emits_three_aligned_items_through_voxel_pipeline() {
        let mut padded_voxels = vec![0u16; PADDED_VOLUME];
        // Place oak_shelf[facing=south] at local (1, 2, 3) -> padded (2, 3, 4)
        // PaddedVoxelArray layout is X-major: px * 324 + py * 18 + pz
        let pad_idx = 2 * 324 + 3 * 18 + 4;
        padded_voxels[pad_idx] = 1;
        // SectionStorage local_idx layout is (lx << 8) | (ly << 4) | lz
        let local_idx = (1u16 << 8) | (2u16 << 4) | 3u16;

        let shelf = mtk_model::BlockEntityData::Shelf {
            align_items_to_bottom: true,
            items: Box::new([
                Some(FramedItemData {
                    item_id: "minecraft:player_head".to_string(),
                    block_entity: Some(mtk_model::BlockEntityData::new_skull(
                        mtk_model::SkullKind::Player,
                        None,
                        None,
                    )),
                    dyed_color: None,
                    map_id: None,
                }),
                None,
                Some(FramedItemData {
                    item_id: "minecraft:skeleton_skull".to_string(),
                    block_entity: Some(mtk_model::BlockEntityData::new_skull(
                        mtk_model::SkullKind::Skeleton,
                        None,
                        None,
                    )),
                    dyed_color: None,
                    map_id: None,
                }),
            ]),
        };

        // Verify JSON roundtrip (used by .mtkscene, point clouds, and Live Sync 0x11/0x12).
        let json = shelf.to_visual_json();
        assert_eq!(
            mtk_model::BlockEntityData::from_visual_json(&json).as_ref(),
            Some(&shelf)
        );

        let mut block_entities = std::collections::HashMap::new();
        block_entities.insert(local_idx, shelf);

        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec![
                "minecraft:air".to_string(),
                "minecraft:oak_shelf[facing=south,powered=false,side_chain=unconnected]"
                    .to_string(),
            ],
            padded_voxels,
            is_empty: false,
            biome_data: None,
            block_entities,
            static_entities: Vec::new(),
        };

        let culler = FaceCuller::default();
        let config = MesherConfig {
            origin_centered: false,
            ..Default::default()
        };
        let mesh = SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
        assert!(
            mesh.face_count() >= 12,
            "two skulls on shelf must emit >= 12 faces (got {})",
            mesh.face_count()
        );
        // Verify all emitted item vertices sit strictly inside the shelf block [1..2, 2..3, 3..4]
        for &[x, y, z] in &mesh.positions {
            assert!(
                (1.0..=2.0).contains(&x) && (2.0..=3.0).contains(&y) && (3.0..=4.0).contains(&z),
                "shelf item vertex ({x}, {y}, {z}) escaped shelf block [1..2, 2..3, 3..4]"
            );
        }
    }
}
