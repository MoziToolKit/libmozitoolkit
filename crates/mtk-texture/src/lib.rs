// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]
//! # mtk-texture
//!
//! Vanilla-style binary partitioning Stitcher, parallel image decoding,
//! PalettedPermutations baking, edge padding, and PBR-synced Atlas generator.

mod atlas;
mod banner;
mod error;
mod image;
mod stitcher;

pub use atlas::{
    dynamic_chunk_texture_id, dynamic_slot_pixel_rect, is_known_translucent_texture_key,
    parse_dynamic_chunk_texture_id, AtlasAddressMap, AtlasBuildWarning, AtlasBuilder,
    AtlasBuilderConfig, AtlasChunkMeta, AtlasSpriteLocation, AtlasTextureSlot, BakedAtlas,
    BakedAtlasChunk, DynamicAtlasChunk, DynamicAtlasManager, DynamicSlotInfo, IorEncoding,
    NormalConvention, PbrLayout, PbrMeta, PbrSourceFormat, RoughnessSpace, SpriteAlphaMode,
    SpriteKind, DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID, DEFAULT_MAX_STANDALONE_DIM,
    DYNAMIC_ATLAS_HEIGHT, DYNAMIC_ATLAS_WIDTH, DYNAMIC_CHUNK_START, FALLBACK_TEXTURE_KEY,
};
pub use banner::BannerBaker;
pub use error::TextureError;
pub use image::{
    batch_analyze_transparent_faces_f32, sample_alpha_f32, DecodedSprite, RgbaBuffer, SampleMode,
};
