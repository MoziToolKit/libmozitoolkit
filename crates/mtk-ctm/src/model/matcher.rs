use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::DEFAULT_NAMESPACE;
use mtk_resource::ResourceLocation;

use super::predicate::CtmConnectPredicate;

/// Connection logic determining which neighboring blocks connect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ConnectLogic {
    SameBlock,
    SameTile,
    SameState,
    BlockNames(Vec<String>),
    Textures(Vec<ResourceLocation>),
    Predicate(CtmConnectPredicate),
}

/// A block pattern match with optional BlockState property constraints (e.g. `grass_block:snowy=false`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockMatch {
    pub block: String,
    pub properties: HashMap<String, Vec<String>>,
}

impl BlockMatch {
    /// Parse a block match token, preserving context namespace if not explicitly prefixed.
    pub fn parse(token: &str) -> Self {
        Self::parse_with_namespace(token, DEFAULT_NAMESPACE)
    }

    /// Parse a block match token with explicit fallback context namespace.
    pub fn parse_with_namespace(token: &str, default_ns: &str) -> Self {
        let parts: Vec<&str> = token.split(':').collect();
        let mut block_ns = default_ns;
        let mut block_name = parts[0];
        let mut prop_start = 1;

        if parts.len() > 1 && !parts[1].contains('=') {
            block_ns = parts[0];
            block_name = parts[1];
            prop_start = 2;
        }

        let canonical_name = format!("{}:{}", block_ns, block_name);
        let mut properties = HashMap::new();

        for &prop_token in &parts[prop_start..] {
            if let Some((k, v)) = prop_token.split_once('=') {
                let values: Vec<String> = v.split(',').map(|s| s.trim().to_string()).collect();
                properties.insert(k.trim().to_string(), values);
            }
        }

        Self {
            block: canonical_name,
            properties,
        }
    }

    /// Tests if a block state string (e.g. `minecraft:grass_block[snowy=false]`) satisfies this match condition.
    pub fn matches(&self, state: &str) -> bool {
        let block_name = extract_block_name(state);
        let name_matches = if block_name.contains(':') {
            self.block == block_name
        } else {
            self.block
                .strip_prefix(DEFAULT_NAMESPACE)
                .and_then(|rest| rest.strip_prefix(':'))
                == Some(block_name)
        };
        if !name_matches {
            return false;
        }
        if self.properties.is_empty() {
            return true;
        }
        let Some(prop_start) = state.find('[') else {
            return false;
        };
        let prop_str = state[prop_start + 1..]
            .strip_suffix(']')
            .unwrap_or(&state[prop_start + 1..]);
        let mut matched_keys = 0usize;
        for part in prop_str.split(',') {
            if let Some((k, v)) = part.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                if let Some(allowed_vals) = self.properties.get(k) {
                    if !allowed_vals.iter().any(|val| val == v) {
                        return false;
                    }
                    matched_keys += 1;
                }
            }
        }
        matched_keys == self.properties.len()
    }
}

/// Helper to extract the block identifier before any property brackets `[...]`.
#[inline]
pub fn extract_block_name(state: &str) -> &str {
    if let Some(idx) = state.find('[') {
        &state[..idx]
    } else {
        state
    }
}
