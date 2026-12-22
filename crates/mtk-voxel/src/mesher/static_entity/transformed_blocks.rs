//! Composite transformed-block meshing (`BlockEntityData::TransformedBlocks`) inside `mtk-voxel`.
//!
//! Emits each visible layer's blockstate model through the shared `Affine3A` meshing path
//! (`emit_meshing_data_transformed`), matching standard Minecraft `PoseStack` composition:
//! host `facing` rotation around `(0.5, 0.5, 0.5)`, followed by layer `scale` around `(0.5, 0.5, 0.5)`,
//! `translation` in block units, and intrinsic Z -> Y -> X `rotation` around `(0.5, 0.5, 0.5)`.

use std::collections::HashMap;

use glam::{Affine3A, EulerRot, IVec3, Quat, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::{BlockEntityData, BlockState, BuiltinModelRegistry, TransformedBlockLayer};

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::shading::{
    resolve_palette_meshing_data_for_state, ModelSource, PaletteMeshingData,
};
use crate::padded::PaddedVoxelArray;
use crate::types::MesherConfig;

use super::{direction_y_rot_deg, emit_meshing_data_transformed, has_meshing_faces};

/// Emits transformed sub-block geometry for all `BlockEntityData::TransformedBlocks` entries
/// inside a section.
pub(crate) fn emit_section_transformed_blocks<'a, F>(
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
    let mut layer_cache: HashMap<&str, Option<PaletteMeshingData>> = HashMap::new();

    for (&local_idx, be) in &padded.block_entities {
        let BlockEntityData::TransformedBlocks { layers } = be else {
            continue;
        };
        if layers.is_empty() {
            continue;
        }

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
        let host_state_str = padded
            .palette
            .get(pal_idx)
            .map(String::as_str)
            .unwrap_or("");
        let facing = extract_horizontal_facing(host_state_str);
        let host_pose = compose_host_pose(block_pos, facing);

        for layer in layers {
            let resolved = layer_cache
                .entry(layer.block_state.as_str())
                .or_insert_with(|| {
                    resolve_layer_meshing_data(&layer.block_state, get_model_source, config)
                });
            let Some(m_data) = resolved.as_ref() else {
                continue;
            };

            let pose = host_pose * compose_layer_pose(layer);
            emit_meshing_data_transformed(
                mesh, collector, m_data, pose, block_pos, padded, None, config,
            );
            emitted_any = true;
        }
    }

    emitted_any
}

#[inline]
fn compose_host_pose(block_pos: IVec3, facing: Direction) -> Affine3A {
    let half = Vec3::splat(0.5);
    let y_rot_deg = direction_y_rot_deg(facing);
    if y_rot_deg == 0.0 {
        Affine3A::from_translation(block_pos.as_vec3())
    } else {
        Affine3A::from_translation(block_pos.as_vec3() + half)
            * Affine3A::from_rotation_y((-y_rot_deg).to_radians())
            * Affine3A::from_translation(-half)
    }
}

#[inline]
fn compose_layer_pose(layer: &TransformedBlockLayer) -> Affine3A {
    let half = Vec3::splat(0.5);
    let scale = Vec3::from(layer.scale_f32());
    let translation = Vec3::from(layer.translation_f32());
    let rot_deg = layer.rotation_zyx_deg_f32();

    let mut pose = Affine3A::IDENTITY;

    if scale != Vec3::ONE {
        pose = pose
            * Affine3A::from_translation(half)
            * Affine3A::from_scale(scale)
            * Affine3A::from_translation(-half);
    }

    if translation != Vec3::ZERO {
        pose *= Affine3A::from_translation(translation);
    }

    if rot_deg != [0.0, 0.0, 0.0] {
        let q = Quat::from_euler(
            EulerRot::ZYX,
            rot_deg[2].to_radians(),
            rot_deg[1].to_radians(),
            rot_deg[0].to_radians(),
        );
        pose = pose
            * Affine3A::from_translation(half)
            * Affine3A::from_quat(q)
            * Affine3A::from_translation(-half);
    }

    pose
}

fn resolve_layer_meshing_data<'a, F>(
    block_state: &str,
    get_model_source: &mut F,
    config: &MesherConfig,
) -> Option<PaletteMeshingData>
where
    F: FnMut(&str) -> ModelSource<'a>,
{
    let source = get_model_source(block_state);
    if !matches!(source, ModelSource::None) {
        let m_data = resolve_palette_meshing_data_for_state(block_state, &source, config);
        if has_meshing_faces(&m_data) {
            return Some(m_data);
        }
    }

    if let Some(baked_builtin) = BuiltinModelRegistry::bake_block_entity(block_state, None) {
        let builtin_source = ModelSource::Single(&baked_builtin);
        let m_data = resolve_palette_meshing_data_for_state(block_state, &builtin_source, config);
        if has_meshing_faces(&m_data) {
            return Some(m_data);
        }
    }

    None
}

fn extract_horizontal_facing(state_str: &str) -> Direction {
    let Ok(parsed) = BlockState::parse(state_str) else {
        return Direction::South;
    };
    match parsed.properties.get("facing").map(String::as_str) {
        Some("south") => Direction::South,
        Some("west") => Direction::West,
        Some("north") => Direction::North,
        Some("east") => Direction::East,
        _ => Direction::South,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesher::SectionMesher;
    use mtk_core::constants::voxel::PADDED_VOLUME;
    use mtk_core::{CoordinateSystem, Vec2};
    use mtk_cull::FaceCuller;
    use mtk_model::{BakedElement, BakedFace, BakedModel};

    fn single_top_face_model() -> BakedModel {
        let mut model = BakedModel::default();
        let mut faces = HashMap::new();
        faces.insert(
            Direction::Up,
            BakedFace {
                direction: Direction::Up,
                vertices: [
                    Vec3::new(0.0, 1.0, 0.0),
                    Vec3::new(0.0, 1.0, 1.0),
                    Vec3::new(1.0, 1.0, 1.0),
                    Vec3::new(1.0, 1.0, 0.0),
                ],
                normal: Vec3::Y,
                uvs: [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(0.0, 1.0),
                    Vec2::new(1.0, 1.0),
                    Vec2::new(1.0, 0.0),
                ],
                uv_bounds: [0.0, 0.0, 1.0, 1.0],
                texture: "minecraft:block/stone".to_string(),
                cullface: None,
                tint_index: -1,
                uv_rot: 0.0,
                atlas_uvs: None,
                atlas_chunk_id: None,
                atlas_texture_id: None,
            },
        );
        model.elements.push(BakedElement {
            from_pos: [0.0; 3],
            to_pos: [1.0; 3],
            faces,
        });
        model
    }

    #[test]
    fn layer_pose_matches_showblock_scale_then_translate_then_rotate() {
        // With scale = 2.0 and translation = (+0.5, 0, 0) in local (scaled) space,
        // a point at the block center (0.5, 0.5, 0.5) moves by +1.0 in world X to (1.5, 0.5, 0.5).
        let layer = TransformedBlockLayer::new(
            "minecraft:stone",
            [0.5, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [2.0, 2.0, 2.0],
        );
        let pose = compose_host_pose(IVec3::ZERO, Direction::South) * compose_layer_pose(&layer);
        let p = pose.transform_point3(Vec3::splat(0.5));
        assert!((p - Vec3::new(1.5, 0.5, 0.5)).length() < 1e-5, "got {p:?}");
    }

    #[test]
    fn host_facing_rotates_around_block_center() {
        // facing=East has toYRot()=270 => rotate Y by -270° = +90° around (0.5, 0.5, 0.5).
        // Point (1.0, 0.5, 0.5) (+X from center) rotates +90° around +Y to (0.5, 0.5, 0.0) (-Z).
        let pose = compose_host_pose(IVec3::ZERO, Direction::East);
        let p = pose.transform_point3(Vec3::new(1.0, 0.5, 0.5));
        assert!((p - Vec3::new(0.5, 0.5, 0.0)).length() < 1e-5, "got {p:?}");
    }

    #[test]
    fn section_mesher_emits_transformed_block_layers() {
        let mut padded_voxels = vec![0u16; PADDED_VOLUME];
        let pad_idx = 2 * 324 + 3 * 18 + 4;
        padded_voxels[pad_idx] = 1;
        let local_idx = (1u16 << 8) | (2u16 << 4) | 3u16;

        let mut block_entities = HashMap::new();
        block_entities.insert(
            local_idx,
            BlockEntityData::TransformedBlocks {
                layers: vec![TransformedBlockLayer::new(
                    "minecraft:stone",
                    [0.0, 0.5, 0.0],
                    [0.0, 0.0, 0.0],
                    [0.5, 0.5, 0.5],
                )],
            },
        );

        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec![
                "minecraft:air".to_string(),
                "yuushya:showblock[facing=south,lit=0,powered=false]".to_string(),
            ],
            padded_voxels,
            is_empty: false,
            biome_data: None,
            biome_column_names: None,
            block_entities,
            static_entities: Vec::new(),
        };

        let cube = single_top_face_model();
        let culler = FaceCuller::default();
        let config = MesherConfig {
            coordinate_system: CoordinateSystem::Minecraft,
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
            ..Default::default()
        };

        let mesh = SectionMesher::mesh_section(
            &padded,
            &culler,
            |state| {
                if state == "minecraft:stone" {
                    ModelSource::Single(&cube)
                } else {
                    ModelSource::None
                }
            },
            &config,
        );

        assert_eq!(
            mesh.quad_count(),
            1,
            "expected 1 quad from transformed layer"
        );
        // Top face at y=1.0 scaled by 0.5 around 0.5 -> y=0.75, then translated by +0.5*0.5=+0.25 -> y=1.0,
        // plus block_pos.y=2 -> world y=3.0.
        for pos in &mesh.positions {
            assert!((pos[1] - 3.0).abs() < 1e-5, "unexpected y: {}", pos[1]);
        }
    }
}
