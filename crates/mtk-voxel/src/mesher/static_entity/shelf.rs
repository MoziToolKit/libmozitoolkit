//! Shelf (`minecraft:shelf` block entity, 1.21.9+ / 26.2) displayed item meshing.

use glam::{Affine3A, IVec3, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::BlockState;

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::shading::{ModelSource, PaletteMeshingData};
use crate::storage::PaddedVoxelArray;
use crate::types::MesherConfig;

use super::{
    emit_meshing_data_transformed, item_apply_affine, resolve_framed_item_meshing_data,
    rgb_u32_to_linear_rgba,
};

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
            let Some((on_shelf_transform, m_data)) =
                resolve_framed_item_meshing_data(framed, get_model_source, |t| t.on_shelf, config)
            else {
                continue;
            };

            let item_apply = item_apply_affine(on_shelf_transform);
            let dyed_rgba = framed.dyed_color.map(rgb_u32_to_linear_rgba);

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
    let Ok(parsed) = BlockState::parse(state_str) else {
        return Direction::North;
    };
    match parsed.properties.get("facing").map(String::as_str) {
        Some("south") => Direction::South,
        Some("west") => Direction::West,
        Some("east") => Direction::East,
        _ => Direction::North,
    }
}

fn meshing_data_y_bounds(m_data: &PaletteMeshingData, item_apply: Affine3A) -> (f32, f32) {
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut visit_buckets =
        |culled: &[Vec<crate::mesher::shading::PreResolvedModelFace>; 6],
         unculled: &[crate::mesher::shading::PreResolvedModelFace]| {
            for face_list in culled
                .iter()
                .map(Vec::as_slice)
                .chain(std::iter::once(unculled))
            {
                for mf in face_list {
                    for &v in &mf.face.vertices {
                        let y = item_apply.transform_point3(v).y;
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
        };
    match m_data {
        PaletteMeshingData::Model {
            culled_faces,
            unculled_faces,
            ..
        } => visit_buckets(culled_faces, unculled_faces),
        PaletteMeshingData::VariantModel { variants, .. } => {
            if let Some(first) = variants.first() {
                visit_buckets(&first.culled_faces, &first.unculled_faces);
            }
        }
        PaletteMeshingData::UnitCube { .. } | PaletteMeshingData::Empty => {}
    }
    (min_y, max_y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesher::SectionMesher;
    use mtk_core::constants::voxel::PADDED_VOLUME;
    use mtk_cull::FaceCuller;
    use mtk_model::FramedItemData;

    #[test]
    fn shelf_block_entity_emits_three_aligned_items_through_voxel_pipeline() {
        let mut padded_voxels = vec![0u16; PADDED_VOLUME];
        let pad_idx = 2 * 324 + 3 * 18 + 4;
        padded_voxels[pad_idx] = 1;
        let local_idx = (1u16 << 8) | (2u16 << 4) | 3u16;

        let shelf = mtk_model::BlockEntityData::Shelf {
            align_items_to_bottom: true,
            items: Box::new([
                Some(FramedItemData {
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
                None,
                Some(FramedItemData {
                    item_id: "minecraft:skeleton_skull".to_string(),
                    block_state_properties: Default::default(),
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
        for &[x, y, z] in &mesh.positions {
            assert!(
                (1.0..=2.0).contains(&x) && (2.0..=3.0).contains(&y) && (3.0..=4.0).contains(&z),
                "shelf item vertex ({x}, {y}, {z}) escaped shelf block [1..2, 2..3, 3..4]"
            );
        }
    }
}
