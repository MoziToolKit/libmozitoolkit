//! Painting (`minecraft:painting`) meshing and variant dimension resolution.

use std::borrow::Cow;

use glam::{Affine3A, IVec3, Vec2, Vec3};
use mtk_core::{Direction, MeshData};
use mtk_model::{BakedFace, BakedModel, StaticEntityData};

use crate::mesher::collector::FaceAttributesCollector;
use crate::mesher::emitter::emit_baked_face_transformed;
use crate::mesher::shading::{
    resolve_palette_meshing_data_for_state, ModelSource, PaletteMeshingData, ResolvedFaceShading,
};
use crate::types::MesherConfig;

use super::{direction_2d_index, direction_ccw, direction_vec3};

const PAINTING_HALF_DEPTH: f32 = 0.03125;
const HANGING_WALL_SHIFT: f32 = 0.46875;

pub(super) fn emit_painting(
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

    let front_tex = StaticEntityData::painting_texture_key(&asset_id);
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
    use crate::padded::PaddedVoxelArray;
    use mtk_core::constants::voxel::PADDED_VOLUME;
    use mtk_cull::FaceCuller;
    use mtk_model::StaticEntityKind;

    #[test]
    fn painting_in_air_section_emits_six_quads() {
        let padded = PaddedVoxelArray {
            coord: IVec3::ZERO,
            palette: vec!["minecraft:air".to_string()],
            padded_voxels: vec![0u16; PADDED_VOLUME],
            is_empty: false,
            biome_data: None,
            biome_column_names: None,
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
            origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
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
}
