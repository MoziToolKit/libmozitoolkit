//! # PBR Decoding and Packing
//!
//! Source-format decoders (LabPBR 1.3, future Bedrock MER / glTF metallic-roughness)
//! produce the canonical `MtkSurface` channels (`DecodedPbr`). Target packers
//! (Blender, OpenPBR, UsdPreviewSurface, Bedrock) consume those channels.
//!
//! The pure decoder lives here rather than in `mtk-texture` because `mtk-material`
//! already depends on `mtk-texture`; the reverse dependency would form a cycle.

mod bake;
mod labpbr;
pub(crate) mod preset;

use mtk_texture::RgbaBuffer;

pub use bake::{decode_baked_atlas, decode_baked_atlas_chunks};

/// Decoded canonical channel buffers for one atlas chunk (or one standalone sprite).
///
/// Missing source companions produce missing output layers:
/// - no normal and no specular -> all `None`
/// - normal only -> `normal_gl` + `orm` (AO/height/default roughness)
/// - specular only -> `orm` + `aux`
/// - both -> all three
#[derive(Debug, Clone)]
pub(crate) struct DecodedPbr {
    /// RGB = OpenGL tangent normal, A = height.
    pub normal_gl: Option<RgbaBuffer>,
    /// R = AO, G = roughness, B = metallic, A = emission mask.
    pub orm: Option<RgbaBuffer>,
    /// R = encoded specular IOR, G = porosity, B = SSS weight, A = transmission mask (v1 = 0).
    pub aux: Option<RgbaBuffer>,
}
