use std::collections::HashMap;

use super::mtl::{self, MtlMaterial, ParsedMtlLibrary};
use super::ParsedObjModel;

/// Preloaded repository of parsed `.obj` models and `.mtl` material libraries keyed by VFS asset path.
#[derive(Debug, Clone, Default)]
pub struct ObjAssetStore {
    objs: HashMap<String, ParsedObjModel>,
    mtls: HashMap<String, ParsedMtlLibrary>,
}

fn normalize_posix_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

impl ObjAssetStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_obj(&mut self, asset_path: impl Into<String>, model: ParsedObjModel) {
        self.objs.insert(asset_path.into(), model);
    }

    pub fn insert_mtl(&mut self, asset_path: impl Into<String>, mtl: ParsedMtlLibrary) {
        self.mtls.insert(asset_path.into(), mtl);
    }

    pub fn obj_count(&self) -> usize {
        self.objs.len()
    }

    pub fn mtl_count(&self) -> usize {
        self.mtls.len()
    }

    /// Generates candidate VFS asset paths for a model JSON `"model"` reference.
    pub fn model_ref_to_asset_candidates(model_ref: &str, fallback_ns: &str) -> Vec<String> {
        let trimmed = model_ref.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let (ns, raw_path) = match trimmed.split_once(':') {
            Some((n, p)) => (n, p.trim_start_matches('/')),
            None => (fallback_ns, trimmed.trim_start_matches('/')),
        };
        let mut out = Vec::with_capacity(2);
        if raw_path.starts_with("models/") {
            out.push(format!("assets/{ns}/{raw_path}"));
        } else {
            out.push(format!("assets/{ns}/models/{raw_path}"));
            out.push(format!("assets/{ns}/{raw_path}"));
        }
        out
    }

    /// Generates candidate VFS asset paths for an `.mtl` reference from `mtllib` or `mtl_override`.
    pub fn resolve_mtl_candidates(obj_asset_path: &str, mtl_ref: &str) -> Vec<String> {
        let trimmed = mtl_ref.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        if let Some((ns, raw_path)) = trimmed.split_once(':') {
            let p = raw_path.trim_start_matches('/');
            let mut out = vec![format!("assets/{ns}/{p}")];
            if !p.starts_with("models/") {
                out.push(format!("assets/{ns}/models/{p}"));
            }
            return out;
        }
        let dir = obj_asset_path
            .rsplit_once('/')
            .map(|(d, _)| d)
            .unwrap_or("");
        let joined = if dir.is_empty() {
            trimmed.to_string()
        } else {
            format!("{dir}/{trimmed}")
        };
        vec![normalize_posix_path(&joined)]
    }

    /// Looks up a loaded `.obj` model by model reference, returning `(asset_path, &ParsedObjModel)`.
    pub(crate) fn get_obj(
        &self,
        model_ref: &str,
        fallback_ns: &str,
    ) -> Option<(&str, &ParsedObjModel)> {
        for cand in Self::model_ref_to_asset_candidates(model_ref, fallback_ns) {
            if let Some((key, val)) = self.objs.get_key_value(&cand) {
                return Some((key.as_str(), val));
            }
        }
        None
    }

    /// Looks up material metadata by name from `mtl_override` or the `.obj`'s declared `mtllib` entries.
    pub(crate) fn find_material(
        &self,
        obj_asset_path: &str,
        mtl_override: Option<&str>,
        mtllibs: &[String],
        material_name: &str,
    ) -> Option<&MtlMaterial> {
        if let Some(ovr) = mtl_override {
            for cand in Self::resolve_mtl_candidates(obj_asset_path, ovr) {
                if let Some(mat) = self
                    .mtls
                    .get(&cand)
                    .and_then(|m| m.materials.get(material_name))
                {
                    return Some(mat);
                }
            }
        }
        for lib in mtllibs {
            for cand in Self::resolve_mtl_candidates(obj_asset_path, lib) {
                if let Some(mat) = self
                    .mtls
                    .get(&cand)
                    .and_then(|m| m.materials.get(material_name))
                {
                    return Some(mat);
                }
            }
        }
        None
    }

    #[inline]
    pub(crate) fn is_valid_mc_texture_ref(tex: &str) -> bool {
        mtl::is_valid_mc_texture_ref(tex)
    }
}
