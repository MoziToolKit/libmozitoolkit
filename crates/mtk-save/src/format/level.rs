use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use crate::loader::normalize_dimension;
use crate::nbt::{Nbt, NbtCompound};
use flate2::read::GzDecoder;
use glam::IVec3;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::error::SaveError;

/// Maximum allowed size of `level.dat` (raw or decompressed, 64 MiB).
const MAX_LEVEL_DAT_SIZE: usize = 64 * 1024 * 1024;
/// Maximum allowed size of a single `playerdata/<uuid>.dat` file (16 MiB).
const MAX_PLAYER_DAT_SIZE: usize = 16 * 1024 * 1024;

/// Last known player position, look rotation, and dimension parsed from `level.dat`
/// (`Data.Player`) or `playerdata/<uuid>.dat`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PlayerLocation {
    /// Player world position `[x, y, z]` in Minecraft coordinates.
    pub position: [f64; 3],
    /// Player look rotation `[yaw_deg, pitch_deg]` in Minecraft degrees.
    pub rotation: [f32; 2],
    /// Normalized dimension key (`"overworld"`, `"the_nether"`, `"the_end"`, or custom `ns:dim`).
    pub dimension: String,
    /// Optional player identifier (e.g. UUID stem from `playerdata/<uuid>.dat`).
    pub player_id: Option<String>,
}

/// World metadata extracted from `level.dat`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LevelData {
    /// Human-readable world name.
    pub level_name: String,
    /// Game version name string (e.g. "1.20.4", "1.21.1").
    pub version_name: String,
    /// DataVersion integer (e.g. 2844 for 1.18, 3700+ for 1.20.4+).
    pub data_version: i32,
    /// World spawn coordinates `[X, Y, Z]`.
    pub spawn: IVec3,
    /// Singleplayer `Data.Player` location when embedded in `level.dat`.
    pub player: Option<PlayerLocation>,
    /// World age in ticks.
    pub time: i64,
    /// Time of day in ticks (`0..24000`).
    pub day_time: i64,
    /// Whether the world is running in Hardcore mode.
    pub hardcore: bool,
    /// Default game mode index (0=Survival, 1=Creative, 2=Adventure, 3=Spectator).
    pub game_type: i32,
}

pub(crate) fn parse_player_compound(
    comp: &NbtCompound<'_>,
    player_id: Option<String>,
) -> Option<PlayerLocation> {
    let pos = comp.list("Pos").and_then(|l| l.doubles())?;
    if pos.len() < 3 || !pos[0].is_finite() || !pos[1].is_finite() || !pos[2].is_finite() {
        return None;
    }

    let rotation = comp
        .list("Rotation")
        .and_then(|l| l.floats())
        .filter(|r| r.len() >= 2 && r[0].is_finite() && r[1].is_finite())
        .map(|r| [r[0], r[1]])
        .unwrap_or([0.0, 0.0]);

    let dimension = if let Some(dim_str) = comp.string("Dimension") {
        normalize_dimension(Some(dim_str.as_str()))
    } else if let Some(dim_int) = comp.int("Dimension") {
        match dim_int {
            -1 => "the_nether".to_string(),
            1 => "the_end".to_string(),
            _ => "overworld".to_string(),
        }
    } else {
        "overworld".to_string()
    };

    Some(PlayerLocation {
        position: [pos[0], pos[1], pos[2]],
        rotation,
        dimension,
        player_id,
    })
}

pub(crate) fn format_uuid_from_ints(ints: &[i32]) -> Option<String> {
    if ints.len() != 4 {
        return None;
    }
    let a = ints[0] as u32;
    let b = ints[1] as u32;
    let c = ints[2] as u32;
    let d = ints[3] as u32;
    Some(format!(
        "{a:08x}-{:04x}-{:04x}-{:04x}-{:04x}{d:08x}",
        (b >> 16) & 0xFFFF,
        b & 0xFFFF,
        (c >> 16) & 0xFFFF,
        c & 0xFFFF,
    ))
}

/// Reads `Data.singleplayer_uuid` (`IntArray(4)`, MC 26.x) from `level.dat` if present.
pub(crate) fn read_singleplayer_uuid(file_path: &Path) -> Option<String> {
    let file = File::open(file_path).ok()?;
    let mut raw = Vec::new();
    file.take((MAX_LEVEL_DAT_SIZE as u64) + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > MAX_LEVEL_DAT_SIZE {
        return None;
    }
    let decoded = if raw.starts_with(&[0x1F, 0x8B]) {
        let gz = GzDecoder::new(raw.as_slice());
        let mut out = Vec::new();
        gz.take((MAX_LEVEL_DAT_SIZE as u64) + 1)
            .read_to_end(&mut out)
            .ok()?;
        if out.len() > MAX_LEVEL_DAT_SIZE {
            return None;
        }
        out
    } else {
        raw
    };
    let nbt = crate::nbt::read(&mut Cursor::new(&decoded)).ok()?;
    let Nbt::Some(base) = nbt else {
        return None;
    };
    let ints = base
        .as_compound()
        .compound("Data")?
        .int_array("singleplayer_uuid")?;
    format_uuid_from_ints(&ints)
}

pub(crate) fn read_player_dat_file(
    file_path: &Path,
    player_id: Option<String>,
) -> Option<PlayerLocation> {
    let file = File::open(file_path).ok()?;
    let mut raw = Vec::new();
    file.take((MAX_PLAYER_DAT_SIZE as u64) + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > MAX_PLAYER_DAT_SIZE {
        return None;
    }
    let decoded = if raw.starts_with(&[0x1F, 0x8B]) {
        let gz = GzDecoder::new(raw.as_slice());
        let mut out = Vec::new();
        gz.take((MAX_PLAYER_DAT_SIZE as u64) + 1)
            .read_to_end(&mut out)
            .ok()?;
        if out.len() > MAX_PLAYER_DAT_SIZE {
            return None;
        }
        out
    } else {
        raw
    };
    let nbt = crate::nbt::read(&mut Cursor::new(&decoded)).ok()?;
    let base = match nbt {
        Nbt::Some(b) => b,
        Nbt::None => return None,
    };
    parse_player_compound(base.as_compound(), player_id)
}

impl LevelData {
    /// Reads and parses `level.dat` (GZip-compressed or uncompressed NBT) from a file path.
    pub(crate) fn read_from_file(file_path: &Path) -> Result<Self, SaveError> {
        if !file_path.exists() {
            return Err(SaveError::LevelDatNotFound(file_path.to_path_buf()));
        }

        let file = File::open(file_path)?;
        let mut raw = Vec::new();
        file.take((MAX_LEVEL_DAT_SIZE as u64) + 1)
            .read_to_end(&mut raw)?;
        if raw.len() > MAX_LEVEL_DAT_SIZE {
            return Err(SaveError::InvalidChunkData(format!(
                "level.dat exceeded {MAX_LEVEL_DAT_SIZE} byte limit"
            )));
        }

        Self::from_bytes(&raw)
    }

    /// Parses GZip-compressed or uncompressed `level.dat` bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SaveError> {
        if bytes.len() > MAX_LEVEL_DAT_SIZE {
            return Err(SaveError::InvalidChunkData(format!(
                "level.dat exceeded {MAX_LEVEL_DAT_SIZE} byte limit"
            )));
        }

        if bytes.starts_with(&[0x1F, 0x8B]) {
            let gz = GzDecoder::new(bytes);
            let mut decompressed = Vec::new();
            gz.take((MAX_LEVEL_DAT_SIZE as u64) + 1)
                .read_to_end(&mut decompressed)
                .map_err(|e| {
                    SaveError::DecompressionFailed(format!("Failed decompressing level.dat: {e}"))
                })?;
            if decompressed.len() > MAX_LEVEL_DAT_SIZE {
                return Err(SaveError::DecompressionFailed(format!(
                    "Decompressed level.dat exceeded {MAX_LEVEL_DAT_SIZE} byte limit"
                )));
            }
            Self::parse_uncompressed_nbt(&decompressed)
        } else {
            Self::parse_uncompressed_nbt(bytes)
        }
    }

    /// Parses uncompressed NBT payload of `level.dat`.
    fn parse_uncompressed_nbt(bytes: &[u8]) -> Result<Self, SaveError> {
        let nbt = crate::nbt::read(&mut Cursor::new(bytes))?;
        let base = match nbt {
            Nbt::Some(b) => b,
            Nbt::None => {
                return Err(SaveError::InvalidChunkData(
                    "level.dat contains empty NBT".to_string(),
                ))
            }
        };

        let root = base.as_compound();
        let data = root.compound("Data").ok_or_else(|| {
            SaveError::InvalidChunkData("Missing 'Data' compound in level.dat".to_string())
        })?;

        let level_name = data
            .string("LevelName")
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Minecraft World".to_string());

        let version_name = data
            .compound("Version")
            .and_then(|v| v.string("Name"))
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Unknown".to_string());

        let data_version = data.int("DataVersion").unwrap_or(0);

        // 1.21.9+/26.x stores spawn inside `Data.spawn.pos`, while classic saves use `SpawnX/Y/Z`.
        let spawn = data
            .compound("spawn")
            .and_then(|s| s.int_array("pos"))
            .filter(|arr| arr.len() >= 3)
            .map(|arr| IVec3::new(arr[0], arr[1], arr[2]))
            .unwrap_or_else(|| {
                let spawn_x = data.int("SpawnX").unwrap_or(0);
                let spawn_y = data.int("SpawnY").unwrap_or(64);
                let spawn_z = data.int("SpawnZ").unwrap_or(0);
                IVec3::new(spawn_x, spawn_y, spawn_z)
            });

        let player = data
            .compound("Player")
            .and_then(|p| parse_player_compound(p, None));

        let time = data.long("Time").unwrap_or(0);
        let day_time = data.long("DayTime").unwrap_or(0);
        // Classic saves store `Data.hardcore`; MC 26.x moves it to `Data.difficulty_settings.hardcore`.
        let hardcore = data
            .byte("hardcore")
            .or_else(|| {
                data.compound("difficulty_settings")
                    .and_then(|ds| ds.byte("hardcore"))
            })
            .unwrap_or(0)
            != 0;
        let game_type = data.int("GameType").unwrap_or(0);

        Ok(Self {
            level_name,
            version_name,
            data_version,
            spawn,
            player,
            time,
            day_time,
            hardcore,
            game_type,
        })
    }

    /// Returns `true` when this save predates the 1.13 "Flattening" (`DataVersion < 1451`),
    /// where connection properties (double chests, stair corners, fences, walls, panes) are not
    /// stored on disk and upgrading once in a newer game client is recommended.
    #[inline]
    pub fn is_pre_flattening(&self) -> bool {
        self.data_version < 1451
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::*;

    fn push_tag_header(buf: &mut Vec<u8>, tag_type: u8, name: &str) {
        buf.push(tag_type);
        buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
        buf.extend_from_slice(name.as_bytes());
    }

    fn push_string_tag(buf: &mut Vec<u8>, name: &str, value: &str) {
        push_tag_header(buf, TAG_STRING, name);
        buf.extend_from_slice(&(value.len() as u16).to_be_bytes());
        buf.extend_from_slice(value.as_bytes());
    }

    fn push_int_tag(buf: &mut Vec<u8>, name: &str, value: i32) {
        push_tag_header(buf, TAG_INT, name);
        buf.extend_from_slice(&value.to_be_bytes());
    }

    fn build_level_dat_nbt(
        modern_spawn: Option<[i32; 3]>,
        classic_spawn: Option<[i32; 3]>,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        push_tag_header(&mut buf, TAG_COMPOUND, "");
        push_tag_header(&mut buf, TAG_COMPOUND, "Data");
        push_string_tag(&mut buf, "LevelName", "Test World");
        push_int_tag(&mut buf, "DataVersion", 4903);

        push_tag_header(&mut buf, TAG_COMPOUND, "Version");
        push_string_tag(&mut buf, "Name", "26.2");
        buf.push(TAG_END);

        if let Some(pos) = modern_spawn {
            push_tag_header(&mut buf, TAG_COMPOUND, "spawn");
            push_string_tag(&mut buf, "dimension", "minecraft:overworld");
            push_tag_header(&mut buf, TAG_INT_ARRAY, "pos");
            buf.extend_from_slice(&3i32.to_be_bytes());
            for v in pos {
                buf.extend_from_slice(&v.to_be_bytes());
            }
            buf.push(TAG_END);
        }

        if let Some([sx, sy, sz]) = classic_spawn {
            push_int_tag(&mut buf, "SpawnX", sx);
            push_int_tag(&mut buf, "SpawnY", sy);
            push_int_tag(&mut buf, "SpawnZ", sz);
        }

        buf.push(TAG_END); // Data
        buf.push(TAG_END); // root
        buf
    }

    #[test]
    fn test_read_level_dat_classic_and_modern_spawn() {
        let classic_bytes = build_level_dat_nbt(None, Some([12, 72, -34]));
        let classic = LevelData::from_bytes(&classic_bytes).unwrap();
        assert_eq!(classic.level_name, "Test World");
        assert_eq!(classic.version_name, "26.2");
        assert_eq!(classic.data_version, 4903);
        assert_eq!(classic.spawn, IVec3::new(12, 72, -34));
        assert!(!classic.is_pre_flattening());

        let mut old_1_12 = classic.clone();
        old_1_12.data_version = 1343;
        assert!(old_1_12.is_pre_flattening());

        let mut old_1_8 = classic;
        old_1_8.data_version = 0;
        assert!(old_1_8.is_pre_flattening());

        let modern_bytes = build_level_dat_nbt(Some([-120, 95, 440]), None);
        let modern = LevelData::from_bytes(&modern_bytes).unwrap();
        assert_eq!(modern.spawn, IVec3::new(-120, 95, 440));
    }

    #[test]
    fn test_read_level_dat_gzip_and_uncompressed_files() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nbt = build_level_dat_nbt(Some([7, 80, -9]), None);
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(&nbt).unwrap();
        let gz_bytes = gz.finish().unwrap();

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("mtk_level_{}_{}", std::process::id(), unique));
        std::fs::create_dir_all(&dir).unwrap();

        let gz_path = dir.join("level_gz.dat");
        let raw_path = dir.join("level_raw.dat");
        std::fs::write(&gz_path, &gz_bytes).unwrap();
        std::fs::write(&raw_path, &nbt).unwrap();

        let from_gz = LevelData::read_from_file(&gz_path).unwrap();
        let from_raw = LevelData::read_from_file(&raw_path).unwrap();
        assert_eq!(from_gz.spawn, IVec3::new(7, 80, -9));
        assert_eq!(from_raw.spawn, IVec3::new(7, 80, -9));
        assert_eq!(from_gz, from_raw);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn push_double_list_tag(buf: &mut Vec<u8>, name: &str, values: &[f64]) {
        push_tag_header(buf, TAG_LIST, name);
        buf.push(TAG_DOUBLE);
        buf.extend_from_slice(&(values.len() as i32).to_be_bytes());
        for v in values {
            buf.extend_from_slice(&v.to_be_bytes());
        }
    }

    fn push_float_list_tag(buf: &mut Vec<u8>, name: &str, values: &[f32]) {
        push_tag_header(buf, TAG_LIST, name);
        buf.push(TAG_FLOAT);
        buf.extend_from_slice(&(values.len() as i32).to_be_bytes());
        for v in values {
            buf.extend_from_slice(&v.to_be_bytes());
        }
    }

    #[test]
    fn test_read_level_dat_and_playerdata_locations() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let mut buf = Vec::new();
        push_tag_header(&mut buf, TAG_COMPOUND, "");
        push_tag_header(&mut buf, TAG_COMPOUND, "Data");
        push_string_tag(&mut buf, "LevelName", "Player Test");
        push_int_tag(&mut buf, "DataVersion", 4903);
        push_tag_header(&mut buf, TAG_COMPOUND, "Player");
        push_double_list_tag(&mut buf, "Pos", &[123.5, 72.0, -456.25]);
        push_float_list_tag(&mut buf, "Rotation", &[45.0, -15.5]);
        push_string_tag(&mut buf, "Dimension", "minecraft:the_nether");
        buf.push(TAG_END); // Player
        buf.push(TAG_END); // Data
        buf.push(TAG_END); // root

        let level = LevelData::from_bytes(&buf).unwrap();
        let p = level.player.expect("Data.Player should be parsed");
        assert_eq!(p.position, [123.5, 72.0, -456.25]);
        assert_eq!(p.rotation, [45.0, -15.5]);
        assert_eq!(p.dimension, "the_nether");
        assert!(p.player_id.is_none());

        // Also test playerdata/<uuid>.dat with legacy numeric Dimension (-1 = nether, 1 = end)
        let mut pdat = Vec::new();
        push_tag_header(&mut pdat, TAG_COMPOUND, "");
        push_double_list_tag(&mut pdat, "Pos", &[10.0, 64.0, 20.0]);
        push_float_list_tag(&mut pdat, "Rotation", &[-90.0, 10.0]);
        push_int_tag(&mut pdat, "Dimension", 1);
        pdat.push(TAG_END);

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mtk_player_loc_{}_{}", std::process::id(), unique));
        std::fs::create_dir_all(dir.join("playerdata")).unwrap();
        std::fs::write(dir.join("level.dat"), &buf).unwrap();
        std::fs::write(dir.join("playerdata/0000-test-uuid.dat"), &pdat).unwrap();

        let locs = crate::SaveLoader::read_player_locations(&dir);
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[0].dimension, "the_nether");
        assert_eq!(locs[1].dimension, "the_end");
        assert_eq!(locs[1].player_id.as_deref(), Some("0000-test-uuid"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_read_mc_26_4_level_dat_hardcore_and_players_data_dir() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let mut buf = Vec::new();
        push_tag_header(&mut buf, TAG_COMPOUND, "");
        push_tag_header(&mut buf, TAG_COMPOUND, "Data");
        push_string_tag(&mut buf, "LevelName", "MC 26.4 World");
        push_int_tag(&mut buf, "DataVersion", 5136);
        push_tag_header(&mut buf, TAG_COMPOUND, "Version");
        push_string_tag(&mut buf, "Name", "26.4");
        buf.push(TAG_END);
        push_tag_header(&mut buf, TAG_COMPOUND, "difficulty_settings");
        push_tag_header(&mut buf, TAG_BYTE, "hardcore");
        buf.push(1);
        buf.push(TAG_END);
        push_tag_header(&mut buf, TAG_INT_ARRAY, "singleplayer_uuid");
        buf.extend_from_slice(&4i32.to_be_bytes());
        for v in [202437152i32, -505917561, -1957791020, -683730360] {
            buf.extend_from_slice(&v.to_be_bytes());
        }
        buf.push(TAG_END); // Data
        buf.push(TAG_END); // root

        let level = LevelData::from_bytes(&buf).unwrap();
        assert_eq!(level.version_name, "26.4");
        assert_eq!(level.data_version, 5136);
        assert!(level.hardcore);

        let mut pdat = Vec::new();
        push_tag_header(&mut pdat, TAG_COMPOUND, "");
        push_double_list_tag(&mut pdat, "Pos", &[31.5, 109.5, -68.5]);
        push_float_list_tag(&mut pdat, "Rotation", &[-89.25, 22.95]);
        push_string_tag(&mut pdat, "Dimension", "minecraft:overworld");
        pdat.push(TAG_END);

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mtk_264_player_{}_{}", std::process::id(), unique));
        std::fs::create_dir_all(dir.join("players/data")).unwrap();
        std::fs::write(dir.join("level.dat"), &buf).unwrap();
        std::fs::write(
            dir.join("players/data/0c10f220-e1d8-4f87-8b4e-7ad4d73f1a48.dat"),
            &pdat,
        )
        .unwrap();

        let locs = crate::SaveLoader::read_player_locations(&dir);
        assert_eq!(locs.len(), 1);
        assert_eq!(
            locs[0].player_id.as_deref(),
            Some("0c10f220-e1d8-4f87-8b4e-7ad4d73f1a48")
        );
        assert_eq!(locs[0].position, [31.5, 109.5, -68.5]);
        assert_eq!(locs[0].dimension, "overworld");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
