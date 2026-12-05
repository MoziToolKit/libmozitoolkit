//! Extensions for Forge / NeoForge / Porting Lib / Immersive Engineering declarative model loaders
//! (`*:obj`, `*:composite`, `ie_obj`, and `TransformationHelper` root transforms).

mod obj_spec;
mod transform;

pub use obj_spec::ResolvedObjSpec;
pub(crate) use obj_spec::{is_composite_loader, is_obj_loader, model_namespace};
pub(crate) use transform::compose_optional_mat4;
pub use transform::ModelRootTransformJson;

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn test_mekanism_center_transform_mat4() {
        let json = r#"{"origin": "center", "rotation": [45, 0, -45]}"#;
        let tf: ModelRootTransformJson = serde_json::from_str(json).unwrap();
        let mat = tf.to_mat4();
        let center = mat.transform_point3(Vec3::splat(0.5));
        assert!(center.abs_diff_eq(Vec3::splat(0.5), 1e-5));
    }
}
