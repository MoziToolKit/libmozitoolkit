use super::*;
use crate::pack::source::PackContentEntry;

struct MemoryPack {
    name: String,
    files: BTreeMap<String, Vec<u8>>,
}

impl ResourcePack for MemoryPack {
    fn name(&self) -> &str {
        &self.name
    }
    fn open(&self, asset_path: &str) -> Result<Option<Vec<u8>>, ResourceError> {
        Ok(self.files.get(asset_path).cloned())
    }
    fn list_files(&self, prefix: &str) -> Vec<String> {
        self.files
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect()
    }
    fn content_entries(&self) -> Vec<PackContentEntry> {
        Vec::new()
    }
}

#[test]
fn test_per_pack_vanilla_rename_alias_override() {
    let mut legacy_pack = MemoryPack {
        name: "legacy_1_20".into(),
        files: BTreeMap::new(),
    };
    legacy_pack.files.insert(
        "assets/minecraft/blockstates/grass.json".into(),
        b"legacy_grass_bs".to_vec(),
    );
    legacy_pack.files.insert(
        "assets/minecraft/textures/block/chain.png".into(),
        b"legacy_chain_png".to_vec(),
    );

    let mut modern_vanilla = MemoryPack {
        name: "vanilla_26".into(),
        files: BTreeMap::new(),
    };
    modern_vanilla.files.insert(
        "assets/minecraft/blockstates/short_grass.json".into(),
        b"vanilla_short_grass_bs".to_vec(),
    );
    modern_vanilla.files.insert(
        "assets/minecraft/models/block/short_grass.json".into(),
        b"vanilla_short_grass_model".to_vec(),
    );
    modern_vanilla.files.insert(
        "assets/minecraft/textures/block/iron_chain.png".into(),
        b"vanilla_iron_chain_png".to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(legacy_pack));
    stack.append_pack(Box::new(modern_vanilla));

    // High-priority 1.20 pack's `grass.json` overrides vanilla `short_grass.json`
    assert_eq!(
        stack
            .open_asset_raw("assets/minecraft/blockstates/short_grass.json")
            .unwrap()
            .as_deref(),
        Some(b"legacy_grass_bs".as_slice())
    );
    // High-priority 1.20 pack's `chain.png` overrides vanilla `iron_chain.png`
    assert_eq!(
        stack
            .open_asset_raw("assets/minecraft/textures/block/iron_chain.png")
            .unwrap()
            .as_deref(),
        Some(b"legacy_chain_png".as_slice())
    );
    // Missing `models/block/grass.json` falls back to vanilla `models/block/short_grass.json`
    assert_eq!(
        stack
            .open_asset_raw("assets/minecraft/models/block/grass.json")
            .unwrap()
            .as_deref(),
        Some(b"vanilla_short_grass_model".as_slice())
    );
    assert_eq!(
        stack
            .find_asset_pack_name("assets/minecraft/textures/block/iron_chain.png")
            .as_deref(),
        Some("legacy_1_20")
    );
}
