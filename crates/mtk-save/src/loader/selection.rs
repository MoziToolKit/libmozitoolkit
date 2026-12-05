//! Headless parsing and normalization of `yefira_selection.json` and save root resolution.

use std::path::{Path, PathBuf};

pub const YEFIRA_SELECTION_FILENAME: &str = "yefira_selection.json";

/// Canonical 3D selection imported from Yefira mod storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YefiraSelection {
    pub pos1: [i32; 3],
    pub pos2: [i32; 3],
    pub min_coord: [i32; 3],
    pub max_coord: [i32; 3],
    pub dimension: String,
    pub raw_dimension: String,
    pub size: [i32; 3],
    pub volume: u64,
}

/// Normalizes a Minecraft dimension identifier to the canonical short name,
/// preserving custom namespaces.
pub fn normalize_dimension(raw_dim: Option<&str>) -> String {
    let Some(raw) = raw_dim else {
        return "overworld".to_string();
    };
    let dim = raw.trim().to_ascii_lowercase();
    if dim.is_empty() {
        return "overworld".to_string();
    }
    match dim.as_str() {
        "overworld" | "minecraft:overworld" => "overworld".to_string(),
        "nether" | "the_nether" | "minecraft:the_nether" => "the_nether".to_string(),
        "end" | "the_end" | "minecraft:the_end" => "the_end".to_string(),
        _ => dim,
    }
}

/// Resolves the root directory of a Minecraft save from a folder or file path.
///
/// Handles paths pointing to:
/// - The world root folder directly
/// - A file inside the world folder (e.g., `level.dat`, `yefira_selection.json`)
/// - Standard world subfolders (e.g., `region/`, `entities/`, `poi/`)
pub fn resolve_world_directory(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let dir = if resolved.is_file() {
        resolved.parent()?.to_path_buf()
    } else {
        resolved
    };

    if !dir.exists() {
        return None;
    }

    if dir.join(YEFIRA_SELECTION_FILENAME).exists() || dir.join("level.dat").exists() {
        return Some(dir);
    }

    if let Some(parent) = dir.parent() {
        if parent != dir
            && (parent.join(YEFIRA_SELECTION_FILENAME).exists()
                || parent.join("level.dat").exists())
        {
            return Some(parent.to_path_buf());
        }
    }

    Some(dir)
}

/// Loads and normalizes Yefira selection data from the given save folder or path.
pub fn load_yefira_selection(path: &Path) -> Option<YefiraSelection> {
    let world_dir = resolve_world_directory(path)?;
    let selection_file = world_dir.join(YEFIRA_SELECTION_FILENAME);
    if !selection_file.is_file() {
        return None;
    }

    let text = std::fs::read_to_string(&selection_file).ok()?;
    let data: serde_json::Value = serde_json::from_str(&text).ok()?;
    let obj = data.as_object()?;

    let parse_vec3 = |key: &str| -> Option<[i32; 3]> {
        let v = obj.get(key)?.as_object()?;
        let x = v.get("x")?.as_i64()? as i32;
        let y = v.get("y")?.as_i64()? as i32;
        let z = v.get("z")?.as_i64()? as i32;
        Some([x, y, z])
    };

    let pos1 = parse_vec3("pos1")?;
    let pos2 = parse_vec3("pos2")?;

    let min_coord = [
        pos1[0].min(pos2[0]),
        pos1[1].min(pos2[1]),
        pos1[2].min(pos2[2]),
    ];
    let max_coord = [
        pos1[0].max(pos2[0]),
        pos1[1].max(pos2[1]),
        pos1[2].max(pos2[2]),
    ];

    let raw_dimension = obj
        .get("dimension")
        .and_then(|v| match v {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Null => None,
            other => Some(other.to_string()),
        })
        .unwrap_or_else(|| "minecraft:overworld".to_string());
    let dimension = normalize_dimension(Some(&raw_dimension));

    let dx = max_coord[0] - min_coord[0] + 1;
    let dy = max_coord[1] - min_coord[1] + 1;
    let dz = max_coord[2] - min_coord[2] + 1;
    let volume = (dx.max(0) as u64)
        .saturating_mul(dy.max(0) as u64)
        .saturating_mul(dz.max(0) as u64);

    Some(YefiraSelection {
        pos1,
        pos2,
        min_coord,
        max_coord,
        dimension,
        raw_dimension,
        size: [dx, dy, dz],
        volume,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_dimension() {
        assert_eq!(normalize_dimension(None), "overworld");
        assert_eq!(normalize_dimension(Some("")), "overworld");
        assert_eq!(
            normalize_dimension(Some("minecraft:overworld")),
            "overworld"
        );
        assert_eq!(normalize_dimension(Some("nether")), "the_nether");
        assert_eq!(normalize_dimension(Some("minecraft:the_end")), "the_end");
        assert_eq!(
            normalize_dimension(Some("twilightforest:twilight_forest")),
            "twilightforest:twilight_forest"
        );
    }
}
