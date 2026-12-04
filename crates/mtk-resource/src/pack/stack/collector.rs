use super::sprite::{
    is_companion_asset_path, DiscoveredSprite, PalettedPermutationSpec, PbrCompanions,
    UnstitchRegionSpec,
};
use super::ResourcePackStack;
use crate::atlas::{AtlasDefinition, AtlasSource};
use crate::error::ResourceError;
use crate::identifier::ResourceLocation;
use std::collections::{BTreeMap, HashMap};

enum PendingSprite {
    Direct {
        texture_location: ResourceLocation,
    },
    Unstitch {
        texture_location: ResourceLocation,
        region: UnstitchRegionSpec,
    },
    Paletted {
        texture_location: ResourceLocation,
        palette_key: ResourceLocation,
        permutation: ResourceLocation,
    },
}

impl ResourcePackStack {
    /// Scan all active resource packs in stack order and load all OptiFine / Continuity / Chisel
    /// CTM rules, preserving per-pack priority, `pack.mcmeta` filters, and `resourceCondition`.
    pub fn load_ctm_rules(&self) -> Result<Vec<crate::ctm::CtmRule>, ResourceError> {
        let mut rules = Vec::new();
        let mut chisel_entries: Vec<(i32, crate::ctm::mcmeta::ChiselParsedEntry)> = Vec::new();
        let mut seen_files: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut active_filters: Vec<&crate::identifier_pattern::ResourceFilterSection> = Vec::new();

        let pack_count = self.packs.len();
        let base_pack_idx = self
            .packs
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, pack)| pack.vanilla_version().map(|_| idx))
            .or_else(|| pack_count.checked_sub(1));

        // Walk highest-priority pack first (index 0 -> pack_priority = pack_count - 1).
        for (pack_idx, pack) in self.packs.iter().enumerate() {
            let pack_priority = (pack_count - 1 - pack_idx) as i32;
            let mut pack_files = pack.list_files("assets/");
            pack_files.sort();
            let mut fusion_rule_indices: Vec<usize> = Vec::new();
            let mut candidate_model_files: Vec<String> = Vec::new();

            for file in pack_files {
                // Skip if a higher-priority pack hid this path via `filter.block` or already
                // provided the exact same file path.
                if active_filters
                    .iter()
                    .any(|f| super::is_filtered_asset_path(f, &file))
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
                                crate::identifier::DEFAULT_NAMESPACE
                            };
                            let rel_path = parts[2..].join("/");
                            if let Some((mut rule, resource_condition)) =
                                crate::ctm::parser::parse_ctm_properties_with_condition(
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
                            if let Some(entry) = crate::ctm::mcmeta::parse_chisel_ctm_mcmeta(
                                &base_sprite,
                                &file,
                                &bytes,
                            ) {
                                chisel_entries.push((pack_priority, entry));
                            } else {
                                let png_dims = file
                                    .strip_suffix(".mcmeta")
                                    .and_then(|png_path| pack.open(png_path).ok().flatten())
                                    .and_then(|png_bytes| read_png_dimensions(&png_bytes));
                                if let Some(mut fusion_rule) =
                                    crate::ctm::mcmeta::parse_fusion_ctm_mcmeta(
                                        &base_sprite,
                                        &file,
                                        &bytes,
                                        png_dims,
                                    )
                                {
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

            // Fusion models (`"loader": "fusion:model"`) can specify `"connections"` per texture
            // separately from the `.png.mcmeta` layout. Bind them only when this pack has Fusion rules.
            if !fusion_rule_indices.is_empty() && !candidate_model_files.is_empty() {
                let mut model_preds: HashMap<ResourceLocation, crate::ctm::CtmConnectPredicate> =
                    HashMap::new();
                for model_file in candidate_model_files {
                    if let Some(bytes) = pack.open(&model_file)? {
                        for (tex_loc, pred) in
                            crate::ctm::predicates::extract_fusion_model_connections(&bytes)
                        {
                            model_preds.entry(tex_loc).or_insert(pred);
                        }
                    }
                }
                if !model_preds.is_empty() {
                    for idx in fusion_rule_indices {
                        let rule = &mut rules[idx];
                        // Fusion `ConnectingTextureType.java:168`: model predicate takes precedence
                        // over `.mcmeta` fallback when present.
                        if let Some(base_tile) = rule.match_tiles.first() {
                            if let Some(pred) = model_preds.get(base_tile) {
                                rule.connect_logic =
                                    crate::ctm::ConnectLogic::Predicate(pred.clone());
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

        // Preserve pack_priority on finalized Chisel rules by grouping by pack_priority or tagging.
        if !chisel_entries.is_empty() {
            let mut by_pack: BTreeMap<i32, Vec<crate::ctm::mcmeta::ChiselParsedEntry>> =
                BTreeMap::new();
            for (prio, entry) in chisel_entries {
                by_pack.entry(prio).or_default().push(entry);
            }
            for (prio, entries) in by_pack {
                for mut rule in crate::ctm::mcmeta::finalize_chisel_entries(entries) {
                    rule.pack_priority = prio;
                    rules.push(rule);
                }
            }
        }

        rules.sort_by(|a, b| a.cmp_precedence(b));
        Ok(rules)
    }

    /// Evaluates Continuity's `resourceCondition` (`<res>@<pack>|<res2>@<pack2>`).
    ///
    /// `@default` (or omitted) requires that the winning provider of `<res>` in this stack is the
    /// base Vanilla pack (so overriding the vanilla texture in a higher pack disables the rule).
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
    pub fn build_ctm_solver(&self) -> Result<crate::ctm::CtmSolver, ResourceError> {
        Ok(crate::ctm::CtmSolver::new(self.load_ctm_rules()?))
    }

    /// Collect and expand all Sprite references declared in an AtlasDefinition into discrete
    /// `DiscoveredSprite`s, matching `Minecraft_Source/.../atlas/SpriteSourceList.java`.
    ///
    /// Sources execute in list order against one shared `BTreeMap<ResourceLocation, PendingSprite>`:
    /// later sources overwrite earlier entries with the same `sprite_id`, and `Filter` removes
    /// matching entries collected so far.
    pub fn collect_sprites_for_atlas(
        &self,
        definition: &AtlasDefinition,
    ) -> Result<Vec<DiscoveredSprite>, ResourceError> {
        let all_files = self.list_asset_files("assets/");
        let texture_locs: Vec<ResourceLocation> = all_files
            .iter()
            .filter(|file| file.ends_with(".png") && !is_companion_asset_path(file))
            .filter_map(|file| ResourceLocation::from_asset_path(file, "textures", "png"))
            .collect();

        let mut pending: BTreeMap<ResourceLocation, PendingSprite> = BTreeMap::new();

        for source in &definition.sources {
            match source {
                AtlasSource::Directory {
                    source: dir_src,
                    prefix,
                } => {
                    let dir_prefix = if dir_src.is_empty() {
                        String::new()
                    } else {
                        format!("{dir_src}/")
                    };
                    for tex_loc in &texture_locs {
                        let matches = if dir_src.is_empty() {
                            true
                        } else {
                            tex_loc.path == *dir_src || tex_loc.path.starts_with(&dir_prefix)
                        };
                        if !matches {
                            continue;
                        }
                        let short = if dir_src.is_empty() {
                            tex_loc.path.as_str()
                        } else if tex_loc.path == *dir_src {
                            ""
                        } else {
                            tex_loc
                                .path
                                .strip_prefix(&dir_prefix)
                                .unwrap_or(&tex_loc.path)
                        };
                        let sprite_id =
                            ResourceLocation::new(&tex_loc.namespace, format!("{prefix}{short}"));
                        pending.insert(
                            sprite_id,
                            PendingSprite::Direct {
                                texture_location: tex_loc.clone(),
                            },
                        );
                    }
                }

                AtlasSource::Single { resource, sprite } => {
                    let sprite_id = sprite.clone().unwrap_or_else(|| resource.clone());
                    pending.insert(
                        sprite_id,
                        PendingSprite::Direct {
                            texture_location: resource.clone(),
                        },
                    );
                }

                AtlasSource::Unstitch {
                    resource,
                    divisor_x,
                    divisor_y,
                    regions,
                } => {
                    for region in regions {
                        pending.insert(
                            region.sprite.clone(),
                            PendingSprite::Unstitch {
                                texture_location: resource.clone(),
                                region: UnstitchRegionSpec {
                                    x: region.x,
                                    y: region.y,
                                    width: region.width,
                                    height: region.height,
                                    divisor_x: *divisor_x,
                                    divisor_y: *divisor_y,
                                },
                            },
                        );
                    }
                }

                AtlasSource::PalettedPermutations {
                    palette_key,
                    permutations,
                    textures,
                    separator,
                } => {
                    let mut sorted_perms: Vec<(&String, &ResourceLocation)> =
                        permutations.iter().collect();
                    sorted_perms.sort_by(|a, b| a.0.cmp(b.0));

                    for tex_loc in textures {
                        for (perm_name, perm_loc) in &sorted_perms {
                            let sprite_id = ResourceLocation::new(
                                &tex_loc.namespace,
                                format!("{}{}{}", tex_loc.path, separator, perm_name),
                            );
                            pending.insert(
                                sprite_id,
                                PendingSprite::Paletted {
                                    texture_location: tex_loc.clone(),
                                    palette_key: palette_key.clone(),
                                    permutation: (*perm_loc).clone(),
                                },
                            );
                        }
                    }
                }

                AtlasSource::Filter { pattern } => {
                    pending.retain(|sprite_id, _| !pattern.matches(sprite_id));
                }
            }
        }

        self.materialize_pending_sprites(pending)
    }

    /// Collect atlas sprites including all sub-tiles referenced by active CTM rules.
    pub fn collect_sprites_including_ctm(
        &self,
        definition: &AtlasDefinition,
        ctm_rules: &[crate::ctm::CtmRule],
    ) -> Result<Vec<DiscoveredSprite>, ResourceError> {
        let mut results = self.collect_sprites_for_atlas(definition)?;
        let mut seen: std::collections::HashSet<ResourceLocation> =
            results.iter().map(|s| s.sprite_id.clone()).collect();

        let mut extra_locs: Vec<ResourceLocation> = Vec::new();
        for rule in ctm_rules {
            for tile_loc in rule.tiles.iter().flatten() {
                if seen.insert(tile_loc.clone()) {
                    extra_locs.push(tile_loc.clone());
                }
            }
        }
        extra_locs.sort();

        for tile_loc in extra_locs {
            let companions = self.resolve_pbr_companions(&tile_loc)?;
            if companions.albedo.is_some() {
                results.push(DiscoveredSprite {
                    sprite_id: tile_loc.clone(),
                    texture_location: tile_loc,
                    raw_albedo: companions.albedo,
                    raw_normal: companions.normal,
                    raw_specular: companions.specular,
                    raw_overlay: companions.overlay,
                    raw_emissive: companions.emissive,
                    metadata: companions.mcmeta,
                    emissive_metadata: companions.emissive_mcmeta,
                    unstitch: None,
                    palette: None,
                });
            }
        }

        Ok(results)
    }

    fn materialize_pending_sprites(
        &self,
        pending: BTreeMap<ResourceLocation, PendingSprite>,
    ) -> Result<Vec<DiscoveredSprite>, ResourceError> {
        let mut companion_cache: HashMap<ResourceLocation, PbrCompanions> = HashMap::new();
        let mut raw_tex_cache: HashMap<ResourceLocation, Option<Vec<u8>>> = HashMap::new();
        let mut results = Vec::with_capacity(pending.len());

        for (sprite_id, entry) in pending {
            match entry {
                PendingSprite::Direct { texture_location } => {
                    let companions = resolve_cached(self, &mut companion_cache, &texture_location)?;
                    if companions.albedo.is_none() {
                        continue;
                    }
                    results.push(DiscoveredSprite {
                        sprite_id,
                        texture_location,
                        raw_albedo: companions.albedo.clone(),
                        raw_normal: companions.normal.clone(),
                        raw_specular: companions.specular.clone(),
                        raw_overlay: companions.overlay.clone(),
                        raw_emissive: companions.emissive.clone(),
                        metadata: companions.mcmeta.clone(),
                        emissive_metadata: companions.emissive_mcmeta.clone(),
                        unstitch: None,
                        palette: None,
                    });
                }
                PendingSprite::Unstitch {
                    texture_location,
                    region,
                } => {
                    let companions = resolve_cached(self, &mut companion_cache, &texture_location)?;
                    if companions.albedo.is_none() {
                        continue;
                    }
                    results.push(DiscoveredSprite {
                        sprite_id,
                        texture_location,
                        raw_albedo: companions.albedo.clone(),
                        raw_normal: companions.normal.clone(),
                        raw_specular: companions.specular.clone(),
                        raw_overlay: companions.overlay.clone(),
                        raw_emissive: companions.emissive.clone(),
                        metadata: None,
                        emissive_metadata: None,
                        unstitch: Some(region),
                        palette: None,
                    });
                }
                PendingSprite::Paletted {
                    texture_location,
                    palette_key,
                    permutation,
                } => {
                    let Some(key_bytes) = open_raw_cached(self, &mut raw_tex_cache, &palette_key)?
                    else {
                        continue;
                    };
                    let Some(perm_bytes) = open_raw_cached(self, &mut raw_tex_cache, &permutation)?
                    else {
                        continue;
                    };
                    let companions = resolve_cached(self, &mut companion_cache, &texture_location)?;
                    if companions.albedo.is_none() {
                        continue;
                    }
                    results.push(DiscoveredSprite {
                        sprite_id,
                        texture_location,
                        raw_albedo: companions.albedo.clone(),
                        raw_normal: companions.normal.clone(),
                        raw_specular: companions.specular.clone(),
                        raw_overlay: companions.overlay.clone(),
                        raw_emissive: companions.emissive.clone(),
                        metadata: companions.mcmeta.clone(),
                        emissive_metadata: companions.emissive_mcmeta.clone(),
                        unstitch: None,
                        palette: Some(PalettedPermutationSpec {
                            raw_palette_key: key_bytes,
                            raw_permutation: perm_bytes,
                        }),
                    });
                }
            }
        }

        Ok(results)
    }
}

fn resolve_cached<'a>(
    stack: &ResourcePackStack,
    cache: &'a mut HashMap<ResourceLocation, PbrCompanions>,
    loc: &ResourceLocation,
) -> Result<&'a PbrCompanions, ResourceError> {
    if !cache.contains_key(loc) {
        let companions = stack.resolve_pbr_companions(loc)?;
        cache.insert(loc.clone(), companions);
    }
    Ok(&cache[loc])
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

fn open_raw_cached(
    stack: &ResourcePackStack,
    cache: &mut HashMap<ResourceLocation, Option<Vec<u8>>>,
    loc: &ResourceLocation,
) -> Result<Option<Vec<u8>>, ResourceError> {
    if !cache.contains_key(loc) {
        let bytes = stack.open_texture_raw(loc)?;
        cache.insert(loc.clone(), bytes);
    }
    Ok(cache[loc].clone())
}
