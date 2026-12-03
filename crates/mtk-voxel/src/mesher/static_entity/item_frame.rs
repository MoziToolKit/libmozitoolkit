//! Item frame (`minecraft:item_frame` / `minecraft:glow_item_frame`) meshing.

use glam::{Affine3A, IVec3, Vec2, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::{
    BakedElement, BakedFace, BakedModel, FramedItemData, ModelTransform, StaticEntityData,
};
use std::collections::HashMap;

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::shading::{resolve_palette_meshing_data_for_state, ModelSource};
use crate::storage::PaddedVoxelArray;
use crate::types::MesherConfig;

use super::{
    direction_y_rot_deg, emit_meshing_data_transformed, item_apply_affine,
    resolve_framed_item_meshing_data, rgb_u32_to_linear_rgba,
};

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

    base_pose
        * Affine3A::from_translation(Vec3::new(0.0, 0.0, z_offset))
        * Affine3A::from_rotation_z(rot_z_rad)
        * Affine3A::from_scale(Vec3::splat(0.5))
        * item_apply_affine(fixed_transform)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_item_frame<'a, F>(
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
    let map_id = item.and_then(|i| i.map_id);
    let has_map = map_id.is_some();

    // Dedicated zero-overlap framed-map override: when the map texture is present in the
    // dedicated dynamic map atlas (`0xFFE0..=0xFFEF`), replace both the wooden item_frame
    // model and the held filled_map item with a single watertight framed-map mesh.
    if let Some(id) = map_id {
        let map_key = mtk_core::constants::atlas::dynamic_map_texture_key(id);
        let has_map_sprite = config
            .atlas_address_map
            .as_deref()
            .and_then(|atlas| atlas.resolve_texture_key(&map_key))
            .is_some();
        if has_map_sprite {
            emit_framed_map(
                mesh,
                collector,
                padded,
                block_pos,
                base_pose,
                invisible,
                item_rotation,
                &map_key,
                config,
            );
            return;
        }
    }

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
    let Some((fixed_transform, m_data)) = resolve_framed_item_meshing_data(
        framed,
        get_model_source,
        mtk_model::ItemDisplayContext::Fixed,
        config,
    ) else {
        return;
    };

    let item_pose = item_frame_item_transform(base_pose, invisible, item_rotation, fixed_transform);
    let dyed_rgba = framed.dyed_color.map(rgb_u32_to_linear_rgba);

    emit_meshing_data_transformed(
        mesh, collector, &m_data, item_pose, block_pos, padded, dyed_rgba, config,
    );
}

/// Builds and emits a dedicated watertight framed-map model with zero overlapping front faces.
///
/// - Visible frame (`!invisible`): 1× full 16×16 map front quad at `z = 15/16` (dedicated map
///   atlas sprite) + 5× birch wood backing/rim quads from `z = 15/16` to `z = 1.0`.
/// - Invisible frame (`invisible`): 1× full 16×16 map front quad flush against the wall
///   (`z = 1.0 - 0.002`).
#[allow(clippy::too_many_arguments)]
fn emit_framed_map(
    mesh: &mut MeshData,
    collector: &mut FaceAttributesCollector,
    padded: &PaddedVoxelArray,
    block_pos: IVec3,
    base_pose: Affine3A,
    invisible: bool,
    item_rotation: u8,
    map_texture_key: &str,
    config: &MesherConfig,
) {
    let z_front: f32 = if invisible { 1.0 - 0.002 } else { 15.0 / 16.0 };
    let base_uvs = [
        Vec2::new(0.0, 0.0),
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(1.0, 0.0),
    ];
    let rot = (item_rotation % 4) as usize;
    let map_uvs = [
        base_uvs[rot % 4],
        base_uvs[(1 + rot) % 4],
        base_uvs[(2 + rot) % 4],
        base_uvs[(3 + rot) % 4],
    ];

    let mut faces = HashMap::new();
    // Front map face (-Z in local frame space, facing outward into the room).
    faces.insert(
        Direction::North,
        BakedFace {
            direction: Direction::North,
            normal: Direction::North.normal(),
            texture: map_texture_key.to_string(),
            tint_index: -1,
            cullface: None,
            vertices: [
                Vec3::new(1.0, 1.0, z_front),
                Vec3::new(1.0, 0.0, z_front),
                Vec3::new(0.0, 0.0, z_front),
                Vec3::new(0.0, 1.0, z_front),
            ],
            uvs: map_uvs,
            ..Default::default()
        },
    );

    if !invisible {
        let rim = "minecraft:block/birch_planks";
        let edge_u = 1.0 / 16.0;
        // Back (+Z at z = 1.0)
        faces.insert(
            Direction::South,
            BakedFace {
                direction: Direction::South,
                normal: Direction::South.normal(),
                texture: rim.to_string(),
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(0.0, 1.0, 1.0),
                    Vec3::new(0.0, 0.0, 1.0),
                    Vec3::new(1.0, 0.0, 1.0),
                    Vec3::new(1.0, 1.0, 1.0),
                ],
                uvs: base_uvs,
                ..Default::default()
            },
        );
        // East (+X at x = 1.0)
        faces.insert(
            Direction::East,
            BakedFace {
                direction: Direction::East,
                normal: Direction::East.normal(),
                texture: rim.to_string(),
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(1.0, 1.0, 1.0),
                    Vec3::new(1.0, 0.0, 1.0),
                    Vec3::new(1.0, 0.0, z_front),
                    Vec3::new(1.0, 1.0, z_front),
                ],
                uvs: [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(0.0, 1.0),
                    Vec2::new(edge_u, 1.0),
                    Vec2::new(edge_u, 0.0),
                ],
                ..Default::default()
            },
        );
        // West (-X at x = 0.0)
        faces.insert(
            Direction::West,
            BakedFace {
                direction: Direction::West,
                normal: Direction::West.normal(),
                texture: rim.to_string(),
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(0.0, 1.0, z_front),
                    Vec3::new(0.0, 0.0, z_front),
                    Vec3::new(0.0, 0.0, 1.0),
                    Vec3::new(0.0, 1.0, 1.0),
                ],
                uvs: [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(0.0, 1.0),
                    Vec2::new(edge_u, 1.0),
                    Vec2::new(edge_u, 0.0),
                ],
                ..Default::default()
            },
        );
        // Up (+Y at y = 1.0)
        faces.insert(
            Direction::Up,
            BakedFace {
                direction: Direction::Up,
                normal: Direction::Up.normal(),
                texture: rim.to_string(),
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(0.0, 1.0, z_front),
                    Vec3::new(0.0, 1.0, 1.0),
                    Vec3::new(1.0, 1.0, 1.0),
                    Vec3::new(1.0, 1.0, z_front),
                ],
                uvs: [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(0.0, edge_u),
                    Vec2::new(1.0, edge_u),
                    Vec2::new(1.0, 0.0),
                ],
                ..Default::default()
            },
        );
        // Down (-Y at y = 0.0)
        faces.insert(
            Direction::Down,
            BakedFace {
                direction: Direction::Down,
                normal: Direction::Down.normal(),
                texture: rim.to_string(),
                tint_index: -1,
                cullface: None,
                vertices: [
                    Vec3::new(0.0, 0.0, 1.0),
                    Vec3::new(0.0, 0.0, z_front),
                    Vec3::new(1.0, 0.0, z_front),
                    Vec3::new(1.0, 0.0, 1.0),
                ],
                uvs: [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(0.0, edge_u),
                    Vec2::new(1.0, edge_u),
                    Vec2::new(1.0, 0.0),
                ],
                ..Default::default()
            },
        );
    }

    let mut model = BakedModel {
        block_state: "minecraft:item_frame[map=true]".to_string(),
        elements: vec![BakedElement {
            from_pos: [0.0, 0.0, z_front * 16.0],
            to_pos: [16.0, 16.0, 16.0],
            faces,
        }],
        is_cube: false,
        is_opaque: false,
        ..Default::default()
    };
    model.rebuild_face_buckets();

    let frame_pose = base_pose * Affine3A::from_translation(Vec3::splat(-0.5));
    let source = ModelSource::Single(&model);
    let m_data =
        resolve_palette_meshing_data_for_state("minecraft:item_frame[map=true]", &source, config);
    emit_meshing_data_transformed(
        mesh, collector, &m_data, frame_pose, block_pos, padded, None, config,
    );
}

#[cfg(test)]
#[path = "item_frame_tests.rs"]
mod tests;
