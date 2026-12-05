//! # Meshing Shading, Material, CTM, and Biome Resolver
//!
//! Encapsulates material resolution, CTM solver querying, Atlas UV lookup,
//! and Biome color sampling for voxel meshing, decoupling material logic
//! from voxel traversal.

pub(crate) mod anim;
mod biome_tint;
pub(crate) mod palette;
pub(crate) mod resolver;
pub(crate) mod types;

pub(crate) use anim::{extract_anim_metrics, lookup_animated_from_cache};
pub use biome_tint::sample_column_tint_color;
pub(crate) use biome_tint::sample_quad_corner_biome_tints;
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
