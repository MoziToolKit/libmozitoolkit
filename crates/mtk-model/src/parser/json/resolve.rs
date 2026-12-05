use std::collections::{HashMap, HashSet};

use crate::error::ModelError;
use crate::parser::mod_loaders::{
    compose_optional_mat4, is_composite_loader, is_obj_loader, model_namespace, ResolvedObjSpec,
};

use super::display::{ItemTransformJson, ItemTransforms, ItemTransformsJson, ModelTransform};
use super::resolved::{ResolvedBlockModel, ResolvedElement, ResolvedFace};
use super::schema::{BlockModelJson, TextureValue};

const MAX_PARENT_DEPTH: usize = 32;

impl BlockModelJson {
    /// Fully resolves the inheritance tree using a parent loader callback.
    pub fn resolve_hierarchy<F>(
        &self,
        current_model_id: &str,
        mut parent_loader: F,
    ) -> Result<ResolvedBlockModel, ModelError>
    where
        F: FnMut(&str) -> Option<BlockModelJson>,
    {
        self.resolve_hierarchy_dyn(current_model_id, &mut parent_loader, false)
    }

    fn resolve_hierarchy_dyn(
        &self,
        current_model_id: &str,
        parent_loader: &mut dyn FnMut(&str) -> Option<BlockModelJson>,
        skip_unresolved_dict_vars: bool,
    ) -> Result<ResolvedBlockModel, ModelError> {
        let mut visited = HashSet::new();
        visited.insert(current_model_id.to_string());

        let mut raw_textures = self.textures.clone().unwrap_or_default();
        let mut elements = self.elements.clone();
        let mut ambientocclusion = self.ambientocclusion;
        let mut gui_light = self.gui_light;
        let mut overrides = self.overrides.clone();
        let mut loader_name = self
            .loader
            .clone()
            .or_else(|| self.porting_lib_loader.clone());
        let mut obj_model = self.model.clone();
        let mut mtl_override = self.mtl_override.clone();
        let mut flip_v = self.flip_v;
        let mut visibility = self.visibility.clone().unwrap_or_default();
        let mut children = self.children.clone();
        let mut item_render_order = self.item_render_order.clone();
        let mut root_transform = self.transform.as_ref().map(|t| t.to_mat4().to_cols_array());
        let mut extra = self.extra.clone();

        let mut display_chain: Vec<ItemTransformsJson> = Vec::new();
        if let Some(ref d) = self.display {
            display_chain.push(d.clone());
        }

        let mut curr_parent = self.parent.clone();
        let mut depth = 0;

        while let Some(parent_id) = curr_parent {
            depth += 1;
            if depth > MAX_PARENT_DEPTH || visited.contains(&parent_id) {
                return Err(ModelError::CircularParentHierarchy(parent_id));
            }
            visited.insert(parent_id.clone());

            let parent_model = parent_loader(&parent_id).unwrap_or_default();

            if let Some(ref p_textures) = parent_model.textures {
                for (k, v) in p_textures {
                    raw_textures.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }

            let has_custom_geom_loader = loader_name
                .as_deref()
                .map(|l| is_obj_loader(l) || is_composite_loader(l))
                .unwrap_or(false);
            let has_local_geom = elements.is_some()
                || obj_model.is_some()
                || children.is_some()
                || has_custom_geom_loader;
            if !has_local_geom {
                if let Some(ref p_elems) = parent_model.elements {
                    elements = Some(p_elems.clone());
                }
                let p_loader = parent_model
                    .loader
                    .clone()
                    .or_else(|| parent_model.porting_lib_loader.clone());
                if p_loader.is_some()
                    || parent_model.model.is_some()
                    || parent_model.children.is_some()
                {
                    if p_loader.is_some() {
                        loader_name = p_loader;
                    }
                    obj_model = parent_model.model.clone();
                    if mtl_override.is_none() {
                        mtl_override = parent_model.mtl_override.clone();
                    }
                    if flip_v.is_none() {
                        flip_v = parent_model.flip_v;
                    }
                    if let Some(ref p_vis) = parent_model.visibility {
                        for (k, &v) in p_vis {
                            visibility.entry(k.clone()).or_insert(v);
                        }
                    }
                    children = parent_model.children.clone();
                    if item_render_order.is_none() {
                        item_render_order = parent_model.item_render_order.clone();
                    }
                }
            }
            if let Some(ref p_tf) = parent_model.transform {
                root_transform =
                    compose_optional_mat4(Some(p_tf.to_mat4().to_cols_array()), root_transform);
            }

            if ambientocclusion.is_none() && parent_model.ambientocclusion.is_some() {
                ambientocclusion = parent_model.ambientocclusion;
            }
            if gui_light.is_none() && parent_model.gui_light.is_some() {
                gui_light = parent_model.gui_light;
            }
            if overrides.is_none() && parent_model.overrides.is_some() {
                overrides = parent_model.overrides.clone();
            }
            if let Some(ref d) = parent_model.display {
                display_chain.push(d.clone());
            }
            for (k, v) in &parent_model.extra {
                extra.entry(k.clone()).or_insert_with(|| v.clone());
            }

            curr_parent = parent_model.parent;
        }

        let find_slot = |extractor: fn(&ItemTransformsJson) -> Option<ItemTransformJson>| -> Option<ModelTransform> {
            for d in &display_chain {
                if let Some(t) = extractor(d) {
                    return Some(t.to_model_transform());
                }
            }
            None
        };

        let thirdperson_righthand = find_slot(|d| d.thirdperson_righthand);
        let thirdperson_lefthand = find_slot(|d| d.thirdperson_lefthand).or(thirdperson_righthand);
        let firstperson_righthand = find_slot(|d| d.firstperson_righthand);
        let firstperson_lefthand = find_slot(|d| d.firstperson_lefthand).or(firstperson_righthand);
        let resolved_transforms = ItemTransforms {
            thirdperson_righthand,
            thirdperson_lefthand,
            firstperson_righthand,
            firstperson_lefthand,
            head: find_slot(|d| d.head),
            gui: find_slot(|d| d.gui),
            ground: find_slot(|d| d.ground),
            fixed: find_slot(|d| d.fixed),
            on_shelf: find_slot(|d| d.on_shelf),
        };

        let eff_loader = loader_name.as_deref().unwrap_or("");
        let is_obj = is_obj_loader(eff_loader) || (eff_loader.is_empty() && obj_model.is_some());
        let is_composite =
            is_composite_loader(eff_loader) || (eff_loader.is_empty() && children.is_some());
        let allow_unresolved_dict_vars = skip_unresolved_dict_vars || is_obj || is_composite;

        let mut resolved_textures = HashMap::new();
        for (k, val) in &raw_textures {
            match Self::resolve_texture_value(val.as_str(), &raw_textures) {
                Ok(final_tex) => {
                    resolved_textures.insert(k.clone(), final_tex);
                }
                Err(ModelError::UnresolvedTextureVariable(_)) if allow_unresolved_dict_vars => {}
                Err(e) => return Err(e),
            }
        }

        let mut resolved_elements = if let Some(elems) = elements {
            let mut res_elems = Vec::with_capacity(elems.len());
            for elem in elems {
                let elem_emission = elem.light_emission.unwrap_or(0);
                let mut res_faces = HashMap::with_capacity(elem.faces.len());
                for (dir, face) in elem.faces {
                    let final_tex = Self::resolve_texture_value(&face.texture, &raw_textures)
                        .unwrap_or_else(|_| face.texture.trim_start_matches('#').to_string());
                    res_faces.insert(
                        dir,
                        ResolvedFace {
                            uv: face.uv,
                            texture: final_tex,
                            cullface: face.cullface,
                            rotation: face.rotation.unwrap_or(0),
                            tintindex: face.tintindex.unwrap_or(-1),
                        },
                    );
                }
                res_elems.push(ResolvedElement {
                    from: elem.from,
                    to: elem.to,
                    rotation: elem.rotation,
                    transform: elem.transform,
                    root_transform,
                    shade: elem.shade.unwrap_or(true),
                    light_emission: elem_emission,
                    faces: res_faces,
                });
            }
            res_elems
        } else {
            Vec::new()
        };

        let mut obj_specs = Vec::new();
        if is_obj {
            if let Some(model_path) = obj_model {
                obj_specs.push(ResolvedObjSpec {
                    model_path,
                    fallback_namespace: model_namespace(current_model_id),
                    mtl_override,
                    flip_v: flip_v.unwrap_or(eff_loader == "immersiveengineering:ie_obj"),
                    visibility,
                    textures: resolved_textures.clone(),
                    root_transform,
                });
            }
        }

        if is_composite {
            if let Some(mut children_map) = children {
                let mut ordered_keys: Vec<String> = Vec::new();
                if let Some(ref order) = item_render_order {
                    for key in order {
                        if children_map.contains_key(key) && !ordered_keys.contains(key) {
                            ordered_keys.push(key.clone());
                        }
                    }
                }
                let mut remaining: Vec<String> = children_map
                    .keys()
                    .filter(|k| !ordered_keys.contains(k))
                    .cloned()
                    .collect();
                remaining.sort();
                ordered_keys.extend(remaining);

                for child_key in ordered_keys {
                    let Some(mut child_model) = children_map.remove(&child_key) else {
                        continue;
                    };
                    if !raw_textures.is_empty() {
                        let c_tex = child_model.textures.get_or_insert_with(HashMap::new);
                        for (k, v) in &raw_textures {
                            c_tex.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                    let child_id = format!("{current_model_id}#{child_key}");
                    let child_resolved =
                        child_model.resolve_hierarchy_dyn(&child_id, parent_loader, true)?;
                    for mut el in child_resolved.elements {
                        el.root_transform =
                            compose_optional_mat4(root_transform, el.root_transform);
                        resolved_elements.push(el);
                    }
                    for mut spec in child_resolved.obj_specs {
                        spec.root_transform =
                            compose_optional_mat4(root_transform, spec.root_transform);
                        obj_specs.push(spec);
                    }
                }
            }
        }

        Ok(ResolvedBlockModel {
            ambientocclusion: ambientocclusion.unwrap_or(true),
            gui_light,
            textures: resolved_textures,
            elements: resolved_elements,
            obj_specs,
            transforms: resolved_transforms,
            overrides: overrides.unwrap_or_default(),
            extra,
        })
    }

    /// Recursively resolves a `#texture` variable to its terminal path.
    pub fn resolve_texture_value(
        target: &str,
        textures: &HashMap<String, TextureValue>,
    ) -> Result<String, ModelError> {
        let mut curr = target;
        let mut visited = HashSet::new();

        loop {
            let var_name = if let Some(v) = curr.strip_prefix('#') {
                v
            } else if textures.contains_key(curr) && !curr.contains('/') && !curr.contains(':') {
                curr
            } else {
                break;
            };

            if visited.contains(var_name) {
                return Err(ModelError::CyclicTextureVariable(var_name.to_string()));
            }
            visited.insert(var_name.to_string());

            if let Some(next_val) = textures.get(var_name) {
                curr = next_val.as_str();
            } else {
                return Err(ModelError::UnresolvedTextureVariable(var_name.to_string()));
            }
        }

        Ok(Self::normalize_texture(curr))
    }

    /// Normalizes texture identifier into "namespace:block/name" form.
    pub fn normalize_texture(tex: &str) -> String {
        if tex.is_empty() || tex.starts_with('#') {
            return tex.to_string();
        }
        let (ns, path) = if let Some((ns, p)) = tex.split_once(':') {
            (ns, p)
        } else {
            ("minecraft", tex)
        };
        if !path.contains('/') {
            format!("{}:block/{}", ns, path)
        } else {
            format!("{}:{}", ns, path)
        }
    }
}
