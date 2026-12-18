//! Host-supplied external JSON translation catalog for `mtk-selector`.
//!
//! `mtk-selector` never detects the OS locale on its own. Instead, the host (e.g. Blender /
//! `MoziToolKit`) selects the appropriate language pack based on its own UI language and passes
//! its file path via `SessionConfig::translation_file` (or `--translation-file`).
//!
//! Any missing file, unreadable JSON, or absent key gracefully falls back to the built-in English
//! default string so the UI never panics or renders empty labels.

use std::collections::HashMap;
use std::path::Path;

/// Flat key-to-string translation table loaded from an external UTF-8 JSON object.
#[derive(Debug, Clone, Default)]
pub struct Translations {
    entries: HashMap<String, String>,
}

impl Translations {
    /// Loads a flat `{ "key": "translated text" }` JSON file from disk.
    /// Returns an empty catalog (built-in English defaults) on any I/O or JSON error.
    pub fn load_file(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_json_str(&raw)
    }

    /// Parses a flat `{ "key": "translated text" }` JSON string.
    /// Non-string entries (e.g. `_meta` blocks) are safely ignored.
    pub fn from_json_str(raw: &str) -> Self {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(raw)
        else {
            return Self::default();
        };
        let mut entries = HashMap::with_capacity(map.len());
        for (k, v) in map {
            if let serde_json::Value::String(s) = v {
                if !s.is_empty() {
                    entries.insert(k, s);
                }
            }
        }
        Self { entries }
    }

    /// Looks up `key`, falling back to the built-in English `default` string.
    #[inline]
    pub fn get<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(default)
    }

    /// Looks up `key` (or `default`) and replaces `{placeholder}` tokens with `args`.
    pub fn format(&self, key: &str, default: &str, args: &[(&str, &str)]) -> String {
        let mut out = self.get(key, default).to_owned();
        for &(name, value) in args {
            let token = format!("{{{name}}}");
            if out.contains(&token) {
                out = out.replace(&token, value);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_flat_json_and_falls_back_on_missing_keys() {
        let raw = r#"{
            "_meta": {"language": "zh_HANS"},
            "top.spawn": "出生点",
            "status.unknown_badge": "⚠ 存在 {count} 种未知方块",
            "empty.ignored": ""
        }"#;
        let tr = Translations::from_json_str(raw);
        assert_eq!(tr.get("top.spawn", "Spawn"), "出生点");
        assert_eq!(tr.get("missing.key", "Fallback"), "Fallback");
        assert_eq!(tr.get("empty.ignored", "KeepDefault"), "KeepDefault");
        assert_eq!(
            tr.format(
                "status.unknown_badge",
                "⚠ {count} unknown",
                &[("count", "12")]
            ),
            "⚠ 存在 12 种未知方块"
        );
    }

    #[test]
    fn invalid_or_missing_file_falls_back_cleanly_to_english() {
        let tr = Translations::from_json_str("{ invalid json");
        assert_eq!(tr.get("top.spawn", "Spawn"), "Spawn");
        let missing = Translations::load_file(Path::new("/nonexistent/path/lang.json"));
        assert_eq!(missing.get("top.spawn", "Spawn"), "Spawn");
    }
}
