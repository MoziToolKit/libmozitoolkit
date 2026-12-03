//! Authoritative vanilla Minecraft `MapColor` RGBA8 palette decoder.
//!
//! Shared SSOT between `mtk-save` (on-disk `map_<id>.dat` / `maps/<id>.dat`) and
//! `mtk-sync` (live-synced `MapItemSavedData.colors` payloads).

use alloc::vec;
use alloc::vec::Vec;

/// Side length (in pixels) of a vanilla Minecraft filled map.
pub const MAP_DIMENSION: usize = 128;

/// Total pixel count (`128 * 128 = 16,384`) of a vanilla Minecraft filled map.
pub const MAP_PIXEL_COUNT: usize = MAP_DIMENSION * MAP_DIMENSION;

/// Total RGBA8 byte size (`128 * 128 * 4 = 65,536`) of a decoded filled map.
pub const MAP_RGBA8_BYTE_LEN: usize = MAP_PIXEL_COUNT * 4;

/// Authoritative vanilla `MapColor` base 24-bit RGB table (IDs 0..=61).
///
/// Sourced directly from `net.minecraft.world.level.material.MapColor`.
const MAP_BASE_COLORS: [u32; 62] = [
    0,        // 0:  NONE (transparent)
    8368696,  // 1:  GRASS
    16247203, // 2:  SAND
    13092807, // 3:  WOOL
    16711680, // 4:  FIRE
    10526975, // 5:  ICE
    10987431, // 6:  METAL
    31744,    // 7:  PLANT
    16777215, // 8:  SNOW
    10791096, // 9:  CLAY
    9923917,  // 10: DIRT
    7368816,  // 11: STONE
    4210943,  // 12: WATER
    9402184,  // 13: WOOD
    16776437, // 14: QUARTZ
    14188339, // 15: COLOR_ORANGE
    11685080, // 16: COLOR_MAGENTA
    6724056,  // 17: COLOR_LIGHT_BLUE
    15066419, // 18: COLOR_YELLOW
    8375321,  // 19: COLOR_LIGHT_GREEN
    15892389, // 20: COLOR_PINK
    5000268,  // 21: COLOR_GRAY
    10066329, // 22: COLOR_LIGHT_GRAY
    5013401,  // 23: COLOR_CYAN
    8339378,  // 24: COLOR_PURPLE
    3361970,  // 25: COLOR_BLUE
    6704179,  // 26: COLOR_BROWN
    6717235,  // 27: COLOR_GREEN
    10040115, // 28: COLOR_RED
    1644825,  // 29: COLOR_BLACK
    16445005, // 30: GOLD
    6085589,  // 31: DIAMOND
    4882687,  // 32: LAPIS
    55610,    // 33: EMERALD
    8476209,  // 34: PODZOL
    7340544,  // 35: NETHER
    13742497, // 36: TERRACOTTA_WHITE
    10441252, // 37: TERRACOTTA_ORANGE
    9787244,  // 38: TERRACOTTA_MAGENTA
    7367818,  // 39: TERRACOTTA_LIGHT_BLUE
    12223780, // 40: TERRACOTTA_YELLOW
    6780213,  // 41: TERRACOTTA_LIGHT_GREEN
    10505550, // 42: TERRACOTTA_PINK
    3746083,  // 43: TERRACOTTA_GRAY
    8874850,  // 44: TERRACOTTA_LIGHT_GRAY
    5725276,  // 45: TERRACOTTA_CYAN
    8014168,  // 46: TERRACOTTA_PURPLE
    4996700,  // 47: TERRACOTTA_BLUE
    4993571,  // 48: TERRACOTTA_BROWN
    5001770,  // 49: TERRACOTTA_GREEN
    9321518,  // 50: TERRACOTTA_RED
    2430480,  // 51: TERRACOTTA_BLACK
    12398641, // 52: CRIMSON_NYLIUM
    9715553,  // 53: CRIMSON_STEM
    6035741,  // 54: CRIMSON_HYPHAE
    1474182,  // 55: WARPED_NYLIUM
    3837580,  // 56: WARPED_STEM
    5647422,  // 57: WARPED_HYPHAE
    1356933,  // 58: WARPED_WART_BLOCK
    6579300,  // 59: DEEPSLATE
    14200723, // 60: RAW_IRON
    8365974,  // 61: GLOW_LICHEN
];

/// Vanilla 4-level brightness multipliers (`LOW=0, NORMAL=1, HIGH=2, LOWEST=3`).
const BRIGHTNESS_MODIFIERS: [u32; 4] = [180, 220, 255, 135];

/// Decodes a single vanilla packed map color byte (`(base_id << 2) | brightness_id`)
/// into an sRGB `[R, G, B, A]` pixel using Mojang's exact integer scaling (`c * mod / 255`).
///
/// Base ID `0` (`MapColor.NONE`) and undefined IDs (`>= 62`) decode to transparent `[0, 0, 0, 0]`.
#[inline]
pub const fn decode_map_color_rgba(packed_id: u8) -> [u8; 4] {
    let base_id = (packed_id >> 2) as usize;
    if base_id == 0 || base_id >= MAP_BASE_COLORS.len() {
        return [0, 0, 0, 0];
    }
    let modifier = BRIGHTNESS_MODIFIERS[(packed_id & 3) as usize];
    let base = MAP_BASE_COLORS[base_id];
    let r = (((base >> 16) & 0xFF) * modifier / 255) as u8;
    let g = (((base >> 8) & 0xFF) * modifier / 255) as u8;
    let b = ((base & 0xFF) * modifier / 255) as u8;
    [r, g, b, 255]
}

/// Decodes up to 16,384 packed `MapColor` bytes into a 128×128 RGBA8 buffer (65,536 bytes).
///
/// Any missing trailing pixels (if `colors.len() < 16_384`) remain transparent `[0, 0, 0, 0]`.
pub fn decode_map_colors_to_rgba(colors: &[u8]) -> Vec<u8> {
    let mut rgba = vec![0u8; MAP_RGBA8_BYTE_LEN];
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for (dst, &packed) in pixels.iter_mut().zip(colors.iter().take(MAP_PIXEL_COUNT)) {
        *dst = decode_map_color_rgba(packed);
    }
    rgba
}
