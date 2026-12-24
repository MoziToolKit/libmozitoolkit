// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]

//! # mtk-material
//!
//! Host-agnostic biome tinting, canonical PBR atlas decoding, and internal
//! Minecraft texture identifier resolution for `libmtk`.

mod biome;
mod error;
mod pbr;
mod resolver;

pub use pbr::{decode_baked_atlas, decode_baked_atlas_chunks};

pub use biome::{
    compute_face_tint, compute_mesh_biome_attributes_paletted_flat, get_biome_palette,
    get_colormap_uv, get_default_colormaps, get_swamp_grass_color, get_unit_cube_tint_indices,
    hex_to_linear_rgba, reapply_uniform_biome_tint_flat, resolve_biome_color_set_with_colormaps,
    BiomeColorSet, BiomePalette, BiomeResolver, CustomBiomeSettings, GrassColorModifier,
    VanillaColormaps, CANONICAL_BIOMES, TINT_TYPE_DRY_FOLIAGE, TINT_TYPE_FOLIAGE, TINT_TYPE_GRASS,
    TINT_TYPE_HARDCODED, TINT_TYPE_NONE, TINT_TYPE_WATER,
};
pub use error::MaterialError;
pub use resolver::{extract_animation_metrics, resolve_animated_sprite, MaterialResolver};
