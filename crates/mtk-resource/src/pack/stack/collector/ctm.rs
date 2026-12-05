use std::collections::{BTreeMap, HashMap};

use crate::ctm::formats::{chisel, fusion, optifine};
use crate::ctm::{ConnectLogic, CtmConnectPredicate, CtmRule, CtmSolver};
use crate::error::ResourceError;
use crate::identifier::{ResourceFilterSection, ResourceLocation, DEFAULT_NAMESPACE};

use super::super::is_filtered_asset_path;
use super::super::ResourcePackStack;

impl ResourcePackStack {
    /// Scan all active resource packs in stack order and load all OptiFine / Continuity / Chisel /
    /// Fusion CTM rules, preserving per-pack priority, `pack.mcmeta` filters, and `resourceCondition`.
    pub fn load_ctm_rules(&self) -> Result<Vec<CtmRule>, ResourceError> {
        let mut rules = Vec::new();
        let mut chisel_entries: Vec<(i32, chisel::ChiselParsedEntry)> = Vec::new();
        let mut seen_files: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut active_filters: Vec<&ResourceFilterSection> = Vec::new();

        let pack_count = self.packs.len();
        let base_pack_idx = self
            .packs
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, pack)| pack.vanilla_version().map(|_| idx))
            .or_else(|| pack_count.checked_sub(1));

        for (pack_idx, pack) in self.packs.iter().enumerate() {
            let pack_priority = (pack_count - 1 - pack_idx) as i32;
            let mut pack_files = pack.list_files("assets/");
            pack_files.sort();
            let mut fusion_rule_indices: Vec<usize> = Vec::new();
            let mut candidate_model_files: Vec<String> = Vec::new();

            for file in pack_files {
                if active_filters
                    .iter()
                    .any(|f| is_filtered_asset_path(f, &file))
                {
                    continue;
                }

                if file.ends_with(".properties") {
                    if !file.contains("/optifine/ctm/")
                        && !file.contains("/mcpatcher/ctm/")
                        && !file.contains("/textures/")
                    {
                        continue;
                    }
                    if !seen_files.insert(file.clone()) {
                        continue;
                    }

                    if let Some(bytes) = pack.open(&file)? {
                        if let Ok(content) = std::str::from_utf8(&bytes) {
                            let parts: Vec<&str> = file.split('/').collect();
                            let namespace = if parts.len() > 1 {
                                parts[1]
                            } else {
                                DEFAULT_NAMESPACE
                            };
                            let rel_path = parts[2..].join("/");
                            if let Some((mut rule, resource_condition)) =
                                optifine::parse_ctm_properties_with_condition(
                                    &rel_path, namespace, content,
                                )
                            {
                                if let Some(ref cond) = resource_condition {
                                    if !self.satisfies_resource_condition(cond, base_pack_idx) {
                                        continue;
                                    }
                                }
                                rule.pack_priority = pack_priority;
                                rules.push(rule);
                            }
                        }
                    }
                } else if file.ends_with(".png.mcmeta") && file.contains("/textures/") {
                    if !seen_files.insert(file.clone()) {
                        continue;
                    }
                    if let Some(base_sprite) =
                        ResourceLocation::from_asset_path(&file, "textures", "png.mcmeta")
                    {
                        if let Some(bytes) = pack.open(&file)? {
                            if let Some(entry) =
                                chisel::parse_chisel_ctm_mcmeta(&base_sprite, &file, &bytes)
                            {
                                chisel_entries.push((pack_priority, entry));
                            } else {
                                let png_dims = file
                                    .strip_suffix(".mcmeta")
                                    .and_then(|png_path| pack.open(png_path).ok().flatten())
                                    .and_then(|png_bytes| read_png_dimensions(&png_bytes));
                                if let Some(mut fusion_rule) = fusion::parse_fusion_ctm_mcmeta(
                                    &base_sprite,
                                    &file,
                                    &bytes,
                                    png_dims,
                                ) {
                                    fusion_rule.pack_priority = pack_priority;
                                    fusion_rule_indices.push(rules.len());
                                    rules.push(fusion_rule);
                                }
                            }
                        }
                    }
                } else if file.ends_with(".json") && file.contains("/models/block/") {
                    candidate_model_files.push(file);
                }
            }

            if !fusion_rule_indices.is_empty() && !candidate_model_files.is_empty() {
                let mut model_preds: HashMap<ResourceLocation, CtmConnectPredicate> =
                    HashMap::new();
                for model_file in candidate_model_files {
                    if let Some(bytes) = pack.open(&model_file)? {
                        for (tex_loc, pred) in fusion::extract_fusion_model_connections(&bytes) {
                            model_preds.entry(tex_loc).or_insert(pred);
                        }
                    }
                }
                if !model_preds.is_empty() {
                    for idx in fusion_rule_indices {
                        let rule = &mut rules[idx];
                        if let Some(base_sprite) = rule.match_tiles.first() {
                            if let Some(pred) = model_preds.get(base_sprite) {
                                rule.connect_logic = ConnectLogic::Predicate(pred.clone());
                            }
                        }
                    }
                }
            }

            if let Some(filter) = pack.filter() {
                if filter.is_active() {
                    active_filters.push(filter);
                }
            }
        }

        if !chisel_entries.is_empty() {
            let mut by_pack: BTreeMap<i32, Vec<chisel::ChiselParsedEntry>> = BTreeMap::new();
            for (prio, entry) in chisel_entries {
                by_pack.entry(prio).or_default().push(entry);
            }
            for (prio, entries) in by_pack {
                for mut rule in chisel::finalize_chisel_entries(entries) {
                    rule.pack_priority = prio;
                    rules.push(rule);
                }
            }
        }

        rules.sort_by(|a, b| a.cmp_precedence(b));
        Ok(rules)
    }

    fn satisfies_resource_condition(&self, condition: &str, base_pack_idx: Option<usize>) -> bool {
        for raw_entry in condition.trim().split('|') {
            let entry = raw_entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (res_str, pack_constraint) = match entry.split_once('@') {
                Some((r, p)) => (r.trim(), Some(p.trim())),
                None => (entry, None),
            };
            let Ok(loc) = ResourceLocation::parse(res_str) else {
                continue;
            };
            let asset_path = format!("assets/{}/{}", loc.namespace, loc.path);
            let Ok(Some((winner_idx, _))) = self.open_asset_with_pack_index(&asset_path) else {
                continue;
            };
            match pack_constraint {
                None | Some("default") => {
                    if Some(winner_idx) != base_pack_idx {
                        return false;
                    }
                }
                Some(expected_pack) => {
                    if self.packs.get(winner_idx).map(|p| p.name()) != Some(expected_pack) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Constructs an indexed `CtmSolver` containing all active CTM rules loaded from this stack.
    pub fn build_ctm_solver(&self) -> Result<CtmSolver, ResourceError> {
        Ok(CtmSolver::new(self.load_ctm_rules()?))
    }
}

fn read_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}
