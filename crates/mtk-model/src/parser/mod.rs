pub(crate) mod blockstate;
pub(crate) mod loader_ext;
pub(crate) mod model_json;
pub(crate) mod obj;

pub use blockstate::{
    normalize_canonical_blockstate, BlockState, BlockStateDefinition, BlockStateResolver,
    VariantModel,
};
pub use model_json::{
    BlockModelJson, GuiLight, ItemDisplayContext, ItemTransforms, ModelOverride, ModelTransform,
    ResolvedBlockModel, RotationJson, RotationValue, TextureValue,
};
pub use obj::{mesh_to_obj_string, BakedObjFace, ObjAssetStore, ParsedMtlLibrary, ParsedObjModel};

/// Parses a Minecraft resource JSON slice with strict-first fast path and Gson-like
/// trailing-token tolerance.
///
/// - Valid JSON takes the fast path (`serde_json::from_slice`) with zero behavior change.
/// - Only when strict parsing fails with a syntax error (for example, an extra trailing `}`
///   after a complete root object, which Minecraft's lenient Gson parser accepts), this falls
///   back to deserializing the single leading complete JSON value.
/// - Malformed JSON inside the root object or schema/type mismatches still return the original
///   error.
pub(crate) fn parse_minecraft_json_slice<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<T, serde_json::Error> {
    let trimmed = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match serde_json::from_slice::<T>(trimmed) {
        Ok(value) => Ok(value),
        Err(primary_err) if primary_err.is_syntax() => {
            let mut de = serde_json::Deserializer::from_slice(trimmed);
            match T::deserialize(&mut de) {
                Ok(value) => Ok(value),
                Err(_) => Err(primary_err),
            }
        }
        Err(primary_err) => Err(primary_err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_model_json_uses_fast_path() {
        let json = br#"{"parent": "minecraft:block/cube_all", "textures": {"all": "minecraft:block/stone"}}"#;
        let model = BlockModelJson::from_json_slice(json).expect("valid JSON must succeed");
        assert_eq!(model.parent.as_deref(), Some("minecraft:block/cube_all"));
    }

    #[test]
    fn trailing_extra_brace_is_tolerated_like_gson() {
        // Real-world pattern from Yuushya Townscape `wire/0.json`:
        let json = b"{\r\n  \"parent\": \"yuushya:extra_building_material/wire/template\",\r\n  \"textures\": {\r\n    \"0\": \"yuushya:0extra_building_material/preview/power_line/0\"\r\n  }\r\n}\r\n}\r\n";
        let model = BlockModelJson::from_json_slice(json).expect("trailing `}` must be tolerated");
        assert_eq!(
            model.parent.as_deref(),
            Some("yuushya:extra_building_material/wire/template")
        );
    }

    #[test]
    fn utf8_bom_is_tolerated() {
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend_from_slice(br#"{"variants": {"": {"model": "minecraft:block/stone"}}}"#);
        let def = BlockStateDefinition::from_json_slice(&bytes).expect("BOM must be tolerated");
        assert!(def.variants.is_some());
    }

    #[test]
    fn broken_root_object_still_fails() {
        let truncated = br#"{"parent": "minecraft:block/stone""#;
        assert!(BlockModelJson::from_json_slice(truncated).is_err());

        let bad_syntax = br#"{"parent": "minecraft:block/stone", "textures": {0: "bad"}}"#;
        assert!(BlockModelJson::from_json_slice(bad_syntax).is_err());

        let wrong_type = br#"{"parent": 12345}"#;
        assert!(BlockModelJson::from_json_slice(wrong_type).is_err());
    }
}
