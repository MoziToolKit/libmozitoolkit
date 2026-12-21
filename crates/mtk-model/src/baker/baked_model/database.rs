use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::model::BakedModel;
use super::variant_group::BakedVariantGroup;

/// In-memory database of baked models keyed by canonical BlockState strings.
#[derive(Debug, Clone, Default)]
pub struct BakedModelDatabase {
    pub models: HashMap<String, BakedModel>,
    pub variant_groups: HashMap<String, BakedVariantGroup>,
    /// Models that were discovered in the resource stack but could not be baked.
    ///
    /// Bake diagnostics describe one particular run, not the cached data, so they are
    /// intentionally excluded from [`BakedModelDatabase`]'s serialized form.
    bake_failures: Vec<ModelBakeFailure>,
}

/// One model that was discovered but produced no baked geometry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelBakeFailure {
    /// Canonical model identifier, e.g. `minecraft:item/shield`.
    pub key: String,
    /// Machine-readable reason, e.g. `no_geometry`, `no_texture_layers`.
    pub reason: String,
}

#[derive(Serialize)]
struct CompactDatabasePayload<'a> {
    #[serde(serialize_with = "mtk_core::serialize_sorted_map")]
    models: &'a HashMap<String, BakedModel>,
    #[serde(serialize_with = "mtk_core::serialize_sorted_map")]
    variant_groups: HashMap<String, &'a BakedVariantGroup>,
}

#[derive(Deserialize)]
struct CompactDatabaseOwnedPayload {
    models: HashMap<String, BakedModel>,
    #[serde(default)]
    variant_groups: HashMap<String, BakedVariantGroup>,
}

impl Serialize for BakedModelDatabase {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        // Only store multi-variant groups with more than 1 variant in multi_variants.
        // Single-variant groups are identical to the primary model in `models`.
        let mut multi_variants = HashMap::new();
        for (k, v) in &self.variant_groups {
            if v.models.len() > 1 {
                multi_variants.insert(k.clone(), v);
            }
        }
        let payload = CompactDatabasePayload {
            models: &self.models,
            variant_groups: multi_variants,
        };
        payload.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BakedModelDatabase {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let payload = CompactDatabaseOwnedPayload::deserialize(deserializer)?;
        let mut models = payload.models;
        let mut variant_groups = payload.variant_groups;

        // Drop empty malformed groups and ensure every valid group is present in `models`
        variant_groups.retain(|_, group| !group.is_empty());
        for (st, group) in &variant_groups {
            if !models.contains_key(st) {
                models.insert(st.clone(), group.select_primary().clone());
            }
        }

        // Reconstruct single-variant groups for states present in models but not in multi_variants
        for (st, model) in &models {
            variant_groups
                .entry(st.clone())
                .or_insert_with(|| BakedVariantGroup::single(st.clone(), model.clone()));
        }

        Ok(Self {
            models,
            variant_groups,
            bake_failures: Vec::new(),
        })
    }
}

impl BakedModelDatabase {
    pub fn new() -> Self {
        Self {
            models: HashMap::new(),
            variant_groups: HashMap::new(),
            bake_failures: Vec::new(),
        }
    }

    /// Records a model that was discovered but could not be baked into geometry.
    ///
    /// The first reason recorded for a key wins: the same model can be reached through several
    /// pipeline stages (resolution, then baking) and the earliest failure is the informative one.
    pub fn push_bake_failure(&mut self, key: impl Into<String>, reason: impl Into<String>) {
        let key = key.into();
        if self.bake_failures.iter().any(|failure| failure.key == key) {
            return;
        }
        self.bake_failures.push(ModelBakeFailure {
            key,
            reason: reason.into(),
        });
    }

    /// Models discovered in the resource stack that produced no baked geometry.
    pub fn bake_failures(&self) -> &[ModelBakeFailure] {
        &self.bake_failures
    }

    pub fn insert(&mut self, state: String, model: BakedModel) {
        self.variant_groups
            .entry(state.clone())
            .or_insert_with(|| BakedVariantGroup::single(state.clone(), model.clone()));
        self.models.insert(state, model);
    }

    /// Inserts a multi-variant group, registering its primary model into `self.models`.
    pub fn insert_variant_group(&mut self, state: String, group: BakedVariantGroup) {
        if group.is_empty() {
            return;
        }
        self.models
            .insert(state.clone(), group.select_primary().clone());
        self.variant_groups.insert(state, group);
    }

    /// Resolves the variant group for a BlockState if available.
    pub fn get_variant_group(&self, state: &str) -> Option<&BakedVariantGroup> {
        if let Some(group) = self.variant_groups.get(state) {
            return Some(group);
        }
        if let Ok(parsed) = crate::parser::blockstate::BlockState::parse(state) {
            let canon = parsed.to_canonical_string();
            if let Some(group) = self.variant_groups.get(&canon) {
                return Some(group);
            }
        }
        self.get(state)
            .and_then(|model| self.variant_groups.get(&model.block_state))
    }

    /// Remaps all baked models in the database to atlas coordinates using a lookup closure.
    pub fn remap_to_atlas_with<F>(&mut self, mut lookup_fn: F)
    where
        F: FnMut(&str) -> Option<([f32; 4], u16, u32)>,
    {
        for model in self.models.values_mut() {
            model.remap_to_atlas_with(&mut lookup_fn);
        }
        for group in self.variant_groups.values_mut() {
            group.remap_to_atlas_with(&mut lookup_fn);
        }
    }

    /// Resolves a baked model using multi-tiered smart BlockState resolution:
    /// 1. Exact string match in `self.models`.
    /// 2. Normalized match with non-geometric properties stripped (e.g. `waterlogged`, `occupied`).
    /// 3. Best compatibility subset match against variant keys for this block ID.
    /// 4. Base unparameterized block ID fallback (e.g. `minecraft:chest`).
    pub fn get(&self, state: &str) -> Option<&BakedModel> {
        // Tier 1: Fast exact match
        if let Some(model) = self.models.get(state) {
            return Some(model);
        }

        let parsed = crate::parser::blockstate::BlockState::parse(state).ok()?;
        let base_id = parsed.block_id();

        self.resolve_block_variants(&base_id, &parsed.name, &parsed.properties)
    }

    fn resolve_block_variants(
        &self,
        base_id: &str,
        short_name: &str,
        properties: &BTreeMap<String, String>,
    ) -> Option<&BakedModel> {
        let canon_str = format_canonical_blockstate(base_id, properties);

        // Tier 1.5: Canonical match (handles whitespace, property ordering, and renamed base_id)
        if let Some(model) = self.models.get(&canon_str) {
            return Some(model);
        }

        // Tier 2: Strip known non-geometric properties that never affect block model geometry in vanilla
        const NON_GEOMETRIC_PROPS: &[&str] = &[
            "power",
            "waterlogged",
            "occupied",
            "distance",
            "persistent",
            "stage",
            "unstable",
            "conditional",
            "disarmed",
        ];

        let mut has_non_geom = false;
        let mut filtered_props = properties.clone();
        for &prop in NON_GEOMETRIC_PROPS {
            if filtered_props.remove(prop).is_some() {
                has_non_geom = true;
            }
        }

        if has_non_geom {
            let canon_filtered = format_canonical_blockstate(base_id, &filtered_props);

            if let Some(model) = self.models.get(&canon_filtered) {
                return Some(model);
            }
        }

        // Helper closure to find the best compatible variant for a given base_id and property map
        let find_best_variant = |target_base_id: &str,
                                 target_props: &BTreeMap<String, String>|
         -> Option<&BakedModel> {
            let prefix = format!("{}[", target_base_id);
            let mut best_model: Option<(&str, &BakedModel)> = None;
            let mut best_score = -999999i32;

            let mut relaxed_best_model: Option<(&str, &BakedModel)> = None;
            let mut relaxed_best_score = -999999i32;

            for (key, model) in &self.models {
                if key == target_base_id {
                    let score = if target_props.is_empty() { 1000 } else { 0 };
                    if score > best_score
                        || (score == best_score
                            && best_model.is_none_or(|(bk, _)| key.as_str() < bk))
                    {
                        best_score = score;
                        best_model = Some((key.as_str(), model));
                    }
                    if score > relaxed_best_score
                        || (score == relaxed_best_score
                            && relaxed_best_model.is_none_or(|(bk, _)| key.as_str() < bk))
                    {
                        relaxed_best_score = score;
                        relaxed_best_model = Some((key.as_str(), model));
                    }
                    continue;
                }

                if key.starts_with(&prefix) && key.ends_with(']') {
                    let cand_props_str = &key[prefix.len()..key.len() - 1];
                    let mut cand_props: HashMap<&str, &str> = HashMap::new();
                    for pair in cand_props_str.split(',') {
                        if let Some((k, v)) = pair.split_once('=') {
                            cand_props.insert(k.trim(), v.trim());
                        }
                    }

                    // Compatibility check:
                    // Any property specified in target_props MUST match candidate's value if candidate defines it
                    let mut compatible = true;
                    let mut matched_keys = 0i32;
                    let mut relaxed_score = 0i32;

                    for (k, v) in target_props {
                        if NON_GEOMETRIC_PROPS.contains(&k.as_str()) {
                            continue;
                        }
                        if let Some(&cand_v) = cand_props.get(k.as_str()) {
                            if cand_v == v.as_str() {
                                matched_keys += 1;
                                relaxed_score += if k == "facing" || k == "axis" {
                                    500
                                } else {
                                    100
                                };
                            } else {
                                compatible = false;
                                if k == "facing" || k == "axis" {
                                    relaxed_score -= 300;
                                }
                            }
                        }
                    }

                    if compatible {
                        let mut score = matched_keys * 100;
                        if cand_props.len() == target_props.len() {
                            score += 1000;
                        }

                        // Score candidate properties that were NOT specified in the query:
                        // Prefer canonical vanilla default values!
                        for (cand_k, cand_v) in &cand_props {
                            if !target_props.contains_key(*cand_k) {
                                if *cand_k == "up"
                                    && (target_base_id.ends_with("_wall")
                                        || target_base_id == "wall")
                                {
                                    // In vanilla Minecraft, wall blocks default to up=true (post enabled)
                                    if *cand_v == "true" {
                                        score += 10;
                                    } else {
                                        score -= 10;
                                    }
                                } else if matches!(
                                    *cand_v,
                                    "false"
                                        | "0"
                                        | "none"
                                        | "straight"
                                        | "bottom"
                                        | "lower"
                                        | "single"
                                        | "foot"
                                        | "normal"
                                        | "y"
                                        | "north"
                                ) {
                                    score += 10;
                                } else if matches!(
                                    *cand_v,
                                    "true"
                                        | "1"
                                        | "top"
                                        | "upper"
                                        | "head"
                                        | "inner"
                                        | "outer"
                                        | "double"
                                        | "x"
                                        | "z"
                                        | "south"
                                        | "east"
                                        | "west"
                                        | "side"
                                        | "up"
                                        | "low"
                                        | "tall"
                                ) {
                                    score -= 10;
                                }
                            }
                        }

                        if score > best_score
                            || (score == best_score
                                && best_model.is_none_or(|(bk, _)| key.as_str() < bk))
                        {
                            best_score = score;
                            best_model = Some((key.as_str(), model));
                        }
                    }

                    if relaxed_score > relaxed_best_score
                        || (relaxed_score == relaxed_best_score
                            && relaxed_best_model.is_none_or(|(bk, _)| key.as_str() < bk))
                    {
                        relaxed_best_score = relaxed_score;
                        relaxed_best_model = Some((key.as_str(), model));
                    }
                }
            }

            best_model
                .or(relaxed_best_model)
                .map(|(_, model)| model)
        };

        // Tier 3: Cross-category block mappings for directional variants
        // If torch has a horizontal facing (north/south/east/west), it is a wall torch
        let namespace = base_id.split_once(':').map_or("minecraft", |(ns, _)| ns);
        if let Some(facing) = filtered_props.get("facing").map(|s| s.as_str()) {
            if matches!(facing, "north" | "south" | "east" | "west") {
                let wall_id = match short_name {
                    "torch" => Some(format!("{}:wall_torch", namespace)),
                    "soul_torch" => Some(format!("{}:soul_wall_torch", namespace)),
                    "redstone_torch" => Some(format!("{}:redstone_wall_torch", namespace)),
                    _ => None,
                };
                if let Some(wid) = wall_id {
                    if let Some(m) = find_best_variant(&wid, &filtered_props) {
                        return Some(m);
                    }
                }
            }
        }

        // Tier 3.5: Compatibility match on base_id with filtered_props
        if let Some(m) = find_best_variant(base_id, &filtered_props) {
            return Some(m);
        }

        // Also try stripped short name (e.g. without "minecraft:" namespace)
        if base_id != short_name {
            if let Some(m) = find_best_variant(short_name, &filtered_props) {
                return Some(m);
            }
        }

        // Check wall_torch -> torch if facing is up or not found
        let standing_id = match short_name {
            "wall_torch" => Some(format!("{}:torch", namespace)),
            "soul_wall_torch" => Some(format!("{}:soul_torch", namespace)),
            "redstone_wall_torch" => Some(format!("{}:redstone_torch", namespace)),
            _ => None,
        };
        if let Some(sid) = standing_id {
            let mut standing_props = filtered_props.clone();
            standing_props.remove("facing");
            if let Some(m) = find_best_variant(&sid, &standing_props) {
                return Some(m);
            }
        }

        // Tier 5: Base block ID fallback (e.g. "minecraft:chest")
        if let Some(m) = self.models.get(base_id) {
            return Some(m);
        }

        // Also try stripped short name (e.g. "chest")
        self.models.get(short_name)
    }

    /// Resolves an item model by item identifier (e.g. "minecraft:diamond_sword", "diamond_sword", "item/diamond_sword")
    /// with multi-tiered resolution and block-state fallback for block items.
    ///
    /// A caller that names an explicit `item/...` model (for example
    /// `minecraft:item/chest`) is never answered with a fuzzy blockstate variant: the
    /// block model carries block geometry and block-context display data, so substituting
    /// it makes the item render with guessed scale and orientation. Missing item models
    /// return `None` instead.
    pub fn get_item(&self, item_id: &str) -> Option<&BakedModel> {
        let clean = item_id.trim();
        if clean.is_empty() {
            return None;
        }
        if let Some(m) = self.models.get(clean) {
            return Some(m);
        }

        let (namespace, path) = match clean.split_once(':') {
            Some((ns, p)) => (ns, p),
            None => ("minecraft", clean),
        };

        let explicit_item_model = path.starts_with("item/");
        let sub_path = path.strip_prefix("item/").unwrap_or(path);

        // An explicit `item/...` request may only be answered with item-model entries.
        // Falling back to `minecraft:<name>` would silently hand back the blockstate entry,
        // whose geometry and display data belong to block rendering.
        if explicit_item_model {
            for cand in [
                format!("{}:item/{}", namespace, sub_path),
                format!("item/{}", sub_path),
            ] {
                if let Some(m) = self.models.get(&cand) {
                    return Some(m);
                }
            }
            return None;
        }

        let candidates = [
            format!("{}:item/{}", namespace, sub_path),
            format!("{}:{}", namespace, sub_path),
            format!("item/{}", sub_path),
            sub_path.to_string(),
        ];
        for cand in &candidates {
            if let Some(m) = self.models.get(cand) {
                return Some(m);
            }
        }

        // Bare block ids may resolve a representative blockstate variant (e.g.
        // `minecraft:chest` has no unparameterised state) because that is the correct
        // geometry for a block item.
        self.get(clean)
    }

    pub fn len(&self) -> usize {
        self.models.len()
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.models.keys()
    }

    /// Bakes a tiled showcase gallery of item models into one combined mesh.
    pub fn build_items_gallery(
        &self,
        columns: usize,
        spacing: f32,
        vertical: bool,
        filter_mode: &str,
        weld: bool,
    ) -> (mtk_core::MeshData, Vec<String>, usize) {
        let mut item_keys: Vec<String> = self
            .models
            .keys()
            .filter(|k| k.starts_with("minecraft:item/") || k.contains(":item/"))
            .cloned()
            .collect();
        item_keys.sort();

        let cols = columns.max(1);
        let mut gallery_mesh = mtk_core::MeshData::new();
        gallery_mesh.uv_layout = mtk_core::UvLayout::PerLoop;
        let mut all_textures: Vec<String> = Vec::new();
        let mut total_items = 0usize;

        let mode = filter_mode.to_lowercase();

        for key in item_keys {
            let Some(baked) = self.get(&key) else {
                continue;
            };
            let effective = baked.prepare_for_meshing(true);
            let (mut item_mesh, textures) = effective.to_mesh_with_textures(false);
            if item_mesh.is_empty() {
                continue;
            }

            let has_item_tex = textures
                .iter()
                .any(|t| t.contains(":item/") || t.starts_with("item/"));
            let has_block_tex = textures
                .iter()
                .any(|t| t.contains(":block/") || t.starts_with("block/"));

            let should_skip = (mode == "items_only" && (!has_item_tex || has_block_tex))
                || (mode == "blocks_only" && (!has_block_tex || has_item_tex));
            if should_skip {
                continue;
            }

            if weld {
                item_mesh.weld_vertices(1e-4, mtk_core::WeldMode::Manifold);
            }

            let col = total_items % cols;
            let row = total_items / cols;
            let offset_x = (col as f32) * spacing;
            let offset_y = -(row as f32) * spacing;

            for p in &mut item_mesh.positions {
                *p = if vertical {
                    [p[0] + offset_x, p[2], p[1] + offset_y]
                } else {
                    [p[0] + offset_x, p[1] + offset_y, p[2]]
                };
            }

            if vertical {
                for n in &mut item_mesh.normals {
                    *n = [n[0], n[2], n[1]];
                }
            }

            gallery_mesh.append_mesh(&item_mesh);

            for t in textures {
                if !all_textures.contains(&t) {
                    all_textures.push(t);
                }
            }

            total_items += 1;
        }

        (gallery_mesh, all_textures, total_items)
    }
}

fn format_canonical_blockstate(base_id: &str, props: &BTreeMap<String, String>) -> String {
    if props.is_empty() {
        base_id.to_string()
    } else {
        let props_str: Vec<String> = props.iter().map(|(k, v)| format!("{}={}", k, v)).collect();
        format!("{}[{}]", base_id, props_str.join(","))
    }
}

#[cfg(test)]
#[path = "database_tests.rs"]
mod tests;
