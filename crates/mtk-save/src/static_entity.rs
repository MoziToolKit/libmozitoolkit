//! Static entity NBT decoder for vanilla paintings and item frames.
//!
//! Parses entity compounds from both 1.17+ `entities/r.X.Z.mca` chunks (`Entities` at root)
//! and pre-1.17 `region/r.X.Z.mca` chunks (`Level.Entities`), reusing `block_entity` decoders
//! for skulls, banners, and decorated pots carried inside item frames.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

use mtk_core::Direction;
use mtk_model::{
    BlockEntityData, CustomModelData, FramedItemData, OrderedF32, StaticEntityData,
    StaticEntityKind,
};

use crate::block_entity::{decode_banner, decode_decorated_pot, decode_skull};
use crate::error::SaveError;
use crate::nbt::{self, Nbt, NbtCompound, NbtList, NbtTag};

/// Decodes a single raw NBT compound payload (as written by Minecraft's `entity.saveWithoutId` +
/// `NbtIo.write`) into a [`StaticEntityData`] when it represents a supported static entity.
///
/// Used by `mtk-jni` to decode live entities streamed from Minecraft servers (`yefira`) without
/// duplicating NBT parsing or hardcoding entity schemas on the JVM side.
pub fn decode_static_entity_nbt(nbt_bytes: &[u8]) -> Option<StaticEntityData> {
    let mut cursor = Cursor::new(nbt_bytes);
    let Nbt::Some(base) = nbt::read(&mut cursor).ok()? else {
        return None;
    };
    decode_static_entity(base.as_compound())
}

/// Parses all supported static entities from a decompressed entity-chunk (or legacy region-chunk) NBT payload.
pub(crate) fn parse_static_entities_from_chunk(
    nbt_bytes: &[u8],
) -> Result<Vec<StaticEntityData>, SaveError> {
    let mut cursor = Cursor::new(nbt_bytes);
    let Nbt::Some(base) = nbt::read(&mut cursor)? else {
        return Ok(Vec::new());
    };
    let root_comp = base.as_compound();

    let entities_list = root_comp.list("Entities").or_else(|| {
        root_comp
            .compound("Level")
            .and_then(|lvl| lvl.list("Entities"))
    });

    let Some(compounds) = entities_list.and_then(|l| l.compounds()) else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    for comp in &compounds {
        if let Some(entity) = decode_static_entity(comp) {
            out.push(entity);
        }
    }
    Ok(out)
}

/// Decodes a single entity NBT compound into a `StaticEntityData` when it is a supported
/// vanilla static entity (`painting`, `item_frame`, `glow_item_frame`).
pub(crate) fn decode_static_entity(comp: &NbtCompound) -> Option<StaticEntityData> {
    let raw_id = comp.string("id").or_else(|| comp.string("Id"))?;
    let id_str = raw_id.as_str();
    let clean_id = id_str.strip_prefix("minecraft:").unwrap_or(id_str);

    match clean_id {
        "painting" | "Painting" => decode_painting(comp),
        "item_frame" | "ItemFrame" => decode_item_frame(comp, false),
        "glow_item_frame" => decode_item_frame(comp, true),
        _ => None,
    }
}

/// Extracts world-space `Pos` and attached integer `block_pos` (`block_pos` int-array in 1.21.5+,
/// `TileX/Y/Z` in pre-1.21.5, or floor of `Pos` as fallback).
fn extract_pos_and_block_pos(comp: &NbtCompound) -> Option<([f32; 3], [i32; 3])> {
    let pos_from_list = comp
        .list("Pos")
        .and_then(|l| l.doubles())
        .filter(|d| d.len() >= 3)
        .map(|d| [d[0] as f32, d[1] as f32, d[2] as f32]);

    let block_pos_from_nbt = comp
        .int_array("block_pos")
        .filter(|a| a.len() >= 3)
        .map(|a| [a[0], a[1], a[2]])
        .or_else(|| Some([comp.int("TileX")?, comp.int("TileY")?, comp.int("TileZ")?]));

    match (pos_from_list, block_pos_from_nbt) {
        (Some(pos), Some(bp)) => Some((pos, bp)),
        (Some(pos), None) => Some((
            pos,
            [
                pos[0].floor() as i32,
                pos[1].floor() as i32,
                pos[2].floor() as i32,
            ],
        )),
        (None, Some(bp)) => Some((
            [bp[0] as f32 + 0.5, bp[1] as f32 + 0.5, bp[2] as f32 + 0.5],
            bp,
        )),
        (None, None) => None,
    }
}

/// Decodes `Direction.LEGACY_ID_CODEC_2D` (horizontal 2D index: 0=South, 1=West, 2=North, 3=East).
#[inline]
fn direction_from_2d_id(raw: i8) -> Direction {
    match raw.rem_euclid(4) {
        0 => Direction::South,
        1 => Direction::West,
        2 => Direction::North,
        _ => Direction::East,
    }
}

/// Decodes `Direction.LEGACY_ID_CODEC` (3D index: 0=Down, 1=Up, 2=North, 3=South, 4=West, 5=East).
#[inline]
fn direction_from_3d_id(raw: i8) -> Direction {
    match raw {
        0 => Direction::Down,
        1 => Direction::Up,
        2 => Direction::North,
        3 => Direction::South,
        4 => Direction::West,
        5 => Direction::East,
        _ => Direction::South,
    }
}

/// Converts a legacy CamelCase painting motive name (e.g. `"DonkeyKong"`, `"BurningSkull"`)
/// into a canonical namespaced identifier (`"minecraft:donkey_kong"`).
fn normalize_painting_variant(raw: &str) -> String {
    if raw.contains(':') {
        return raw.to_string();
    }
    let mut snake = String::with_capacity(raw.len() + 4);
    for (idx, ch) in raw.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                snake.push('_');
            }
            snake.push(ch.to_ascii_lowercase());
        } else {
            snake.push(ch);
        }
    }
    format!("minecraft:{snake}")
}

fn decode_painting(comp: &NbtCompound) -> Option<StaticEntityData> {
    let (pos, block_pos) = extract_pos_and_block_pos(comp)?;

    // Painting stores `facing` (1.19+), `Facing` (1.13-1.18), or `Direction` (pre-1.13) using 2D IDs.
    let facing_byte = comp
        .byte("facing")
        .or_else(|| comp.byte("Facing"))
        .or_else(|| comp.byte("Direction"))
        .unwrap_or(0);
    let facing = direction_from_2d_id(facing_byte);

    // 1.19+: `variant` string or inline compound `{ asset_id: "..." }`; pre-1.19: `Motive`.
    let variant = comp
        .string("variant")
        .map(|s| normalize_painting_variant(s.as_str()))
        .or_else(|| {
            comp.compound("variant")
                .and_then(|v| v.string("asset_id"))
                .map(|s| normalize_painting_variant(s.as_str()))
        })
        .or_else(|| {
            comp.string("Motive")
                .map(|s| normalize_painting_variant(s.as_str()))
        })
        .unwrap_or_else(|| "minecraft:kebab".to_string());

    Some(StaticEntityData {
        entity_uuid: None,
        pos,
        block_pos,
        facing,
        kind: StaticEntityKind::Painting { variant },
    })
}

fn decode_item_frame(comp: &NbtCompound, glowing: bool) -> Option<StaticEntityData> {
    let (pos, block_pos) = extract_pos_and_block_pos(comp)?;

    // ItemFrame stores `Facing` using 3D Direction.LEGACY_ID_CODEC (0=Down..5=East).
    let facing_byte = comp
        .byte("Facing")
        .or_else(|| comp.byte("facing"))
        .unwrap_or(2);
    let facing = direction_from_3d_id(facing_byte);

    let invisible = comp.byte("Invisible").is_some_and(|b| b != 0);
    let fixed = comp.byte("Fixed").is_some_and(|b| b != 0);
    let item_rotation = (comp.byte("ItemRotation").unwrap_or(0) as u8) & 7;

    let item = comp.compound("Item").and_then(decode_framed_item);

    Some(StaticEntityData {
        entity_uuid: None,
        pos,
        block_pos,
        facing,
        kind: StaticEntityKind::ItemFrame {
            glowing,
            invisible,
            fixed,
            item_rotation,
            item,
        },
    })
}

pub(crate) fn decode_framed_item(item_comp: &NbtCompound) -> Option<FramedItemData> {
    let raw_id_nbt = item_comp.string("id")?;
    let raw_id = raw_id_nbt.as_str();
    if raw_id.is_empty() || raw_id == "minecraft:air" || raw_id == "air" {
        return None;
    }
    let item_id = if raw_id.contains(':') {
        raw_id.to_string()
    } else {
        format!("minecraft:{raw_id}")
    };
    let clean = item_id.strip_prefix("minecraft:").unwrap_or(&item_id);

    let components = item_comp.compound("components");
    let legacy_tag = item_comp.compound("tag");
    let legacy_be_tag = legacy_tag.and_then(|t| t.compound("BlockEntityTag"));

    // 1. Embedded block-entity visual payload (skulls, banners, decorated pots)
    let block_entity = if is_skull_item(clean) {
        decode_skull(item_comp, Some(&item_id))
            .or_else(|| legacy_tag.and_then(|t| decode_skull(t, Some(&item_id))))
    } else if let Some(base_color) = clean.strip_suffix("_banner") {
        let mut be = components
            .and_then(|c| decode_banner(c, false))
            .or_else(|| legacy_be_tag.and_then(|t| decode_banner(t, false)))
            .unwrap_or_else(|| BlockEntityData::Banner {
                base_color: base_color.to_string(),
                patterns: Vec::new(),
            });
        if let BlockEntityData::Banner {
            base_color: ref mut bc,
            ..
        } = be
        {
            *bc = base_color.to_string();
        }
        Some(be)
    } else if clean == "decorated_pot" {
        decode_decorated_pot(item_comp).or_else(|| legacy_be_tag.and_then(decode_decorated_pot))
    } else {
        None
    };

    // 2. Explicit 1.21.2+ `minecraft:item_model` component override
    let item_model = components
        .and_then(|c| {
            c.string("minecraft:item_model")
                .or_else(|| c.string("item_model"))
        })
        .map(|s| normalize_namespaced_id(s.as_str()))
        .filter(|m| !m.is_empty() && m != &item_id);

    // 3. Block-state properties (`components["minecraft:block_state"]` in 1.20.5+ or legacy `tag.BlockStateTag`)
    let block_state_properties = extract_block_state_properties(components, legacy_tag);

    // 4. Armor trim material (`components["minecraft:trim"].material` or legacy `tag.Trim.material`)
    let trim_material = extract_trim_material(components, legacy_tag);

    // 5. Custom model data (`components["minecraft:custom_model_data"]` or legacy `tag.CustomModelData`)
    let custom_model_data = extract_custom_model_data(components, legacy_tag);

    // 6. Explicitly present component IDs (for `minecraft:has_component` selectors)
    let present_components = extract_present_components(components);

    // 7. Dyed / potion color (`minecraft:dyed_color`, `minecraft:potion_contents.custom_color`, or legacy `tag.display.color`)
    let dyed_color = extract_dyed_color(components, legacy_tag);

    // 8. Filled map ID (`minecraft:map_id` or legacy `tag.map`)
    let map_id = components
        .and_then(|c| c.int("minecraft:map_id").or_else(|| c.int("map_id")))
        .or_else(|| legacy_tag.and_then(|t| t.int("map")));

    Some(FramedItemData {
        item_id,
        item_model,
        block_state_properties,
        trim_material,
        custom_model_data,
        present_components,
        block_entity,
        dyed_color,
        map_id,
    })
}

fn normalize_namespaced_id(raw: &str) -> String {
    if raw.is_empty() || raw.contains(':') {
        raw.to_string()
    } else {
        format!("minecraft:{raw}")
    }
}

fn extract_trim_material(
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

fn extract_custom_model_data(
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

fn extract_present_components(components: Option<&NbtCompound>) -> BTreeSet<String> {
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

fn extract_block_state_properties(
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

fn is_skull_item(clean_name: &str) -> bool {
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

fn extract_dyed_color(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::{NbtList, NbtStr, NbtTag};
    use mtk_model::SkullKind;

    fn str_tag(s: &'static str) -> NbtTag<'static> {
        NbtTag::String(NbtStr::from_borrowed(s))
    }

    fn put(comp: &mut NbtCompound<'static>, key: &'static str, tag: NbtTag<'static>) {
        comp.entries.push((NbtStr::from_borrowed(key), tag));
    }

    #[test]
    fn decodes_modern_painting_with_block_pos() {
        let mut comp = NbtCompound::new();
        put(&mut comp, "id", str_tag("minecraft:painting"));
        put(
            &mut comp,
            "Pos",
            NbtTag::List(NbtList::Double(vec![10.5, 65.0, 20.96875])),
        );
        // 1.21.5+ block_pos IntArray [10, 65, 20]
        let mut bp_bytes = Vec::new();
        for v in [10i32, 65, 20] {
            bp_bytes.extend_from_slice(&v.to_be_bytes());
        }
        put(
            &mut comp,
            "block_pos",
            NbtTag::IntArray(Box::leak(bp_bytes.into_boxed_slice())),
        );
        put(&mut comp, "facing", NbtTag::Byte(2)); // North
        put(&mut comp, "variant", str_tag("minecraft:alban"));

        let ent = decode_static_entity(&comp).expect("must decode painting");
        assert_eq!(ent.block_pos, [10, 65, 20]);
        assert_eq!(ent.facing, Direction::North);
        assert_eq!(
            ent.kind,
            StaticEntityKind::Painting {
                variant: "minecraft:alban".to_string()
            }
        );
    }

    #[test]
    fn decodes_legacy_painting_motive_camelcase() {
        assert_eq!(
            normalize_painting_variant("DonkeyKong"),
            "minecraft:donkey_kong"
        );
        assert_eq!(
            normalize_painting_variant("minecraft:kebab"),
            "minecraft:kebab"
        );
    }

    #[test]
    fn decodes_glow_item_frame_with_player_head_and_dyed_item() {
        let mut prof = NbtCompound::new();
        put(&mut prof, "name", str_tag("Notch"));
        let mut comps = NbtCompound::new();
        put(&mut comps, "minecraft:profile", NbtTag::Compound(prof));
        let mut item = NbtCompound::new();
        put(&mut item, "id", str_tag("minecraft:player_head"));
        put(&mut item, "components", NbtTag::Compound(comps));

        let mut frame = NbtCompound::new();
        put(&mut frame, "id", str_tag("minecraft:glow_item_frame"));
        put(&mut frame, "TileX", NbtTag::Int(4));
        put(&mut frame, "TileY", NbtTag::Int(70));
        put(&mut frame, "TileZ", NbtTag::Int(-3));
        put(&mut frame, "Facing", NbtTag::Byte(5)); // East
        put(&mut frame, "ItemRotation", NbtTag::Byte(3));
        put(&mut frame, "Invisible", NbtTag::Byte(1));
        put(&mut frame, "Item", NbtTag::Compound(item));

        let ent = decode_static_entity(&frame).expect("must decode glow_item_frame");
        assert_eq!(ent.block_pos, [4, 70, -3]);
        assert_eq!(ent.facing, Direction::East);
        match ent.kind {
            StaticEntityKind::ItemFrame {
                glowing,
                invisible,
                item_rotation,
                item: Some(framed),
                ..
            } => {
                assert!(glowing);
                assert!(invisible);
                assert_eq!(item_rotation, 3);
                assert_eq!(framed.item_id, "minecraft:player_head");
                assert!(framed.block_state_properties.is_empty());
                match framed.block_entity {
                    Some(BlockEntityData::Skull {
                        kind: SkullKind::Player,
                        profile: Some(p),
                        ..
                    }) => assert_eq!(p.name.as_deref(), Some("Notch")),
                    other => panic!("expected Player skull, got {other:?}"),
                }
            }
            other => panic!("expected ItemFrame, got {other:?}"),
        }
    }

    #[test]
    fn decodes_framed_item_block_state_component_and_legacy_tag() {
        let mut bs = NbtCompound::new();
        put(&mut bs, "copper_golem_pose", str_tag("star"));
        let mut comps = NbtCompound::new();
        put(&mut comps, "minecraft:block_state", NbtTag::Compound(bs));
        let mut statue_item = NbtCompound::new();
        put(
            &mut statue_item,
            "id",
            str_tag("minecraft:weathered_copper_golem_statue"),
        );
        put(&mut statue_item, "components", NbtTag::Compound(comps));

        let decoded = decode_framed_item(&statue_item).expect("must decode copper golem statue");
        assert_eq!(decoded.item_id, "minecraft:weathered_copper_golem_statue");
        assert_eq!(
            decoded
                .block_state_properties
                .get("copper_golem_pose")
                .map(String::as_str),
            Some("star")
        );
        assert_eq!(
            decoded.display_block_state(),
            "minecraft:weathered_copper_golem_statue[copper_golem_pose=star,facing=south]"
        );

        let mut legacy_bs = NbtCompound::new();
        put(&mut legacy_bs, "honey_level", NbtTag::Int(5));
        let mut legacy_tag = NbtCompound::new();
        put(
            &mut legacy_tag,
            "BlockStateTag",
            NbtTag::Compound(legacy_bs),
        );
        let mut hive_item = NbtCompound::new();
        put(&mut hive_item, "id", str_tag("minecraft:bee_nest"));
        put(&mut hive_item, "tag", NbtTag::Compound(legacy_tag));

        let decoded_hive = decode_framed_item(&hive_item).expect("must decode legacy bee_nest");
        assert_eq!(
            decoded_hive
                .block_state_properties
                .get("honey_level")
                .map(String::as_str),
            Some("5")
        );
        assert_eq!(
            decoded_hive.display_block_state(),
            "minecraft:bee_nest[honey_level=5]"
        );
    }

    #[test]
    fn decodes_item_model_override_trim_and_custom_model_data() {
        let mut trim = NbtCompound::new();
        put(&mut trim, "material", str_tag("quartz"));
        let mut cmd = NbtCompound::new();
        put(
            &mut cmd,
            "floats",
            NbtTag::List(NbtList::Float(vec![150.0])),
        );
        put(&mut cmd, "flags", NbtTag::List(NbtList::Byte(vec![1])));
        put(
            &mut cmd,
            "strings",
            NbtTag::List(NbtList::String(vec![NbtStr::from_borrowed("tier2")])),
        );
        let mut comps = NbtCompound::new();
        put(&mut comps, "minecraft:item_model", str_tag("mymod:wand"));
        put(&mut comps, "minecraft:trim", NbtTag::Compound(trim));
        put(
            &mut comps,
            "minecraft:custom_model_data",
            NbtTag::Compound(cmd),
        );
        let mut item = NbtCompound::new();
        put(&mut item, "id", str_tag("minecraft:stick"));
        put(&mut item, "components", NbtTag::Compound(comps));

        let decoded = decode_framed_item(&item).expect("must decode custom item");
        assert_eq!(decoded.item_model.as_deref(), Some("mymod:wand"));
        assert_eq!(decoded.item_model_key(), "mymod:item/wand");
        assert_eq!(decoded.trim_material.as_deref(), Some("minecraft:quartz"));
        let c = decoded.custom_model_data.expect("must have cmd");
        assert_eq!(c.floats, vec![OrderedF32::new(150.0)]);
        assert_eq!(c.flags, vec![true]);
        assert_eq!(c.strings, vec!["tier2".to_string()]);
        assert!(decoded.present_components.contains("minecraft:item_model"));
    }
}
