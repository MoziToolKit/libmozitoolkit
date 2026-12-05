//! # Meshing Shading, Material, CTM, and Biome Resolver
//!
//! Encapsulates material resolution, CTM solver querying, Atlas UV lookup,
//! and Biome color sampling for voxel meshing, decoupling material logic
//! from voxel traversal.

use std::collections::HashMap;

use mtk_texture::{AtlasAddressMap, AtlasSpriteLocation};

mod biome_tint;
pub(crate) mod palette;
pub(crate) mod resolver;
pub(crate) mod types;

pub use biome_tint::sample_column_tint_color;
pub(crate) use biome_tint::{compute_face_tint, sample_quad_corner_biome_tints};
pub(crate) use palette::resolve_palette_meshing_data_for_state;
pub(crate) use resolver::{
    resolve_model_face_overlays, resolve_model_face_shading, resolve_unit_cube_face_overlays,
    resolve_unit_cube_face_shading,
};
pub use types::ModelSource;
pub(crate) use types::{
    CompactSubQuad, PaletteMeshingData, PreResolvedModelFace, PreResolvedObjFace,
    ResolvedFaceOutput, ResolvedFaceShading,
};

/// Extracts animation metrics: `anim_timing = [total_frames, frametime, interpolate]`,
/// and `anim_frame_size = [frame_width, frame_height, 0.0]`.
///
/// Delegates to the shared `mtk-material` policy so voxel meshing and external-mesh
/// material replacement cannot drift apart.
#[inline]
pub(crate) fn extract_anim_metrics(loc: Option<&AtlasSpriteLocation>) -> ([f32; 3], [f32; 3]) {
    mtk_material::extract_animation_metrics(loc)
}

/// Probes the AtlasAddressMap animated sprite cache for a given texture string.
/// Returns the target `AtlasSpriteLocation` if and only if the sprite exists in `anim_sprites`.
#[inline]
pub(crate) fn lookup_animated_from_cache<'a>(
    texture: &str,
    custom_aliases: Option<&HashMap<String, Vec<String>>>,
    atlas: &'a AtlasAddressMap,
) -> Option<&'a AtlasSpriteLocation> {
    if atlas.anim_sprites.is_empty() || texture.is_empty() {
        return None;
    }
    if let Some(sp) = atlas.lookup_animated_str(texture) {
        return Some(sp);
    }
    if custom_aliases.is_some() {
        mtk_material::resolve_animated_sprite(texture, custom_aliases, atlas)
            .map(|(_, sprite)| sprite)
    } else {
        None
    }
}
