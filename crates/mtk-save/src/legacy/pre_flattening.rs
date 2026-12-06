//! Pre-flattening (Minecraft 1.2–1.12.2) Anvil chunk decoder.
//!
//! Converts numeric `Blocks`/`Data`/`Add` nibble arrays to modern canonical 1.13+
//! blockstate strings via the frozen Mojang `BlockStateData` lookup table and applies
//! `ChunkPalettedStorageFix` TileEntity and neighbor fixups.

use std::collections::HashMap;
use std::sync::OnceLock;

use glam::IVec3;
use mtk_core::constants::voxel::{block_index, SECTION_VOLUME};
use mtk_voxel_storage::SectionStorage;

use super::fixups::apply_post_pass_fixups;
use super::upgrade::{upgrade_block_state, UpgradeContext};
use crate::entities::block_entity::decode_block_entity;
use crate::error::SaveError;
use crate::format::chunk::ChunkParser;
use crate::nbt::NbtCompound;

pub(super) const SECTION_LEN: usize = 16;

const LEGACY_TABLE_TSV: &str = include_str!("legacy_blockstates.tsv");
const TABLE_LEN: usize = 4096;

/// Returns the cached 4096-entry lookup table mapping `(block_id << 4) | meta` to modern canonical states.
fn legacy_blockstate_table() -> &'static [Option<String>; TABLE_LEN] {
    static TABLE: OnceLock<Box<[Option<String>; TABLE_LEN]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut arr: Vec<Option<String>> = vec![None; TABLE_LEN];
        for line in LEGACY_TABLE_TSV.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((idx_str, raw_state)) = trimmed.split_once('\t') {
                if let Ok(idx) = idx_str.parse::<usize>() {
                    if idx < TABLE_LEN {
                        arr[idx] = Some(upgrade_tsv_entry(raw_state));
                    }
                }
            }
        }
        arr.into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!("table length is fixed to 4096"))
    })
}

fn upgrade_tsv_entry(raw_state: &str) -> String {
    if raw_state.starts_with("%%FILTER_ME%%") {
        return raw_state.to_string();
    }
    let (name, props_part) = match raw_state.split_once('[') {
        Some((n, rest)) => (n, Some(rest.trim_end_matches(']'))),
        None => (raw_state, None),
    };
    let mut props = Vec::new();
    if let Some(pstr) = props_part {
        for pair in pstr.split(',') {
            if let Some((k, v)) = pair.split_once('=') {
                props.push((k.to_string(), v.to_string()));
            }
        }
    }
    let upgraded_name = upgrade_block_state(name, &mut props, UpgradeContext::latest(1451));
    format_state(&upgraded_name, &mut props)
}

fn format_state(name: &str, props: &mut [(String, String)]) -> String {
    if props.is_empty() {
        return name.to_string();
    }
    props.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::with_capacity(name.len() + 32);
    out.push_str(name);
    out.push('[');
    for (idx, (k, v)) in props.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    out.push(']');
    out
}

#[inline]
fn nibble(bytes: &[u8], idx: usize) -> u8 {
    let byte = bytes[idx >> 1];
    if (idx & 1) == 0 {
        byte & 0x0F
    } else {
        (byte >> 4) & 0x0F
    }
}

pub(super) struct LegacySection {
    palette: Vec<String>,
    palette_map: HashMap<String, u16>,
    voxels: Vec<u16>,
    pub(super) fix_positions: Vec<(u8, u16)>,
}

impl LegacySection {
    fn new() -> Self {
        let mut palette_map = HashMap::new();
        palette_map.insert("minecraft:air".to_string(), 0);
        Self {
            palette: vec!["minecraft:air".to_string()],
            palette_map,
            voxels: vec![0u16; SECTION_VOLUME],
            fix_positions: Vec::new(),
        }
    }

    fn intern(&mut self, state: &str) -> u16 {
        if let Some(&id) = self.palette_map.get(state) {
            return id;
        }
        let id = self.palette.len() as u16;
        let owned = state.to_string();
        self.palette_map.insert(owned.clone(), id);
        self.palette.push(owned);
        id
    }

    #[inline]
    pub(super) fn get_state(&self, idx: usize) -> &str {
        self.palette
            .get(self.voxels[idx] as usize)
            .map(String::as_str)
            .unwrap_or("minecraft:air")
    }

    #[inline]
    pub(super) fn set_state(&mut self, idx: usize, state: &str) {
        let pal_id = self.intern(state);
        self.voxels[idx] = pal_id;
    }
}

/// Parses a pre-flattening (1.2–1.12.2) `Level` compound into modern `SectionStorage` slices.
pub(crate) fn parse_pre_flattening_chunk(
    level: &NbtCompound,
    chunk_coord: IVec3,
    min_section_y: i32,
    max_section_y: i32,
    target_data_version: i32,
) -> Result<Vec<SectionStorage>, SaveError> {
    let _ = target_data_version;
    let table = legacy_blockstate_table();
    let sections_list = match level.list("Sections").and_then(|l| l.compounds()) {
        Some(list) => list,
        None => return Ok(Vec::new()),
    };

    let legacy_biomes: Option<Vec<i32>> = level
        .byte_array("Biomes")
        .map(|bytes| bytes.iter().map(|&b| b as i32).collect())
        .or_else(|| level.int_array("Biomes"));

    let te_list = level.list("TileEntities").and_then(|l| l.compounds());
    let mut tile_entities: HashMap<usize, NbtCompound> = HashMap::new();
    if let Some(ref list) = te_list {
        let cx_check = level.int("xPos").or_else(|| level.int("x_pos"));
        let cz_check = level.int("zPos").or_else(|| level.int("z_pos"));
        for te in list {
            let x = te.int("x").unwrap_or(0);
            let y = te.int("y").unwrap_or(0);
            let z = te.int("z").unwrap_or(0);
            if cx_check.is_some_and(|cx| x.div_euclid(16) != cx)
                || cz_check.is_some_and(|cz| z.div_euclid(16) != cz)
                || !(0..256).contains(&y)
            {
                continue;
            }
            let pos = ((y as usize) << 8)
                | ((z.rem_euclid(16) as usize) << 4)
                | (x.rem_euclid(16) as usize);
            tile_entities.insert(pos, te.clone());
        }
    }

    let mut grid: [Option<LegacySection>; 16] = std::array::from_fn(|_| None);

    for sec_comp in sections_list {
        let Some(sec_y) = sec_comp
            .byte("Y")
            .map(|b| b as i32)
            .or_else(|| sec_comp.int("Y"))
        else {
            continue;
        };
        if !(0..16).contains(&sec_y) {
            continue;
        }
        let Some(blocks) = sec_comp.byte_array("Blocks") else {
            continue;
        };
        if blocks.len() < SECTION_VOLUME {
            continue;
        }
        let data = sec_comp.byte_array("Data").filter(|d| d.len() >= 2048);
        let add = sec_comp.byte_array("Add").filter(|a| a.len() >= 2048);

        let mut sec = LegacySection::new();
        let mut table_to_pal = [u16::MAX; TABLE_LEN];
        table_to_pal[0] = 0;

        for idx in 0..SECTION_VOLUME {
            let add_nibble = add.map_or(0u16, |a| nibble(a, idx) as u16);
            let full_id = (blocks[idx] as u16) | (add_nibble << 8);
            if full_id >= 256 {
                // Pre-1.13 mod block IDs have no static vanilla state mapping.
                continue;
            }
            let raw_id = full_id as u8;
            let meta = data.map_or(0u8, |d| nibble(d, idx));
            let table_idx = ((raw_id as usize) << 4) | (meta as usize);

            if matches!(
                raw_id,
                2 | 3 | 25 | 26 | 64 | 71 | 86 | 110 | 140 | 144 | 175 | 176 | 177 | 193..=197
            ) {
                sec.fix_positions.push((raw_id, idx as u16));
            }

            let pal_id = if table_to_pal[table_idx] != u16::MAX {
                table_to_pal[table_idx]
            } else {
                let id = match table[table_idx].as_deref() {
                    Some(st) => sec.intern(st),
                    None => 0,
                };
                table_to_pal[table_idx] = id;
                id
            };
            sec.voxels[idx] = pal_id;
        }

        grid[sec_y as usize] = Some(sec);
    }

    let converted_from_alpha = level.byte("convertedFromAlphaFormat").unwrap_or(0) != 0;
    apply_post_pass_fixups(&mut grid, &tile_entities, converted_from_alpha);

    let mut out = Vec::new();
    for (sec_idx, maybe_sec) in grid.into_iter().enumerate() {
        let sec_y = sec_idx as i32;
        if sec_y < min_section_y || sec_y > max_section_y {
            continue;
        }
        let Some(sec) = maybe_sec else {
            continue;
        };

        let mut storage = SectionStorage::new(IVec3::new(chunk_coord.x, sec_y, chunk_coord.z));
        let mut pal_remap = vec![u16::MAX; sec.palette.len()];
        pal_remap[0] = 0;

        let mut non_air = 0u32;
        for (mc_idx, &old_pal) in sec.voxels.iter().enumerate() {
            let old_idx = old_pal as usize;
            let mut new_pal = pal_remap[old_idx];
            if new_pal == u16::MAX {
                let st = sec.palette[old_idx].as_str();
                if st == "minecraft:air" || st.starts_with("%%FILTER_ME%%") {
                    new_pal = 0;
                } else {
                    new_pal = storage.palette.len() as u16;
                    storage.palette.push(st.to_string());
                }
                pal_remap[old_idx] = new_pal;
            }
            if new_pal != 0 {
                let lx = mc_idx & 15;
                let lz = (mc_idx >> 4) & 15;
                let ly = (mc_idx >> 8) & 15;
                storage.voxels[block_index(lx, ly, lz)] = new_pal;
                non_air += 1;
            }
        }
        storage.non_air_count = non_air;

        if non_air == 0 {
            continue;
        }

        storage.biomes = legacy_biomes
            .as_deref()
            .and_then(|b| ChunkParser::parse_legacy_section_biomes(b, sec_y));

        // Attach visual BlockEntities (banners, skulls) located inside this section.
        let sec_y_min = sec_idx << 12;
        let sec_y_max = sec_y_min + SECTION_VOLUME;
        for (&pos, be_comp) in &tile_entities {
            if pos >= sec_y_min && pos < sec_y_max {
                if let Some(mut entity_data) =
                    decode_block_entity(be_comp, true, UpgradeContext::new(0, target_data_version))
                {
                    let local_mc = pos & 4095;
                    let lx = local_mc & 15;
                    let lz = (local_mc >> 4) & 15;
                    let ly = (local_mc >> 8) & 15;
                    let local_idx = block_index(lx, ly, lz) as u16;
                    let state_str = storage.get_local_state(lx, ly, lz);

                    match entity_data {
                        mtk_model::BlockEntityData::Skull {
                            ref mut kind,
                            ref profile,
                            ..
                        } if profile.is_none() => {
                            if let Some(resolved_kind) =
                                mtk_model::skull::SkullKind::from_block_name(state_str)
                            {
                                *kind = resolved_kind;
                            }
                        }
                        mtk_model::BlockEntityData::Banner {
                            ref mut base_color, ..
                        } => {
                            if let Some(resolved_color) =
                                mtk_model::banner::extract_banner_color_from_state(state_str)
                            {
                                *base_color = resolved_color.to_string();
                            }
                        }
                        _ => {}
                    }
                    storage.block_entities.insert(local_idx, entity_data);
                }
            }
        }

        out.push(storage);
    }

    Ok(out)
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
mod tests;
