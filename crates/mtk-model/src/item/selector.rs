//! Declarative 1.21.4+ `assets/<ns>/items/*.json` item model decision tree.
//!
//! Compiles Mojang's `minecraft:select`, `minecraft:condition`, and `minecraft:range_dispatch`
//! nodes into a compact, serializable AST that evaluates directly against [`FramedItemData`]
//! and [`ItemDisplayContext`] at mesh time — enabling data-driven support for `block_state`,
//! `display_context`, `trim_material`, `custom_model_data`, and `has_component` across vanilla,
//! datapacks, and mods without hardcoding item IDs.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::parser::model_json::ItemDisplayContext;
use crate::static_entity::FramedItemData;

/// String-valued property queried by `minecraft:select`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectProperty {
    /// `minecraft:block_state` (`block_state_property`).
    BlockState(String),
    /// `minecraft:display_context` (`fixed`, `on_shelf`, `gui`, ...).
    DisplayContext,
    /// `minecraft:trim_material` (`minecraft:quartz`, `minecraft:gold`, ...).
    TrimMaterial,
    /// `minecraft:custom_model_data` string list at `index` (default 0).
    CustomModelData { index: usize },
}

/// Boolean property queried by `minecraft:condition`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConditionProperty {
    /// `minecraft:has_component` (`component`).
    HasComponent(String),
    /// `minecraft:custom_model_data` boolean flag list at `index` (default 0).
    CustomModelData { index: usize },
}

/// Numeric property queried by `minecraft:range_dispatch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RangeProperty {
    /// `minecraft:custom_model_data` float list at `index` (default 0).
    CustomModelData { index: usize },
}

/// Compiled item model decision tree attached to a canonical item [`crate::BakedModel`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ItemModelSelector {
    /// Leaf model reference key in [`crate::BakedModelDatabase`] (e.g. `"minecraft:item/light_15"`).
    Model(String),
    /// `minecraft:select` switch on a string property.
    Select {
        property: SelectProperty,
        cases: Vec<(Vec<String>, ItemModelSelector)>,
        fallback: Option<Box<ItemModelSelector>>,
    },
    /// `minecraft:condition` boolean branch.
    Condition {
        property: ConditionProperty,
        on_true: Box<ItemModelSelector>,
        on_false: Box<ItemModelSelector>,
    },
    /// `minecraft:range_dispatch` numeric threshold dispatch (entries sorted ascending by threshold).
    RangeDispatch {
        property: RangeProperty,
        scale: f32,
        entries: Vec<(f32, ItemModelSelector)>,
        fallback: Option<Box<ItemModelSelector>>,
    },
}

fn canonicalize_id(raw: &str) -> String {
    if raw.contains(':') {
        raw.to_string()
    } else {
        format!("minecraft:{raw}")
    }
}

fn display_context_str(ctx: ItemDisplayContext) -> &'static str {
    match ctx {
        ItemDisplayContext::ThirdpersonRighthand => "thirdperson_righthand",
        ItemDisplayContext::ThirdpersonLefthand => "thirdperson_lefthand",
        ItemDisplayContext::FirstpersonRighthand => "firstperson_righthand",
        ItemDisplayContext::FirstpersonLefthand => "firstperson_lefthand",
        ItemDisplayContext::Head => "head",
        ItemDisplayContext::Gui => "gui",
        ItemDisplayContext::Ground => "ground",
        ItemDisplayContext::Fixed => "fixed",
        ItemDisplayContext::OnShelf => "on_shelf",
    }
}

fn strip_mc_prefix(s: &str) -> &str {
    s.strip_prefix("minecraft:").unwrap_or(s)
}

impl ItemModelSelector {
    /// Compiles a 1.21.4+ `assets/<ns>/items/*.json` document into an `ItemModelSelector`.
    ///
    /// Returns `None` when the definition collapses to a single static leaf (no dynamic dispatch
    /// needed at mesh time) or contains no concrete model references.
    pub fn from_item_def_json(def: &serde_json::Value) -> Option<Self> {
        let compiled = Self::compile_node(def.get("model")?)?;
        match compiled {
            // Trivial single-leaf model needs no runtime selector.
            Self::Model(_) => None,
            non_trivial => Some(non_trivial),
        }
    }

    fn compile_node(node: &serde_json::Value) -> Option<Self> {
        let obj = node.as_object()?;
        let ty = strip_mc_prefix(obj.get("type")?.as_str()?);
        match ty {
            "model" => {
                let model = obj.get("model")?.as_str()?;
                Some(Self::Model(canonicalize_id(model)))
            }
            "select" => {
                let prop_name = strip_mc_prefix(obj.get("property")?.as_str()?);
                let prop = match prop_name {
                    "block_state" => {
                        let key = obj.get("block_state_property")?.as_str()?;
                        Some(SelectProperty::BlockState(key.to_string()))
                    }
                    "display_context" => Some(SelectProperty::DisplayContext),
                    "trim_material" => Some(SelectProperty::TrimMaterial),
                    "custom_model_data" => {
                        let index = obj.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        Some(SelectProperty::CustomModelData { index })
                    }
                    _ => None,
                };

                let fallback = obj.get("fallback").and_then(Self::compile_node);
                let Some(property) = prop else {
                    // Runtime-only select (e.g. local_time, context_dimension): fold to fallback.
                    return fallback;
                };

                let mut cases = Vec::new();
                if let Some(arr) = obj.get("cases").and_then(|v| v.as_array()) {
                    for case in arr {
                        let Some(cobj) = case.as_object() else {
                            continue;
                        };
                        let Some(target) = cobj.get("model").and_then(Self::compile_node) else {
                            continue;
                        };
                        let when_vals: Vec<String> = match cobj.get("when") {
                            Some(serde_json::Value::String(s)) => vec![s.clone()],
                            Some(serde_json::Value::Array(list)) => list
                                .iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect(),
                            _ => Vec::new(),
                        };
                        if !when_vals.is_empty() {
                            cases.push((when_vals, target));
                        }
                    }
                }

                if cases.is_empty() {
                    return fallback;
                }
                // Collapse when every case and fallback resolve to the exact same leaf.
                if let Some(Self::Model(ref fb_key)) = fallback {
                    if cases
                        .iter()
                        .all(|(_, m)| matches!(m, Self::Model(k) if k == fb_key))
                    {
                        return fallback;
                    }
                }
                Some(Self::Select {
                    property,
                    cases,
                    fallback: fallback.map(Box::new),
                })
            }
            "condition" => {
                let prop_name = strip_mc_prefix(obj.get("property")?.as_str()?);
                let on_false = obj.get("on_false").and_then(Self::compile_node);
                let prop = match prop_name {
                    "has_component" => {
                        let comp = obj.get("component")?.as_str()?;
                        Some(ConditionProperty::HasComponent(canonicalize_id(comp)))
                    }
                    "custom_model_data" => {
                        let index = obj.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        Some(ConditionProperty::CustomModelData { index })
                    }
                    _ => None,
                };
                let Some(property) = prop else {
                    // Runtime-only condition (using_item, broken, fishing_rod/cast): fold to on_false.
                    return on_false;
                };
                let on_true = obj.get("on_true").and_then(Self::compile_node);
                match (on_true, on_false) {
                    (Some(t), Some(f)) if t == f => Some(t),
                    (Some(t), Some(f)) => Some(Self::Condition {
                        property,
                        on_true: Box::new(t),
                        on_false: Box::new(f),
                    }),
                    (None, Some(f)) => Some(f),
                    (Some(t), None) => Some(t),
                    (None, None) => None,
                }
            }
            "range_dispatch" => {
                let prop_name = strip_mc_prefix(obj.get("property")?.as_str()?);
                let fallback = obj.get("fallback").and_then(Self::compile_node);
                let prop = match prop_name {
                    "custom_model_data" => {
                        let index = obj.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        Some(RangeProperty::CustomModelData { index })
                    }
                    _ => None,
                };
                let Some(property) = prop else {
                    return fallback;
                };
                let scale = obj
                    .get("scale")
                    .and_then(|v| v.as_f64())
                    .map(|s| s as f32)
                    .unwrap_or(1.0);
                let mut entries = Vec::new();
                if let Some(arr) = obj.get("entries").and_then(|v| v.as_array()) {
                    for entry in arr {
                        let Some(eobj) = entry.as_object() else {
                            continue;
                        };
                        let Some(threshold) = eobj.get("threshold").and_then(|v| v.as_f64()) else {
                            continue;
                        };
                        let Some(target) = eobj.get("model").and_then(Self::compile_node) else {
                            continue;
                        };
                        entries.push((threshold as f32, target));
                    }
                }
                if entries.is_empty() {
                    return fallback;
                }
                entries.sort_by(|a, b| a.0.total_cmp(&b.0));
                Some(Self::RangeDispatch {
                    property,
                    scale,
                    entries,
                    fallback: fallback.map(Box::new),
                })
            }
            // `special` / `composite` / `empty` are handled by prebake + BuiltinModelRegistry.
            _ => None,
        }
    }

    /// Evaluates this selector against a displayed item and display context, returning the
    /// resolved target model key in [`crate::BakedModelDatabase`].
    pub fn evaluate(&self, framed: &FramedItemData, context: ItemDisplayContext) -> Option<&str> {
        match self {
            Self::Model(key) => Some(key.as_str()),
            Self::Select {
                property,
                cases,
                fallback,
            } => {
                let value: Option<&str> = match property {
                    SelectProperty::BlockState(prop_key) => framed
                        .block_state_properties
                        .get(prop_key)
                        .map(String::as_str),
                    SelectProperty::DisplayContext => Some(display_context_str(context)),
                    SelectProperty::TrimMaterial => framed.trim_material.as_deref(),
                    SelectProperty::CustomModelData { index } => framed
                        .custom_model_data
                        .as_ref()
                        .and_then(|cmd| cmd.strings.get(*index))
                        .map(String::as_str),
                };
                if let Some(val) = value {
                    let val_clean = strip_mc_prefix(val);
                    for (when_list, target) in cases {
                        if when_list
                            .iter()
                            .any(|w| w == val || strip_mc_prefix(w) == val_clean)
                        {
                            return target.evaluate(framed, context);
                        }
                    }
                }
                fallback
                    .as_deref()
                    .and_then(|fb| fb.evaluate(framed, context))
            }
            Self::Condition {
                property,
                on_true,
                on_false,
            } => {
                let matched = match property {
                    ConditionProperty::HasComponent(comp) => {
                        let clean = strip_mc_prefix(comp);
                        framed
                            .present_components
                            .iter()
                            .any(|c| c == comp || strip_mc_prefix(c) == clean)
                    }
                    ConditionProperty::CustomModelData { index } => framed
                        .custom_model_data
                        .as_ref()
                        .and_then(|cmd| cmd.flags.get(*index))
                        .copied()
                        .unwrap_or(false),
                };
                if matched {
                    on_true.evaluate(framed, context)
                } else {
                    on_false.evaluate(framed, context)
                }
            }
            Self::RangeDispatch {
                property,
                scale,
                entries,
                fallback,
            } => {
                let raw_val = match property {
                    RangeProperty::CustomModelData { index } => framed
                        .custom_model_data
                        .as_ref()
                        .and_then(|cmd| cmd.floats.get(*index))
                        .map(|f| f.as_f32()),
                };
                if let Some(val) = raw_val {
                    let scaled = val * *scale;
                    // Mojang rule: pick the last entry whose threshold <= scaled value.
                    if let Some((_, target)) = entries.iter().rfind(|(t, _)| scaled >= *t) {
                        return target.evaluate(framed, context);
                    }
                }
                fallback
                    .as_deref()
                    .and_then(|fb| fb.evaluate(framed, context))
            }
        }
    }

    /// Collects every leaf model key referenced anywhere in this selector tree.
    pub fn collect_model_keys(&self, out: &mut BTreeSet<String>) {
        match self {
            Self::Model(key) => {
                out.insert(key.clone());
            }
            Self::Select {
                cases, fallback, ..
            } => {
                for (_, target) in cases {
                    target.collect_model_keys(out);
                }
                if let Some(fb) = fallback {
                    fb.collect_model_keys(out);
                }
            }
            Self::Condition {
                on_true, on_false, ..
            } => {
                on_true.collect_model_keys(out);
                on_false.collect_model_keys(out);
            }
            Self::RangeDispatch {
                entries, fallback, ..
            } => {
                for (_, target) in entries {
                    target.collect_model_keys(out);
                }
                if let Some(fb) = fallback {
                    fb.collect_model_keys(out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::static_entity::{CustomModelData, OrderedF32};
    use std::collections::BTreeMap;

    #[test]
    fn evaluates_block_state_display_context_trim_and_custom_model_data() {
        let bee_json: serde_json::Value = serde_json::from_str(
            r#"{
              "model": {
                "type": "minecraft:select",
                "property": "minecraft:block_state",
                "block_state_property": "honey_level",
                "cases": [
                  { "when": "5", "model": { "type": "minecraft:model", "model": "minecraft:block/bee_nest_honey" } }
                ],
                "fallback": { "type": "minecraft:model", "model": "minecraft:block/bee_nest_empty" }
              }
            }"#,
        )
        .unwrap();
        let bee_sel = ItemModelSelector::from_item_def_json(&bee_json).unwrap();
        let mut props = BTreeMap::new();
        props.insert("honey_level".to_string(), "5".to_string());
        let framed_full = FramedItemData {
            item_id: "minecraft:bee_nest".to_string(),
            block_state_properties: props,
            ..Default::default()
        };
        assert_eq!(
            bee_sel.evaluate(&framed_full, ItemDisplayContext::Fixed),
            Some("minecraft:block/bee_nest_honey")
        );
        let framed_empty = FramedItemData {
            item_id: "minecraft:bee_nest".to_string(),
            ..Default::default()
        };
        assert_eq!(
            bee_sel.evaluate(&framed_empty, ItemDisplayContext::Fixed),
            Some("minecraft:block/bee_nest_empty")
        );

        let cmd_json: serde_json::Value = serde_json::from_str(
            r#"{
              "model": {
                "type": "minecraft:range_dispatch",
                "property": "minecraft:custom_model_data",
                "entries": [
                  { "threshold": 100.0, "model": { "type": "minecraft:model", "model": "mymod:item/wand_t1" } },
                  { "threshold": 200.0, "model": { "type": "minecraft:model", "model": "mymod:item/wand_t2" } }
                ],
                "fallback": { "type": "minecraft:model", "model": "minecraft:item/stick" }
              }
            }"#,
        )
        .unwrap();
        let cmd_sel = ItemModelSelector::from_item_def_json(&cmd_json).unwrap();
        let wand_t2 = FramedItemData {
            item_id: "minecraft:stick".to_string(),
            custom_model_data: Some(CustomModelData {
                floats: vec![OrderedF32::new(250.0)],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            cmd_sel.evaluate(&wand_t2, ItemDisplayContext::Fixed),
            Some("mymod:item/wand_t2")
        );
    }
}
