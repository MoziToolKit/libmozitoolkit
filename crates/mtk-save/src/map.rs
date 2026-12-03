//! Vanilla Minecraft filled map (`data/map_<id>.dat`) NBT decoder and `MapColor` RGBA8 palette.
//!
//! Matches `net.minecraft.world.level.material.MapColor` and
//! `net.minecraft.world.level.saveddata.maps.MapItemSavedData` from Minecraft Java Edition
//! (supporting both classic `data/map_<id>.dat` and modern 1.21.9+/26.x `data/minecraft/map_<id>.dat`).

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::error::SaveError;
use crate::nbt::Nbt;

pub use mtk_core::{
    decode_map_color_rgba, decode_map_colors_to_rgba, MAP_DIMENSION, MAP_PIXEL_COUNT,
    MAP_RGBA8_BYTE_LEN,
};

/// Maximum allowed size of a `map_<id>.dat` file (raw or decompressed, 8 MiB).
const MAX_MAP_DAT_SIZE: usize = 8 * 1024 * 1024;

/// Decoded vanilla Minecraft filled map (`data/map_<id>.dat`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct FilledMapData {
    /// Save `DataVersion` (0 if absent in legacy files).
    pub data_version: i32,
    /// Dimension resource location (e.g. `"minecraft:overworld"`).
    pub dimension: String,
    /// Map center X coordinate in world blocks.
    pub center_x: i32,
    /// Map center Z coordinate in world blocks.
    pub center_z: i32,
    /// Map zoom level (`0..=4`).
    pub scale: u8,
    /// Whether the map is locked via cartography table.
    pub locked: bool,
    /// Whether player position markers are tracked.
    pub tracking_position: bool,
    /// Whether off-map player dots are shown.
    pub unlimited_tracking: bool,
    /// Raw 128×128 packed map color IDs (row-major `y * 128 + x`, North-to-South, West-to-East).
    pub colors: Vec<u8>,
}

impl FilledMapData {
    /// Resolves the on-disk path for filled map `map_id` inside a save directory, checking:
    /// 1. MC 26.x: `data/minecraft/maps/<id>.dat`
    /// 2. MC 1.21.9+: `data/minecraft/map_<id>.dat`
    /// 3. Classic (<= 1.21.8): `data/map_<id>.dat`
    pub fn resolve_world_map_path(world_dir: &Path, map_id: i32) -> Option<PathBuf> {
        let data_dir = world_dir.join("data");
        let v26 = data_dir
            .join("minecraft")
            .join("maps")
            .join(format!("{map_id}.dat"));
        if v26.is_file() {
            return Some(v26);
        }
        let filename = format!("map_{map_id}.dat");
        let modern = data_dir.join("minecraft").join(&filename);
        if modern.is_file() {
            return Some(modern);
        }
        let classic = data_dir.join(&filename);
        if classic.is_file() {
            return Some(classic);
        }
        None
    }

    /// Reads and parses `map_<map_id>.dat` from a Minecraft save directory.
    pub fn read_from_world(world_dir: &Path, map_id: i32) -> Result<Self, SaveError> {
        let path = Self::resolve_world_map_path(world_dir, map_id).ok_or_else(|| {
            SaveError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!(
                    "map_{map_id}.dat not found under {:?}",
                    world_dir.join("data")
                ),
            ))
        })?;
        Self::read_from_file(&path)
    }

    /// Reads and parses a `map_<id>.dat` file (GZip-compressed or uncompressed NBT).
    pub fn read_from_file(file_path: &Path) -> Result<Self, SaveError> {
        let file = File::open(file_path)?;
        let mut raw = Vec::new();
        file.take((MAX_MAP_DAT_SIZE as u64) + 1)
            .read_to_end(&mut raw)?;
        if raw.len() > MAX_MAP_DAT_SIZE {
            return Err(SaveError::InvalidChunkData(format!(
                "map file {:?} exceeded {MAX_MAP_DAT_SIZE} byte limit",
                file_path
            )));
        }
        Self::from_bytes(&raw)
    }

    /// Parses GZip-compressed or uncompressed `map_<id>.dat` bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SaveError> {
        if bytes.len() > MAX_MAP_DAT_SIZE {
            return Err(SaveError::InvalidChunkData(format!(
                "map payload exceeded {MAX_MAP_DAT_SIZE} byte limit"
            )));
        }

        if bytes.starts_with(&[0x1F, 0x8B]) {
            let gz = GzDecoder::new(bytes);
            let mut decompressed = Vec::new();
            gz.take((MAX_MAP_DAT_SIZE as u64) + 1)
                .read_to_end(&mut decompressed)
                .map_err(|e| {
                    SaveError::DecompressionFailed(format!("Failed decompressing map .dat: {e}"))
                })?;
            if decompressed.len() > MAX_MAP_DAT_SIZE {
                return Err(SaveError::DecompressionFailed(format!(
                    "Decompressed map .dat exceeded {MAX_MAP_DAT_SIZE} byte limit"
                )));
            }
            Self::parse_uncompressed_nbt(&decompressed)
        } else {
            Self::parse_uncompressed_nbt(bytes)
        }
    }

    fn parse_uncompressed_nbt(bytes: &[u8]) -> Result<Self, SaveError> {
        let nbt = crate::nbt::read(&mut Cursor::new(bytes))?;
        let base = match nbt {
            Nbt::Some(b) => b,
            Nbt::None => {
                return Err(SaveError::InvalidChunkData(
                    "map .dat contains empty NBT".to_string(),
                ));
            }
        };

        let root = base.as_compound();
        let data_version = root.int("DataVersion").unwrap_or(0);
        let data = root.compound("data").ok_or_else(|| {
            SaveError::InvalidChunkData("Missing 'data' compound in map .dat".to_string())
        })?;

        let raw_colors = data.byte_array("colors").ok_or_else(|| {
            SaveError::InvalidChunkData("Missing 'data.colors' byte array in map .dat".to_string())
        })?;
        if raw_colors.len() != MAP_PIXEL_COUNT {
            return Err(SaveError::InvalidChunkData(format!(
                "Invalid map colors length: expected {MAP_PIXEL_COUNT}, got {}",
                raw_colors.len()
            )));
        }

        let dimension = data
            .string("dimension")
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| {
                // Pre-1.16 saves stored numeric dimension IDs as Byte or Int.
                let id = data
                    .int("dimension")
                    .or_else(|| data.byte("dimension").map(i32::from))?;
                Some(match id {
                    -1 => "minecraft:the_nether".to_string(),
                    1 => "minecraft:the_end".to_string(),
                    _ => "minecraft:overworld".to_string(),
                })
            })
            .unwrap_or_else(|| "minecraft:overworld".to_string());

        let center_x = data.int("xCenter").unwrap_or(0);
        let center_z = data.int("zCenter").unwrap_or(0);
        let scale = data.byte("scale").unwrap_or(0).clamp(0, 4) as u8;
        let locked = data.byte("locked").unwrap_or(0) != 0;
        let tracking_position = data.byte("trackingPosition").unwrap_or(1) != 0;
        let unlimited_tracking = data.byte("unlimitedTracking").unwrap_or(0) != 0;

        Ok(Self {
            data_version,
            dimension,
            center_x,
            center_z,
            scale,
            locked,
            tracking_position,
            unlimited_tracking,
            colors: raw_colors.to_vec(),
        })
    }

    /// Decodes the 128×128 packed map color IDs into a contiguous RGBA8 pixel buffer
    /// (`128 * 128 * 4 = 65,536` bytes, row-major top-to-bottom).
    pub fn decode_rgba8(&self) -> Vec<u8> {
        decode_map_colors_to_rgba(&self.colors)
    }

    /// Decodes the 128×128 packed map color IDs into a caller-supplied 65,536-byte RGBA8 slice.
    pub fn decode_rgba8_into(&self, dst: &mut [u8]) -> Result<(), SaveError> {
        if dst.len() != MAP_RGBA8_BYTE_LEN {
            return Err(SaveError::InvalidChunkData(format!(
                "Invalid RGBA8 output buffer length: expected {MAP_RGBA8_BYTE_LEN}, got {}",
                dst.len()
            )));
        }
        for (px, &packed) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.colors.iter())
        {
            *px = decode_map_color_rgba(packed);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "map_tests.rs"]
mod tests;
