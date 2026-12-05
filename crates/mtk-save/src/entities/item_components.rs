use std::collections::{BTreeMap, BTreeSet};

use mtk_model::{CustomModelData, OrderedF32};

use crate::nbt::{NbtCompound, NbtList, NbtTag};

pub(super) fn normalize_namespaced_id(raw: &str) -> String {
    if raw.is_empty() || raw.contains(':') {
        raw.to_string()
    } else {
        format!("minecraft:{raw}")
    }
}

pub(super) fn extract_trim_material(
    components: Option<&NbtCompound>,
    legacy_tag: Option<&NbtCompound>,
) -> Option<String> {
    let trim = components
        .and_then(|c| c.compound("minecraft:trim").or_else(|| c.compound("trim")))
        .or_else(|| legacy_tag.and_then(|t| t.compound("Trim")))?;
    let mat = trim.string("material")?;
    let s = mat.as_str();
    if s.is_empty() {
        None
    } else {
        Some(normalize_namespaced_id(s))
    }
}

pub(super) fn extract_custom_model_data(
    components: Option<&NbtCompound>,
    legacy_tag: Option<&NbtCompound>,
) -> Option<CustomModelData> {
    if let Some(comps) = components {
        if let Some(tag) = comps
            .get("minecraft:custom_model_data")
            .or_else(|| comps.get("custom_model_data"))
        {
            match tag {
                NbtTag::Int(i) => {
                    return Some(CustomModelData {
                        floats: vec![OrderedF32::new(*i as f32)],
                        ..Default::default()
                    });
                }
                NbtTag::Compound(cmd) => {
                    let mut out = CustomModelData::default();
                    if let Some(list) = cmd.list("floats") {
                        match list {
                            NbtList::Float(v) => {
                                out.floats.extend(v.iter().map(|&f| OrderedF32::new(f)));
                            }
                            NbtList::Double(v) => {
                                out.floats
                                    .extend(v.iter().map(|&d| OrderedF32::new(d as f32)));
                            }
                            NbtList::Int(v) => {
                                out.floats
                                    .extend(v.iter().map(|&i| OrderedF32::new(i as f32)));
                            }
                            _ => {}
                        }
                    }
                    if let Some(NbtList::Byte(v)) = cmd.list("flags") {
                        out.flags.extend(v.iter().map(|&b| b != 0));
                    }
                    if let Some(strings) = cmd.list("strings").and_then(|l| l.strings()) {
                        out.strings
                            .extend(strings.iter().map(|s| s.as_str().to_string()));
                    }
                    if !out.is_empty() {
                        return Some(out);
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(tag) = legacy_tag {
        if let Some(i) = tag.int("CustomModelData") {
            return Some(CustomModelData {
                floats: vec![OrderedF32::new(i as f32)],
                ..Default::default()
            });
        }
    }
    None
}

pub(super) fn extract_present_components(components: Option<&NbtCompound>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(comps) = components {
        for (k, _) in &comps.entries {
            let key = k.as_str();
            if !key.is_empty() && !key.starts_with('!') {
                out.insert(normalize_namespaced_id(key));
            }
        }
    }
    out
}

pub(super) fn extract_block_state_properties(
    components: Option<&NbtCompound>,
    legacy_tag: Option<&NbtCompound>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let state_comp = components
        .and_then(|c| {
            c.compound("minecraft:block_state")
                .or_else(|| c.compound("block_state"))
        })
        .or_else(|| legacy_tag.and_then(|t| t.compound("BlockStateTag")));

    if let Some(comp) = state_comp {
        for (k, v) in &comp.entries {
            let val_str = match v {
                NbtTag::String(s) => Some(s.as_str().to_string()),
                NbtTag::Byte(b) => Some(b.to_string()),
                NbtTag::Short(s) => Some(s.to_string()),
                NbtTag::Int(i) => Some(i.to_string()),
                NbtTag::Long(l) => Some(l.to_string()),
                _ => None,
            };
            if let Some(val) = val_str {
                out.insert(k.as_str().to_string(), val);
            }
        }
    }
    out
}

pub(super) fn is_skull_item(clean_name: &str) -> bool {
    matches!(
        clean_name,
        "player_head"
            | "skeleton_skull"
            | "wither_skeleton_skull"
            | "zombie_head"
            | "creeper_head"
            | "dragon_head"
            | "piglin_head"
    )
}

pub(super) fn extract_dyed_color(
    components: Option<&NbtCompound>,
    legacy_tag: Option<&NbtCompound>,
) -> Option<u32> {
    if let Some(comps) = components {
        if let Some(rgb) = comps
            .int("minecraft:dyed_color")
            .or_else(|| comps.int("dyed_color"))
            .or_else(|| {
                comps
                    .compound("minecraft:dyed_color")
                    .or_else(|| comps.compound("dyed_color"))
                    .and_then(|d| d.int("rgb"))
            })
        {
            return Some((rgb as u32) & 0x00FF_FFFF);
        }
        if let Some(rgb) = comps
            .compound("minecraft:potion_contents")
            .or_else(|| comps.compound("potion_contents"))
            .and_then(|p| p.int("custom_color"))
        {
            return Some((rgb as u32) & 0x00FF_FFFF);
        }
    }
    if let Some(tag) = legacy_tag {
        if let Some(rgb) = tag.compound("display").and_then(|d| d.int("color")) {
            return Some((rgb as u32) & 0x00FF_FFFF);
        }
        if let Some(rgb) = tag.int("CustomPotionColor") {
            return Some((rgb as u32) & 0x00FF_FFFF);
        }
    }
    None
}
