use std::collections::HashMap;

use crate::error::ResourceError;
use crate::identifier::ResourceFilterSection;
use crate::pack::mcmeta::{PackMetaFile, VanillaVersionInfo};

use super::{PackContentEntry, ResourcePack};

/// An in-memory resource pack, ideal for unit tests and synthetic assets.
#[derive(Default, Clone)]
pub struct MemoryPack {
    name: String,
    files: HashMap<String, Vec<u8>>,
    pack_meta: Option<PackMetaFile>,
    vanilla_version: Option<VanillaVersionInfo>,
}

impl MemoryPack {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            files: HashMap::new(),
            pack_meta: None,
            vanilla_version: None,
        }
    }

    pub fn insert(&mut self, path: impl Into<String>, data: impl Into<Vec<u8>>) {
        let clean = path.into().replace('\\', "/");
        let bytes = data.into();
        if clean == "pack.mcmeta" {
            self.pack_meta = PackMetaFile::parse_json(&bytes);
        } else if clean == "version.json" {
            self.vanilla_version = VanillaVersionInfo::parse_json(&bytes);
        }
        self.files.insert(clean, bytes);
    }
}

impl ResourcePack for MemoryPack {
    fn name(&self) -> &str {
        &self.name
    }

    fn filter(&self) -> Option<&ResourceFilterSection> {
        self.pack_meta.as_ref().and_then(|m| m.filter.as_ref())
    }

    fn pack_meta(&self) -> Option<&PackMetaFile> {
        self.pack_meta.as_ref()
    }

    fn vanilla_version(&self) -> Option<&VanillaVersionInfo> {
        self.vanilla_version.as_ref()
    }

    fn content_entries(&self) -> Vec<PackContentEntry> {
        let mut out: Vec<PackContentEntry> = self
            .files
            .iter()
            .map(|(path, bytes)| PackContentEntry {
                path: path.clone(),
                size: bytes.len() as u64,
                modified_secs: 0,
            })
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    fn open(&self, relative_path: &str) -> Result<Option<Vec<u8>>, ResourceError> {
        let clean = relative_path.replace('\\', "/");
        Ok(self.files.get(&clean).cloned())
    }

    fn list_files(&self, prefix: &str) -> Vec<String> {
        let norm_prefix = prefix.replace('\\', "/");
        self.files
            .keys()
            .filter(|k| k.starts_with(&norm_prefix))
            .cloned()
            .collect()
    }
}
