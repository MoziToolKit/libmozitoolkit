//! Item frame (`minecraft:item_frame` / `minecraft:glow_item_frame`) meshing.

use glam::{Affine3A, IVec3, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::{FramedItemData, ModelTransform, StaticEntityData};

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
    let Some((fixed_transform, m_data)) =
        resolve_framed_item_meshing_data(framed, get_model_source, |t| t.fixed, config)
    else {
        return;
    };

    let item_pose = item_frame_item_transform(base_pose, invisible, item_rotation, fixed_transform);
    let dyed_rgba = framed.dyed_color.map(rgb_u32_to_linear_rgba);

    emit_meshing_data_transformed(
        mesh, collector, &m_data, item_pose, block_pos, padded, dyed_rgba, config,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesher::SectionMesher;
    use mtk_core::constants::voxel::PADDED_VOLUME;
    use mtk_cull::FaceCuller;
    use mtk_model::StaticEntityKind;

    #[test]
    fn item_frame_base_transform_matches_vanilla_for_all_six_directions() {
        let local_wall_point = Vec3::new(0.0, 0.0, 0.5);
        let bp = [10, 20, 30];

        let north =
            item_frame_base_transform(bp, Direction::North).transform_point3(local_wall_point);
        assert!(
            north.abs_diff_eq(Vec3::new(10.5, 20.5, 31.0), 1e-5),
            "north={north}"
        );

        let south =
            item_frame_base_transform(bp, Direction::South).transform_point3(local_wall_point);
        assert!(
            south.abs_diff_eq(Vec3::new(10.5, 20.5, 30.0), 1e-5),
            "south={south}"
        );

        let up = item_frame_base_transform(bp, Direction::Up).transform_point3(local_wall_point);
        assert!(up.abs_diff_eq(Vec3::new(10.5, 20.0, 30.5), 1e-5), "up={up}");

        let down =
            item_frame_base_transform(bp, Direction::Down).transform_point3(local_wall_point);
        assert!(
            down.abs_diff_eq(Vec3::new(10.5, 21.0, 30.5), 1e-5),
            "down={down}"
        );

        let east =
            item_frame_base_transform(bp, Direction::East).transform_point3(local_wall_point);
        assert!(
            east.abs_diff_eq(Vec3::new(10.0, 20.5, 30.5), 1e-5),
            "east={east}"
        );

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
        let center = tf.transform_point3(Vec3::splat(0.5));
        assert!(
            center.abs_diff_eq(Vec3::new(0.5, 0.5, 0.9375), 1e-5),
            "center={center}"
        );

        let corner = tf.transform_point3(Vec3::ONE);
        assert!(
            corner.abs_diff_eq(Vec3::new(0.625, 0.625, 0.9375 + 0.125), 1e-5),
            "corner={corner}"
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
                        block_state_properties: Default::default(),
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
    fn item_frame_copper_golem_statue_preserves_block_state_pose() {
        let mesh_for_pose = |pose: Option<&str>| {
            let mut props = std::collections::BTreeMap::new();
            if let Some(p) = pose {
                props.insert("copper_golem_pose".to_string(), p.to_string());
            }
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
                        item_rotation: 0,
                        item: Some(FramedItemData {
                            item_id: "minecraft:weathered_copper_golem_statue".to_string(),
                            block_state_properties: props,
                            block_entity: None,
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
            SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config)
        };

        let standing = mesh_for_pose(Some("standing"));
        let star = mesh_for_pose(Some("star"));
        assert!(
            standing.face_count() >= 24 && star.face_count() >= 24,
            "both copper golem statue poses must emit full builtin geometry"
        );
        // Star pose raises/spreads the arms horizontally, producing a strictly wider X span than standing.
        let x_span = |m: &MeshData| {
            let min_x = m
                .positions
                .iter()
                .map(|p| p[0])
                .fold(f32::INFINITY, f32::min);
            let max_x = m
                .positions
                .iter()
                .map(|p| p[0])
                .fold(f32::NEG_INFINITY, f32::max);
            max_x - min_x
        };
        assert!(
            x_span(&star) > x_span(&standing) + 0.05,
            "star pose ({}) must be wider than standing pose ({})",
            x_span(&star),
            x_span(&standing)
        );
    }
}
