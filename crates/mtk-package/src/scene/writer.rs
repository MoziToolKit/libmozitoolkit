//! Writer for `.mtkscene` scene interchange packages.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::container::{ChunkWriteOptions, MtkPackageFileWriter, PackageProfile};
use mtk_model::BakedModelDatabase;
use mtk_texture::AtlasAddressMap;
use mtk_voxel_storage::SparseVoxelPayload;

use crate::error::PackageError;
use crate::schema::PackageManifest;

/// Request parameters for writing an `.mtkscene` scene interchange package.
#[derive(Debug, Clone)]
pub(crate) struct SceneWriteRequest<'a> {
    pub(crate) metadata: &'a PackageManifest,
    pub(crate) voxels: &'a SparseVoxelPayload,
    pub(crate) models: Option<&'a BakedModelDatabase>,
    pub(crate) atlas_mapping: Option<&'a AtlasAddressMap>,
    pub(crate) atlas_textures: &'a [(String, Vec<u8>)],
    pub(crate) colormaps: Option<&'a [(String, Vec<u8>)]>,
    pub(crate) biome_resolver_json: Option<&'a str>,
    pub(crate) ctm_rules: Option<&'a [mtk_ctm::CtmRule]>,
    pub(crate) dynamic_entity_slots: Option<&'a HashMap<String, (u16, u16)>>,
    pub(crate) painting_variants: Option<&'a BTreeMap<String, serde_json::Value>>,
}

impl<'a> SceneWriteRequest<'a> {
    /// Creates a minimal `SceneWriteRequest` with required fields.
    pub(crate) fn new(
        metadata: &'a PackageManifest,
        voxels: &'a SparseVoxelPayload,
        atlas_textures: &'a [(String, Vec<u8>)],
    ) -> Self {
        Self {
            metadata,
            voxels,
            models: None,
            atlas_mapping: None,
            atlas_textures,
            colormaps: None,
            biome_resolver_json: None,
            ctm_rules: None,
            dynamic_entity_slots: None,
            painting_variants: None,
        }
    }
}

/// High-level function to write an `.mtkscene` package file to disk.
pub(crate) fn write_scene_package(
    path: impl AsRef<Path>,
    req: SceneWriteRequest<'_>,
) -> Result<(), PackageError> {
    let fp = [0u8; 16];

    let mut writer = MtkPackageFileWriter::create(path, PackageProfile::SceneInterchange, fp)?;

    // 1. Scene Metadata
    writer.add_json_chunk(
        *b"META",
        "manifest",
        req.metadata,
        &ChunkWriteOptions::zstd_fast(),
    )?;

    // 2. Sparse Voxels
    let voxl_bytes = postcard::to_allocvec(req.voxels)?;
    writer.add_chunk(
        *b"VOXL",
        "voxels/sparse",
        &voxl_bytes,
        &ChunkWriteOptions::zstd_fast(),
    )?;

    // 2.1 Visual Entities (optional)
    // 3. Models (optional)
    if let Some(db) = req.models {
        writer.write_chunk_with(
            *b"MODL",
            "models/database",
            &ChunkWriteOptions::raw(),
            |sink| db.write_binary_to(sink).map_err(PackageError::Model),
        )?;
    }

    // 4. Atlas mapping (optional)
    if let Some(map) = req.atlas_mapping {
        let map_json = map.to_json()?;
        writer.add_str_chunk(
            *b"ATLS",
            "atlas/mapping",
            &map_json,
            &ChunkWriteOptions::zstd_fast(),
        )?;
    }

    // 5. Atlas textures (optional)
    for (name, bytes) in req.atlas_textures {
        let chunk_id = if name.starts_with("atlas/textures/") {
            name.clone()
        } else {
            format!("atlas/textures/{}", name)
        };
        writer.add_chunk(*b"ATLS", chunk_id, bytes, &ChunkWriteOptions::raw())?;
    }

    // 6. Colormaps (optional)
    if let Some(cms) = req.colormaps {
        for (name, bytes) in cms {
            let chunk_id = format!("biome/colormap/{name}");
            writer.add_chunk(*b"BIOM", chunk_id, bytes, &ChunkWriteOptions::zstd_fast())?;
        }
    }

    // 7. Biome Resolver (optional)
    if let Some(json) = req.biome_resolver_json {
        writer.add_str_chunk(
            *b"BIOM",
            "biome/mapping",
            json,
            &ChunkWriteOptions::zstd_fast(),
        )?;
    }

    // 8. CTM Rules (optional)
    if let Some(rules) = req.ctm_rules {
        if !rules.is_empty() {
            let json = serde_json::to_string(rules).map_err(PackageError::Json)?;
            writer.add_str_chunk(
                *b"CTMR",
                "ctm/rules",
                &json,
                &ChunkWriteOptions::zstd_fast(),
            )?;
        }
    }

    // 9. Dynamic Entity Slots (optional)
    if let Some(slots) = req.dynamic_entity_slots {
        // BTreeMap, not HashMap: the JSON object's key order would otherwise be randomized per
        // map instance, so two exports of the same scene would differ byte-for-byte.
        let active_slots: std::collections::BTreeMap<String, (u16, u16)> =
            if let Some(map) = req.atlas_mapping {
                slots
                    .iter()
                    .filter(|(k, _)| map.resolve_texture_key(k).is_some())
                    .map(|(k, v)| (k.clone(), *v))
                    .collect()
            } else {
                slots.iter().map(|(k, v)| (k.clone(), *v)).collect()
            };
        if !active_slots.is_empty() {
            writer.add_json_chunk(
                *b"ENTT",
                "entity/slots",
                &active_slots,
                &ChunkWriteOptions::zstd_fast(),
            )?;
        }
    }

    // 10. Tree-Shaken Painting Variants (optional)
    if let Some(variants) = req.painting_variants {
        if !variants.is_empty() {
            writer.add_json_chunk(
                *b"ENTT",
                crate::schema::chunks::PAINTING_VARIANTS,
                variants,
                &ChunkWriteOptions::zstd_fast(),
            )?;
        }
    }

    writer.finish()?;
    Ok(())
}
