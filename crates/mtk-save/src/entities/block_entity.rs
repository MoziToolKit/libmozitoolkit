//! Universal NBT and Component BlockEntity decoder for mtk-save.
//!
//! Converts raw MCA `block_entities` compounds into high-level typed `BlockEntityData`,
//! supporting both pre-1.20.5 Tag structures and 1.20.5+ Data Component structures.

use crate::legacy::upgrade::UpgradeContext;
use crate::nbt::{Nbt, NbtCompound};
use mtk_model::banner::BannerPatternLayer;
use mtk_model::skull::{PlayerProfileData, SkullKind};
use mtk_model::{BlockEntityData, TransformedBlockLayer};

/// Decodes a standalone uncompressed NBT root compound (as written by Minecraft's
/// `NbtIo.write(be.saveWithId(registries), out)`) into a typed [`BlockEntityData`].
///
/// Shared SSOT entry point used by `mtk-sync` clients so Live Sync and offline Anvil saves
/// decode block entities through the exact same parser.
pub fn decode_block_entity_nbt(nbt_bytes: &[u8], data_version: i32) -> Option<BlockEntityData> {
    if nbt_bytes.is_empty() {
        return None;
    }
    let mut cursor = std::io::Cursor::new(nbt_bytes);
    let Nbt::Some(base) = crate::nbt::read(&mut cursor).ok()? else {
        return None;
    };
    decode_block_entity(
        base.as_compound(),
        false,
        UpgradeContext::latest(data_version),
    )
}

/// Decodes an NBT Compound from a chunk's `block_entities` list into a typed `BlockEntityData`.
///
/// When `invert_legacy_banner_colors` is true (pre-1.13 chunks), integer banner `Base` and
/// `Patterns[].Color` dye indices are converted via `15 - id`.
/// Returns `None` for unsupported or non-visual block entities (e.g. standard storage chests, hoppers).
pub(crate) fn decode_block_entity(
    comp: &NbtCompound,
    invert_legacy_banner_colors: bool,
    ctx: UpgradeContext,
) -> Option<BlockEntityData> {
    let id_str = comp
        .string("id")
        .or_else(|| comp.string("Id"))?
        .as_str()
        .to_string();
    let clean_id = id_str.strip_prefix("minecraft:").unwrap_or(&id_str);

    match clean_id.to_ascii_lowercase().as_str() {
        "decorated_pot" => decode_decorated_pot(comp),
        "banner" => decode_banner(comp, invert_legacy_banner_colors),
        "skull" => decode_skull(comp, None),
        "shelf" => decode_shelf(comp, ctx),
        "yuushya:showblockentity" => decode_yuushya_showblock(comp, ctx),
        _ => None,
    }
}

/// Decodes a Yuushya Modelling `yuushya:showblockentity` (`Blocks` list of `TransformData`
/// compounds) into the host-agnostic [`BlockEntityData::TransformedBlocks`] representation.
fn decode_yuushya_showblock(comp: &NbtCompound, ctx: UpgradeContext) -> Option<BlockEntityData> {
    let entries = comp.list("Blocks").and_then(|l| l.compounds())?;
    let mut layers = Vec::with_capacity(entries.len());

    for entry in &entries {
        if entry.byte("isShown").unwrap_or(0) == 0 {
            continue;
        }
        let Some(bs_comp) = entry.compound("BlockState") else {
            continue;
        };
        let block_state = crate::format::chunk::format_canonical_blockstate(bs_comp, ctx);
        if matches!(
            block_state.as_str(),
            "" | "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
        ) {
            continue;
        }

        let pos_px = read_vec3_f32(entry, "ShowPos", [0.0, 0.0, 0.0]);
        let translation = [pos_px[0] / 16.0, pos_px[1] / 16.0, pos_px[2] / 16.0];
        let rotation_zyx_deg = read_vec3_f32(entry, "ShowRotation", [0.0, 0.0, 0.0]);
        let scale = read_vec3_f32(entry, "ShowScales", [1.0, 1.0, 1.0]);

        if !translation.iter().all(|v| v.is_finite())
            || !rotation_zyx_deg.iter().all(|v| v.is_finite())
            || !scale.iter().all(|v| v.is_finite())
            || scale.contains(&0.0)
        {
            continue;
        }

        layers.push(TransformedBlockLayer::new(
            block_state,
            translation,
            rotation_zyx_deg,
            scale,
        ));
    }

    if layers.is_empty() {
        return None;
    }

    Some(BlockEntityData::TransformedBlocks { layers })
}

#[inline]
fn read_vec3_f32(comp: &NbtCompound, key: &str, default: [f32; 3]) -> [f32; 3] {
    let Some(list) = comp.list(key) else {
        return default;
    };
    if let Some(d) = list.doubles() {
        if d.len() >= 3 {
            return [d[0] as f32, d[1] as f32, d[2] as f32];
        }
    }
    if let Some(f) = list.floats() {
        if f.len() >= 3 {
            return [f[0], f[1], f[2]];
        }
    }
    default
}

/// Decodes a vanilla 1.21.9+ / 26.2 `minecraft:shelf` block entity (`Items` with `Slot: 0..2`
/// and `align_items_to_bottom`). Returns `None` when all 3 slots are empty.
pub(crate) fn decode_shelf(comp: &NbtCompound, ctx: UpgradeContext) -> Option<BlockEntityData> {
    let align_items_to_bottom = comp.byte("align_items_to_bottom").unwrap_or(0) != 0;
    let mut items: [Option<mtk_model::FramedItemData>; 3] = [None, None, None];

    if let Some(item_list) = comp.list("Items").and_then(|l| l.compounds()) {
        for item_comp in &item_list {
            let slot_opt = item_comp
                .byte("Slot")
                .map(|b| b as i32)
                .or_else(|| item_comp.int("Slot"));
            let Some(slot) = slot_opt.filter(|&s| (0..3).contains(&s)) else {
                continue;
            };
            if let Some(framed) = super::static_entity::decode_framed_item(item_comp, ctx) {
                items[slot as usize] = Some(framed);
            }
        }
    }

    if items.iter().all(Option::is_none) {
        return None;
    }

    Some(BlockEntityData::Shelf {
        align_items_to_bottom,
        items: Box::new(items),
    })
}

fn extract_pot_sherd_slot(decorations: &NbtCompound, slot: &str) -> Option<String> {
    let raw = decorations
        .string(slot)
        .or_else(|| decorations.compound(slot).and_then(|c| c.string("id")))?;
    let s_ref = raw.as_str();
    if s_ref != "minecraft:brick" && s_ref != "brick" && !s_ref.is_empty() {
        Some(s_ref.to_string())
    } else {
        None
    }
}

/// Decodes Decorated Pot NBT data across all schema generations:
/// - 26.3+ (`DataVersion >= 4996`): `sherds` compound `{ back, left, right, front }` (`ItemStackTemplate`)
/// - 1.20–26.2: `sherds` / `Sherds` string list `[back, left, right, front]`
/// - 1.20.5+ component: `minecraft:pot_decorations` (compound or string list, direct or under `components`)
pub(crate) fn decode_decorated_pot(comp: &NbtCompound) -> Option<BlockEntityData> {
    let mut sherds = [None, None, None, None];
    let slots = ["back", "left", "right", "front"];

    // 1. Check 26.3+ `sherds` compound `{ back, left, right, front }`
    if let Some(sherd_comp) = comp.compound("sherds").or_else(|| comp.compound("Sherds")) {
        for (i, slot) in slots.iter().enumerate() {
            sherds[i] = extract_pot_sherd_slot(sherd_comp, slot);
        }
    }
    // 2. Check 1.20–26.2 `sherds` string list
    else if let Some(sherd_list) = comp
        .list("sherds")
        .or_else(|| comp.list("Sherds"))
        .and_then(|l| l.strings())
    {
        for (i, s) in sherd_list.iter().enumerate().take(4) {
            let s_ref = s.as_str();
            if s_ref != "minecraft:brick" && s_ref != "brick" && !s_ref.is_empty() {
                sherds[i] = Some(s_ref.to_string());
            }
        }
    }
    // 3. Check 1.20.5+ component `minecraft:pot_decorations` (direct or nested)
    else {
        let dec_comp = comp
            .compound("minecraft:pot_decorations")
            .or_else(|| comp.compound("pot_decorations"))
            .or_else(|| {
                comp.compound("components").and_then(|c| {
                    c.compound("minecraft:pot_decorations")
                        .or_else(|| c.compound("pot_decorations"))
                })
            });

        let dec_list = comp
            .list("minecraft:pot_decorations")
            .or_else(|| comp.list("pot_decorations"))
            .or_else(|| {
                comp.compound("components").and_then(|c| {
                    c.list("minecraft:pot_decorations")
                        .or_else(|| c.list("pot_decorations"))
                })
            });

        if let Some(decorations) = dec_comp {
            for (i, slot) in slots.iter().enumerate() {
                sherds[i] = extract_pot_sherd_slot(decorations, slot);
            }
        } else if let Some(l) = dec_list.and_then(|l| l.strings()) {
            for (i, s) in l.iter().enumerate().take(4) {
                let s_ref = s.as_str();
                if s_ref != "minecraft:brick" && s_ref != "brick" && !s_ref.is_empty() {
                    sherds[i] = Some(s_ref.to_string());
                }
            }
        }
    }

    Some(mtk_model::BlockEntityData::DecoratedPot { sherds })
}

/// Maps numeric Minecraft dye color ID (`0..=15`) to its canonical color name.
pub(crate) fn dye_color_id_to_name(id: i32) -> &'static str {
    match id {
        1 => "orange",
        2 => "magenta",
        3 => "light_blue",
        4 => "yellow",
        5 => "lime",
        6 => "pink",
        7 => "gray",
        8 => "light_gray",
        9 => "cyan",
        10 => "purple",
        11 => "blue",
        12 => "brown",
        13 => "green",
        14 => "red",
        15 => "black",
        _ => "white",
    }
}

/// Decodes Banner NBT data (pre-1.20.5 `Patterns` list and 1.20.5+ `minecraft:banner_patterns` component).
pub(crate) fn decode_banner(
    comp: &NbtCompound,
    invert_legacy_banner_colors: bool,
) -> Option<BlockEntityData> {
    // 1. Determine base color (strings in 1.13+, inverted `Base` int in 1.8–1.12.2)
    let base_color = comp
        .string("BaseColor")
        .or_else(|| comp.string("base_color"))
        .or_else(|| comp.string("minecraft:base_color"))
        .map(|s| s.as_str().to_string())
        .or_else(|| {
            comp.int("Base")
                .or_else(|| comp.byte("Base").map(|b| b as i32))
                .map(|raw| {
                    let id = if invert_legacy_banner_colors {
                        15 - raw
                    } else {
                        raw
                    };
                    dye_color_id_to_name(id).to_string()
                })
        })
        .unwrap_or_else(|| "white".to_string());

    let mut patterns = Vec::new();

    // 2. Pre-1.20.5 `Patterns` list
    if let Some(pattern_list) = comp
        .list("Patterns")
        .or_else(|| comp.list("patterns"))
        .and_then(|l| l.compounds())
    {
        for p_comp in pattern_list {
            let pat = p_comp
                .string("Pattern")
                .or_else(|| p_comp.string("pattern"))
                .map(|s| s.as_str().to_string())
                .unwrap_or_else(|| "base".to_string());

            let col = p_comp
                .string("Color")
                .or_else(|| p_comp.string("color"))
                .map(|s| s.as_str().to_string())
                .or_else(|| {
                    p_comp
                        .int("Color")
                        .or_else(|| p_comp.byte("Color").map(|b| b as i32))
                        .or_else(|| p_comp.int("color"))
                        .map(|raw| {
                            let id = if invert_legacy_banner_colors {
                                15 - raw
                            } else {
                                raw
                            };
                            dye_color_id_to_name(id).to_string()
                        })
                })
                .unwrap_or_else(|| "white".to_string());

            patterns.push(BannerPatternLayer::new(pat, col));
        }
    }
    // 3. 1.20.5+ component `minecraft:banner_patterns` (direct or nested)
    else {
        let pattern_list = comp
            .list("minecraft:banner_patterns")
            .or_else(|| comp.list("banner_patterns"))
            .or_else(|| {
                comp.compound("components").and_then(|c| {
                    c.list("minecraft:banner_patterns")
                        .or_else(|| c.list("banner_patterns"))
                })
            });

        if let Some(comp_patterns) = pattern_list.and_then(|l| l.compounds()) {
            for p_comp in comp_patterns {
                let pat = p_comp
                    .string("pattern")
                    .or_else(|| p_comp.string("pattern_id"))
                    .map(|s| s.as_str().to_string())
                    .unwrap_or_else(|| "base".to_string());

                let col = p_comp
                    .string("color")
                    .map(|s| s.as_str().to_string())
                    .unwrap_or_else(|| "white".to_string());

                patterns.push(BannerPatternLayer::new(pat, col));
            }
        }
    }

    Some(mtk_model::BlockEntityData::Banner {
        base_color,
        patterns,
    })
}

/// Decodes a string or int_array UUID from an NBT compound (MC 1.16+ uses 4-int array).
fn decode_nbt_uuid(comp: &NbtCompound, key: &str) -> Option<String> {
    if let Some(s) = comp.string(key) {
        return Some(s.as_str().to_string());
    }
    if let Some(arr) = comp.int_array(key) {
        if arr.len() == 4 {
            let u = ((arr[0] as u32 as u128) << 96)
                | ((arr[1] as u32 as u128) << 64)
                | ((arr[2] as u32 as u128) << 32)
                | (arr[3] as u32 as u128);
            return Some(format!("{:032x}", u));
        }
    }
    None
}

/// Decodes Skull / Head NBT data (Rot, SkullOwner, and 1.20.5+ `profile` / `minecraft:profile` component).
///
/// `item_id` lets the item path resolve the species from the item id (`dragon_head`); block
/// entities carry a bare `minecraft:skull` id and get their species patched from the block
/// state instead.
pub(crate) fn decode_skull(comp: &NbtCompound, item_id: Option<&str>) -> Option<BlockEntityData> {
    let rotation = comp
        .byte("Rot")
        .or_else(|| comp.int("Rot").map(|i| i as i8))
        .map(|r| (r as u8) & 0x0F);

    let profile = decode_profile(comp);
    let kind = match item_id
        .and_then(|id| SkullKind::from_block_name(id.strip_prefix("minecraft:").unwrap_or(id)))
    {
        Some(kind) => kind,
        None if profile.is_some() => SkullKind::Player,
        None => SkullKind::Skeleton,
    };

    Some(mtk_model::BlockEntityData::Skull {
        kind,
        rotation,
        profile,
    })
}

/// Decodes player profile data from either 1.20.5+ `profile`, pre-1.20.5 `SkullOwner`,
/// or component-based `minecraft:profile`.
fn decode_profile(comp: &NbtCompound) -> Option<PlayerProfileData> {
    // 1. Direct profile compound (1.20.5+ block entity), SkullOwner (pre-1.20.5),
    // Owner (pre-1.16 block entity), or component `minecraft:profile`
    let prof_comp = comp
        .compound("profile")
        .or_else(|| comp.compound("SkullOwner"))
        .or_else(|| comp.compound("Owner"))
        .or_else(|| comp.compound("minecraft:profile"))
        .or_else(|| {
            comp.compound("components").and_then(|c| {
                c.compound("minecraft:profile")
                    .or_else(|| c.compound("profile"))
            })
        });

    if let Some(p) = prof_comp {
        let name = p
            .string("name")
            .or_else(|| p.string("Name"))
            .map(|s| s.as_str().to_string());
        let id = decode_nbt_uuid(p, "id").or_else(|| decode_nbt_uuid(p, "Id"));

        let mut skin_b64: Option<String> = None;
        // In 1.20.5+, properties is a list of compounds [{name: "textures", value: "..."}]
        if let Some(props) = p
            .list("properties")
            .or_else(|| p.list("Properties"))
            .and_then(|l| l.compounds())
        {
            for prop in &props {
                if prop
                    .string("name")
                    .or_else(|| prop.string("Name"))
                    .map(|s| s.as_str().eq_ignore_ascii_case("textures"))
                    .unwrap_or(false)
                {
                    skin_b64 = prop
                        .string("value")
                        .or_else(|| prop.string("Value"))
                        .map(|s| s.as_str().to_string());
                    break;
                }
            }
        }
        // In pre-1.20.5, Properties is a compound containing textures list: Properties: { textures: [{ Value: "..." }] }
        if skin_b64.is_none() {
            if let Some(props_comp) = p
                .compound("Properties")
                .or_else(|| p.compound("properties"))
            {
                if let Some(tex_list) = props_comp
                    .list("textures")
                    .or_else(|| props_comp.list("Textures"))
                    .and_then(|l| l.compounds())
                {
                    if let Some(first) = tex_list.first() {
                        skin_b64 = first
                            .string("Value")
                            .or_else(|| first.string("value"))
                            .map(|s| s.as_str().to_string());
                    }
                }
            }
        }

        return Some(PlayerProfileData::new(name, id, None, skin_b64));
    }

    // 2. Direct string owner / profile
    if let Some(s) = comp
        .string("profile")
        .or_else(|| comp.string("SkullOwner"))
        .or_else(|| comp.string("Owner"))
        .or_else(|| comp.string("ExtraType"))
    {
        return Some(PlayerProfileData::new(
            Some(s.as_str().to_string()),
            None,
            None,
            None,
        ));
    }

    // 3. Direct int array UUID owner / profile
    let arr = comp
        .int_array("profile")
        .or_else(|| comp.int_array("SkullOwner"));
    if let Some(arr) = arr {
        if arr.len() == 4 {
            let u = ((arr[0] as u32 as u128) << 96)
                | ((arr[1] as u32 as u128) << 64)
                | ((arr[2] as u32 as u128) << 32)
                | (arr[3] as u32 as u128);
            return Some(PlayerProfileData::new(
                None,
                Some(format!("{:032x}", u)),
                None,
                None,
            ));
        }
    }

    None
}

#[cfg(test)]
#[path = "block_entity_tests.rs"]
mod tests;
