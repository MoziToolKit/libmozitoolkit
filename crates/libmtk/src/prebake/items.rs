//! 1.21.4+ `assets/<ns>/items/*.json` item definition synthesis and composite baking.
//!
//! Handles items whose `models/item/<name>.json` no longer exists and whose geometry or display
//! transforms are defined via `minecraft:composite`, `minecraft:special`, or `minecraft:model`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use mtk_material::MaterialResolver;
use mtk_model::{
    BakedModel, BakedModelDatabase, BlockModelJson, BuiltinModelRegistry, ItemModelSelector,
    ItemTransforms, ModelBaker, ObjAssetStore, ResolvedBlockModel,
};
use mtk_texture::AtlasAddressMap;

use super::models::is_dynamic_entity_texture;

/// Synthesizes missing `ns:item/<name>` entries in `db` from 1.21.4+ `assets/<ns>/items/*.json`
/// definitions (`minecraft:composite`, `minecraft:special`, `minecraft:model`, etc.) and compiles
/// non-trivial `select` / `condition` / `range_dispatch` trees into `BakedModel::item_selector`.
pub(crate) fn synthesize_item_definitions<F>(
    item_definitions: &BTreeMap<String, serde_json::Value>,
    db: &mut BakedModelDatabase,
    shared_resolved: &HashMap<String, Arc<ResolvedBlockModel>>,
    obj_assets: &Arc<ObjAssetStore>,
    atlas_map: Option<&AtlasAddressMap>,
    get_model: &F,
) where
    F: Fn(&str) -> Option<BlockModelJson>,
{
    for (item_id, item_def) in item_definitions {
        let (ns, name) = item_id.split_once(':').unwrap_or(("minecraft", item_id));
        let canon = format!("{ns}:item/{name}");

        let selector = ItemModelSelector::from_item_def_json(item_def);
        if let Some(ref sel) = selector {
            let mut leaf_keys = BTreeSet::new();
            sel.collect_model_keys(&mut leaf_keys);
            for leaf_key in leaf_keys {
                if db.models.contains_key(&leaf_key) {
                    continue;
                }
                if let Some(mut leaf_baked) = bake_referenced_item_def(
                    item_id,
                    &leaf_key,
                    &leaf_key,
                    db,
                    shared_resolved,
                    obj_assets,
                    get_model,
                ) {
                    finalize_baked_item(&mut leaf_baked, &leaf_key, atlas_map);
                    db.insert(leaf_key, leaf_baked);
                }
            }
        }

        if db.get(&canon).is_none() {
            let mut baked_opt: Option<BakedModel> =
                if let Some(composite_parts) = extract_composite_item_parts(item_def) {
                    bake_composite_item_parts(&canon, &composite_parts, shared_resolved, obj_assets)
                } else if let Some(raw_base) = extract_item_def_model_ref(item_def) {
                    bake_referenced_item_def(
                        item_id,
                        &canon,
                        raw_base,
                        db,
                        shared_resolved,
                        obj_assets,
                        get_model,
                    )
                } else {
                    None
                };

            if let Some(ref mut baked) = baked_opt {
                finalize_baked_item(baked, &canon, atlas_map);
                db.insert(canon.clone(), baked.clone());
                if ns == "minecraft" {
                    db.insert(format!("item/{name}"), baked.clone());
                }
            }
        }

        if let Some(sel) = selector {
            attach_selector(db, &canon, &sel);
            if ns == "minecraft" {
                attach_selector(db, &format!("item/{name}"), &sel);
            }
        }
    }
}

fn finalize_baked_item(baked: &mut BakedModel, canon: &str, atlas_map: Option<&AtlasAddressMap>) {
    baked.block_state = canon.to_string();
    if let Some(atlas) = atlas_map {
        baked.remap_to_atlas_with(|tex| {
            if is_dynamic_entity_texture(tex) {
                return None;
            }
            MaterialResolver::resolve(tex, None, atlas)
                .map(|(_, sp)| (sp.frame_0_uv_bounds, sp.chunk_id, sp.texture_id))
        });
    }
    baked.rebuild_face_buckets();
    baked.deduplicate_faces();
}

fn attach_selector(db: &mut BakedModelDatabase, key: &str, selector: &ItemModelSelector) {
    if let Some(model) = db.models.get_mut(key) {
        model.item_selector = Some(selector.clone());
    }
    if let Some(group) = db.variant_groups.get_mut(key) {
        for model in &mut group.models {
            model.item_selector = Some(selector.clone());
        }
    }
}

fn bake_referenced_item_def<F>(
    item_id: &str,
    canon: &str,
    raw_base: &str,
    db: &BakedModelDatabase,
    shared_resolved: &HashMap<String, Arc<ResolvedBlockModel>>,
    obj_assets: &Arc<ObjAssetStore>,
    get_model: &F,
) -> Option<BakedModel>
where
    F: Fn(&str) -> Option<BlockModelJson>,
{
    let base_canon = if raw_base.contains(':') {
        raw_base.to_string()
    } else {
        format!("minecraft:{raw_base}")
    };
    let is_template = base_canon.contains("/template_");

    if !is_template {
        if let Some(existing) = db.get(&base_canon) {
            return Some(existing.clone());
        }
    }

    let base_resolved = shared_resolved.get(&base_canon)?;
    let mut baker = ModelBaker::new().with_obj_assets(Arc::clone(obj_assets));
    let mut baked = if base_resolved.has_geometry() {
        Some(baker.bake_resolved_model(canon, base_resolved))
    } else {
        let bake_state =
            BuiltinModelRegistry::canonical_item_display_state(item_id, &BTreeMap::new());
        baker
            .bake_blockstate_with_entity(&bake_state, None, None, |id| get_model(id))
            .ok()
            .filter(|m| !m.elements.is_empty() || !m.obj_faces.is_empty())
            .or_else(|| db.get(item_id).cloned())
    }?;

    let mut transforms = base_resolved.transforms.clone();
    if is_template {
        BuiltinModelRegistry::adapt_item_transforms(&base_canon, &mut transforms);
    }
    if transforms != ItemTransforms::default() {
        baked.transforms = transforms;
    }
    if base_resolved.gui_light.is_some() {
        baked.gui_light = base_resolved.gui_light;
    }
    Some(baked)
}

/// Extracts `(model_id, optional_transform)` parts from a top-level `minecraft:composite` item
/// definition (e.g. `assets/minecraft/items/white_bed.json` combining `bed_head` + translated `bed_foot`).
fn extract_composite_item_parts(
    def: &serde_json::Value,
) -> Option<Vec<(String, Option<glam::Mat4>)>> {
    let model = def.get("model")?.as_object()?;
    let ty = model.get("type")?.as_str()?;
    if ty != "minecraft:composite" && ty != "composite" {
        return None;
    }
    let models = model.get("models")?.as_array()?;
    let mut parts = Vec::with_capacity(models.len());
    for entry in models {
        let obj = entry.as_object()?;
        let sub_id = obj.get("model").and_then(|v| v.as_str())?;
        let canon = if sub_id.contains(':') {
            sub_id.to_string()
        } else {
            format!("minecraft:{sub_id}")
        };
        let xform = obj
            .get("transformation")
            .and_then(parse_mojang_transformation);
        parts.push((canon, xform));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

/// Parses Mojang's `Transformation` JSON (`translation`, `left_rotation` xyzw quat, `scale`,
/// `right_rotation` xyzw quat) into a `glam::Mat4`: `T * R_left * S * R_right`.
fn parse_mojang_transformation(val: &serde_json::Value) -> Option<glam::Mat4> {
    let obj = val.as_object()?;
    let vec3 = |key: &str, default: [f32; 3]| -> glam::Vec3 {
        obj.get(key)
            .and_then(|v| v.as_array())
            .filter(|a| a.len() >= 3)
            .map(|a| {
                glam::Vec3::new(
                    a[0].as_f64().unwrap_or(default[0] as f64) as f32,
                    a[1].as_f64().unwrap_or(default[1] as f64) as f32,
                    a[2].as_f64().unwrap_or(default[2] as f64) as f32,
                )
            })
            .unwrap_or_else(|| glam::Vec3::from(default))
    };
    let quat = |key: &str| -> glam::Quat {
        obj.get(key)
            .and_then(|v| v.as_array())
            .filter(|a| a.len() >= 4)
            .map(|a| {
                glam::Quat::from_xyzw(
                    a[0].as_f64().unwrap_or(0.0) as f32,
                    a[1].as_f64().unwrap_or(0.0) as f32,
                    a[2].as_f64().unwrap_or(0.0) as f32,
                    a[3].as_f64().unwrap_or(1.0) as f32,
                )
                .normalize()
            })
            .unwrap_or(glam::Quat::IDENTITY)
    };

    let t = vec3("translation", [0.0, 0.0, 0.0]);
    let rl = quat("left_rotation");
    let s = vec3("scale", [1.0, 1.0, 1.0]);
    let rr = quat("right_rotation");

    Some(
        glam::Mat4::from_translation(t)
            * glam::Mat4::from_quat(rl)
            * glam::Mat4::from_scale(s)
            * glam::Mat4::from_quat(rr),
    )
}

fn bake_composite_item_parts(
    canon: &str,
    parts: &[(String, Option<glam::Mat4>)],
    shared_resolved: &HashMap<String, Arc<ResolvedBlockModel>>,
    obj_assets: &Arc<ObjAssetStore>,
) -> Option<BakedModel> {
    let baker = ModelBaker::new().with_obj_assets(Arc::clone(obj_assets));
    let mut combined: Option<BakedModel> = None;

    for (sub_id, xform) in parts {
        let Some(sub_resolved) = shared_resolved.get(sub_id) else {
            continue;
        };
        if !sub_resolved.has_geometry() {
            continue;
        }
        let mut sub_baked = baker.bake_resolved_model(sub_id, sub_resolved);
        if let Some(m) = xform {
            let norm_mat = glam::Mat3::from_mat4(*m).inverse().transpose();
            for el in &mut sub_baked.elements {
                let p0 = m.transform_point3(glam::Vec3::from(el.from_pos));
                let p1 = m.transform_point3(glam::Vec3::from(el.to_pos));
                el.from_pos = p0.min(p1).to_array();
                el.to_pos = p0.max(p1).to_array();
                for face in el.faces.values_mut() {
                    for v in &mut face.vertices {
                        *v = m.transform_point3(*v);
                    }
                    let n = norm_mat * face.normal;
                    if n.length_squared() > 1e-8 {
                        face.normal = n.normalize();
                    }
                }
            }
            for face in &mut sub_baked.obj_faces {
                for v in &mut face.vertices {
                    *v = m.transform_point3(*v);
                }
                let n = norm_mat * face.normal;
                if n.length_squared() > 1e-8 {
                    face.normal = n.normalize();
                }
            }
        }

        if let Some(ref mut base) = combined {
            base.elements.extend(sub_baked.elements);
            base.obj_faces.extend(sub_baked.obj_faces);
            if base.transforms == ItemTransforms::default()
                && sub_baked.transforms != ItemTransforms::default()
            {
                base.transforms = sub_baked.transforms;
            }
            if base.gui_light.is_none() {
                base.gui_light = sub_baked.gui_light;
            }
        } else {
            sub_baked.block_state = canon.to_string();
            combined = Some(sub_baked);
        }
    }

    combined
}

/// Extracts the primary model or special-renderer `base` template reference from a 1.21.4+
/// `assets/<ns>/items/*.json` definition.
fn extract_item_def_model_ref(def: &serde_json::Value) -> Option<&str> {
    fn from_model_node(node: &serde_json::Value) -> Option<&str> {
        let obj = node.as_object()?;
        if let Some(base) = obj.get("base").and_then(|v| v.as_str()) {
            return Some(base);
        }
        if let Some(model) = obj.get("model").and_then(|v| v.as_str()) {
            return Some(model);
        }
        if let Some(fallback) = obj.get("fallback") {
            if let Some(found) = from_model_node(fallback) {
                return Some(found);
            }
        }
        if let Some(on_false) = obj.get("on_false") {
            if let Some(found) = from_model_node(on_false) {
                return Some(found);
            }
        }
        if let Some(cases) = obj.get("cases").and_then(|v| v.as_array()) {
            for case in cases {
                if let Some(m) = case.get("model").and_then(from_model_node) {
                    return Some(m);
                }
            }
        }
        if let Some(entries) = obj.get("entries").and_then(|v| v.as_array()) {
            for entry in entries {
                if let Some(m) = entry.get("model").and_then(from_model_node) {
                    return Some(m);
                }
            }
        }
        None
    }
    def.get("model").and_then(from_model_node)
}
