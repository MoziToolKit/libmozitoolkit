use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::ModelError;

/// Parsed Minecraft BlockState representation.
/// Separates namespace, block identifier, and sorted key-value properties.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlockState {
    /// Namespace (defaults to "minecraft" if omitted).
    pub namespace: String,
    /// Block identifier name (e.g. "observer", "stone", "oak_stairs").
    pub name: String,
    /// Sorted properties map (e.g. {"facing": "north", "powered": "false"}).
    pub properties: BTreeMap<String, String>,
}

impl BlockState {
    /// Parses a BlockState string into a structured `BlockState`.
    ///
    /// # Examples
    /// - `"stone"` -> `minecraft:stone`
    /// - `"minecraft:observer[facing=north,powered=false]"`
    pub fn parse(s: &str) -> Result<Self, ModelError> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(ModelError::InvalidBlockStateSyntax(
                "Empty string".to_string(),
            ));
        }

        let (base_part, prop_part) = if let Some(open_bracket) = trimmed.find('[') {
            if !trimmed.ends_with(']') {
                return Err(ModelError::InvalidBlockStateSyntax(format!(
                    "Missing closing bracket in '{}'",
                    trimmed
                )));
            }
            let base = &trimmed[..open_bracket];
            let props = &trimmed[open_bracket + 1..trimmed.len() - 1];
            (base, Some(props))
        } else {
            (trimmed, None)
        };

        // Parse namespace and name
        let base_part = base_part.trim();
        let (namespace, name) = if let Some(colon) = base_part.find(':') {
            let ns = base_part[..colon].trim();
            let n = base_part[colon + 1..].trim();
            if ns.is_empty() || n.is_empty() {
                return Err(ModelError::InvalidBlockStateSyntax(format!(
                    "Empty namespace or block name in '{}'",
                    trimmed
                )));
            }
            (ns.to_string(), n.to_string())
        } else {
            if base_part.is_empty() {
                return Err(ModelError::InvalidBlockStateSyntax(format!(
                    "Empty block name in '{}'",
                    trimmed
                )));
            }
            ("minecraft".to_string(), base_part.to_string())
        };

        let mut properties = BTreeMap::new();
        if let Some(props_str) = prop_part {
            let props_trimmed = props_str.trim();
            if !props_trimmed.is_empty() {
                for item in props_trimmed.split(',') {
                    let pair = item.trim();
                    if pair.is_empty() {
                        continue;
                    }
                    if let Some(eq_idx) = pair.find('=') {
                        let k = pair[..eq_idx].trim().to_ascii_lowercase();
                        let v = pair[eq_idx + 1..].trim().to_ascii_lowercase();
                        if k.is_empty() {
                            return Err(ModelError::InvalidBlockStateSyntax(format!(
                                "Empty property key in '{}' of '{}'",
                                pair, trimmed
                            )));
                        }
                        properties.insert(k, v);
                    } else {
                        return Err(ModelError::InvalidBlockStateSyntax(format!(
                            "Invalid property item '{}' in '{}'",
                            pair, trimmed
                        )));
                    }
                }
            }
        }

        Ok(Self {
            namespace,
            name,
            properties,
        })
    }

    /// Full qualified identifier `namespace:name` without properties.
    #[inline]
    pub fn block_id(&self) -> String {
        format!("{}:{}", self.namespace, self.name)
    }

    /// Returns canonical representation where properties are deterministically sorted.
    pub fn to_canonical_string(&self) -> String {
        if self.properties.is_empty() {
            format!("{}:{}", self.namespace, self.name)
        } else {
            let props_str: Vec<String> = self
                .properties
                .iter()
                .map(|(k, v)| format!("{}={}", k, v))
                .collect();
            format!("{}:{}[{}]", self.namespace, self.name, props_str.join(","))
        }
    }

    /// Checks if a subset of required properties matches this blockstate.
    pub fn matches_properties<'a, I>(&self, required_props: I) -> bool
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        for (k, v) in required_props {
            match self.properties.get(k) {
                Some(curr_v) if curr_v == v => continue,
                _ => return false,
            }
        }
        true
    }
}

impl FromStr for BlockState {
    type Err = ModelError;

    #[inline]
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for BlockState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_canonical_string())
    }
}

/// Canonicalises a blockstate identifier into the server-authoritative representation:
/// - Leading/trailing whitespace is trimmed.
/// - Void air, cave air, structure void, empty string -> "minecraft:air"
/// - All other blocks preserve their authentic state identifier and properties.
#[inline]
pub fn normalize_canonical_blockstate(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "minecraft:air";
    }
    let base = trimmed
        .find('[')
        .map_or(trimmed, |property_start| &trimmed[..property_start]);
    match base {
        "minecraft:air"
        | "air"
        | "minecraft:cave_air"
        | "cave_air"
        | "minecraft:void_air"
        | "void_air"
        | "minecraft:structure_void"
        | "structure_void" => "minecraft:air",
        _ => trimmed,
    }
}
