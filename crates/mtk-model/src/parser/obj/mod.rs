//! Wavefront `.obj` / `.mtl` parser and asset store.

mod mtl;
mod obj_parser;
mod store;

use glam::{Vec2, Vec3};
use mtk_core::Direction;
use serde::{Deserialize, Serialize};

pub use mtl::ParsedMtlLibrary;
pub use store::ObjAssetStore;

/// A normalized and baked polygon face from an OBJ model ready for mesh construction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BakedObjFace {
    pub direction: Direction,
    pub texture: String,
    pub tint_index: i16,
    pub vertices: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub normal: Vec3,
    #[serde(default)]
    pub atlas_uvs: Option<Vec<Vec2>>,
    #[serde(default)]
    pub atlas_chunk_id: Option<u16>,
    #[serde(default)]
    pub atlas_texture_id: Option<u32>,
}

impl BakedObjFace {
    /// Remaps this face's local Minecraft UVs to absolute Atlas UV coordinates given frame 0 bounds.
    pub fn remap_to_atlas_bounds(
        &mut self,
        frame_0_uv_bounds: [f32; 4],
        chunk_id: u16,
        texture_id: u32,
    ) {
        let u_min = frame_0_uv_bounds[0];
        let v_min = frame_0_uv_bounds[1];
        let u_span = frame_0_uv_bounds[2] - u_min;
        let v_span = frame_0_uv_bounds[3] - v_min;
        let remapped: Vec<Vec2> = self
            .uvs
            .iter()
            .map(|uv| {
                let u = uv.x.clamp(0.0, 1.0);
                let v = uv.y.clamp(0.0, 1.0);
                Vec2::new(u_min + u * u_span, v_min + (1.0 - v) * v_span)
            })
            .collect();
        self.atlas_uvs = Some(remapped);
        self.atlas_chunk_id = Some(chunk_id);
        self.atlas_texture_id = Some(texture_id);
    }
}

/// Raw unbaked polygon face parsed from a Wavefront `.obj` file.
#[derive(Debug, Clone, PartialEq)]
pub struct RawObjFace {
    pub object_name: Option<String>,
    pub group_names: Vec<String>,
    pub material: Option<String>,
    pub vertices: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub normals: Vec<Option<Vec3>>,
}

/// Parsed Wavefront `.obj` geometry prior to blockstate/model transforms and texture baking.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedObjModel {
    pub mtllibs: Vec<String>,
    pub faces: Vec<RawObjFace>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_obj_indices_groups_and_continuations() {
        let obj_text = r#"
# Comment
mtllib sample.mtl
o Body
g frame left_wing
usemtl mat_a
v 0.0 0.0 0.0
v 1.0 0.0 0.0
v 1.0 1.0 \
  0.0
v 0.0 1.0 0.0
vt 0.0 0.0
vt 1.0 0.0
vt 1.0 1.0
vt 0.0 1.0
vn 0.0 0.0 1.0
f 1/1/1 2/2/1 3/3/1 4/4/1
f -4/-4 -3/-3 -2/-2
f 1//1 2//1 3//1
"#;
        let parsed = ParsedObjModel::parse_str(obj_text);
        assert_eq!(parsed.mtllibs, vec!["sample.mtl"]);
        assert_eq!(parsed.faces.len(), 3);
        assert_eq!(parsed.faces[0].object_name.as_deref(), Some("Body"));
        assert_eq!(parsed.faces[0].group_names, vec!["frame", "left_wing"]);
        assert_eq!(parsed.faces[0].material.as_deref(), Some("mat_a"));
        assert_eq!(parsed.faces[0].vertices.len(), 4);
        assert_eq!(parsed.faces[0].vertices[2], Vec3::new(1.0, 1.0, 0.0));
        assert_eq!(parsed.faces[1].vertices[0], Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(parsed.faces[1].vertices[2], Vec3::new(1.0, 1.0, 0.0));
        assert_eq!(parsed.faces[1].normals[0], None);
        assert_eq!(parsed.faces[2].uvs[0], Vec2::ZERO);
        assert_eq!(parsed.faces[2].normals[0], Some(Vec3::Z));
    }

    #[test]
    fn test_parse_mtl_directives_and_tint_index() {
        let mtl_text = r#"
# Material file
newmtl metal
map_Kd #texture0
forge_TintIndex 1

newmtl direct
map_Kd create:block/axis

newmtl broken_local
map_Kd P:\IDEA Projects\Minecraft\bad.png
"#;
        let lib = ParsedMtlLibrary::parse_str(mtl_text);
        let metal = lib.materials.get("metal").unwrap();
        assert_eq!(metal.map_kd.as_deref(), Some("#texture0"));
        assert_eq!(metal.tint_index, 1);

        let direct = lib.materials.get("direct").unwrap();
        assert_eq!(direct.map_kd.as_deref(), Some("create:block/axis"));
        assert_eq!(direct.tint_index, -1);

        let direct_refs: Vec<&str> = lib.iter_direct_texture_refs().collect();
        assert_eq!(direct_refs, vec!["create:block/axis"]);
    }
}
