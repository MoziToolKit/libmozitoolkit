use crate::stitcher::smallest_encompassing_power_of_two;
use crate::{AtlasAddressMap, RgbaBuffer};

/// Default hardware-safe ceiling for single-sprite standalone atlas chunks.
///
/// Matches WebGPU/wgpu `Limits::default().max_texture_dimension_2d` (8192) so standalone HD
/// textures (e.g. 4287×1651 or 4096×4096) render losslessly without power-of-two bloat while
/// ultra-extreme textures (e.g. 16384²) are proportionally downscaled instead of aborting builds
/// or failing GPU texture creation.
pub const DEFAULT_MAX_STANDALONE_DIM: u32 = 8192;

/// Aligns a dimension up to a multiple of `1 << mip_level`.
#[inline]
pub(crate) fn align_to_mip(dim: u32, mip_level: u32) -> u32 {
    let align = 1u32.checked_shl(mip_level).unwrap_or(u32::MAX);
    if align > 1 && !dim.is_multiple_of(align) {
        dim.saturating_div(align)
            .saturating_add(1)
            .saturating_mul(align)
    } else {
        dim
    }
}

/// Checks whether an animated strip `(frame_width x frame_height * frame_count)` fits in a packed
/// animated atlas chunk under `config`.
///
/// Returns `Ok(())` when it fits, or `Err((aligned_w, aligned_h))` when it exceeds `config` limits.
pub(crate) fn check_anim_strip_fits(
    frame_width: u32,
    strip_height: u32,
    config: &AtlasBuilderConfig,
) -> Result<(), (u32, u32)> {
    let strip_w = frame_width.saturating_add(config.padding * 2);
    let strip_h = strip_height.saturating_add(config.padding * 2);
    let aligned_w = align_to_mip(strip_w, config.mip_level);
    let aligned_h = align_to_mip(strip_h, config.mip_level);
    let pow2_w = smallest_encompassing_power_of_two(aligned_w);
    let pow2_h = smallest_encompassing_power_of_two(aligned_h);
    if aligned_w > config.max_width
        || aligned_h > config.max_height
        || pow2_w > config.max_width
        || pow2_h > config.max_height
    {
        Err((aligned_w, aligned_h))
    } else {
        Ok(())
    }
}

/// Configuration parameters for atlas generation.
#[derive(Debug, Clone)]
pub struct AtlasBuilderConfig {
    pub max_width: u32,
    pub max_height: u32,
    pub mip_level: u32,
    pub padding: u32,
}

impl AtlasBuilderConfig {
    /// Padding (in texels) a sprite needs so its edge texels cannot be sampled from a neighbour.
    ///
    /// One texel per mip level is the minimum for trilinear sampling, and two texels is the floor
    /// for plain bilinear filtering: at mip level 0 a bilinear tap on the sprite's UV boundary
    /// reaches half a texel outside the rect, which lands on the adjacent sprite when there is no
    /// padding.
    pub fn padding_for_mip(mip_level: u32) -> u32 {
        // Saturate instead of clamping: an absurd mip level must not silently under-pad.
        1u32.checked_shl(mip_level).unwrap_or(u32::MAX).max(2)
    }

    /// The configuration production bakes with (prebake cache and scene exporter).
    ///
    /// Single entry point on purpose: the two call sites used to hardcode `padding: 0`, so every
    /// sprite's UV rect touched its neighbour's texels and HD packs bled at block edges. Measured
    /// cost on vanilla + SPBR (5734 sprites, 4096² sheets): same 17 chunks, 37.7 → 43.8 MiB.
    pub fn production(max_width: u32, max_height: u32, mip_level: u32) -> Self {
        Self {
            max_width,
            max_height,
            mip_level,
            padding: Self::padding_for_mip(mip_level),
        }
    }

    /// Maximum dimension permitted for a dedicated single-sprite standalone chunk.
    #[inline]
    pub fn max_standalone_dim(&self) -> u32 {
        self.max_width
            .max(self.max_height)
            .max(DEFAULT_MAX_STANDALONE_DIM)
    }
}

impl Default for AtlasBuilderConfig {
    /// Same as [`Self::production`]: leaving `padding: 0` reachable through `default()` made the
    /// bleeding fix opt-in, which is how it was missed for so long.
    fn default() -> Self {
        Self::production(4096, 4096, 0)
    }
}

/// A complete baked atlas sheet (chunk) with all active PBR buffers.
#[derive(Debug, Clone)]
pub struct BakedAtlasChunk {
    pub chunk_id: u16,
    pub category: String,
    pub is_animated: bool,
    pub category_chunk_index: usize,
    pub width: u32,
    pub height: u32,
    pub albedo: RgbaBuffer,
    /// Raw LabPBR `_n` companion (legacy in-memory access; not written to new caches).
    pub normal: Option<RgbaBuffer>,
    /// Raw LabPBR `_s` companion (legacy in-memory access; not written to new caches).
    pub specular: Option<RgbaBuffer>,
    pub overlay: Option<RgbaBuffer>,
    /// Decoded OpenGL normal RGB + height A (`MtkPackedV1`).
    pub normal_gl: Option<RgbaBuffer>,
    /// Decoded AO / roughness / metallic / emission mask (`MtkPackedV1`).
    pub orm: Option<RgbaBuffer>,
    /// Decoded IOR / porosity / SSS / transmission mask (`MtkPackedV1`).
    pub aux: Option<RgbaBuffer>,
}

impl BakedAtlasChunk {
    /// Canonical file stem for this atlas sheet, e.g. `"blocks_chunk_001"` or `"blocks_anim_chunk_001"`.
    pub fn file_stem(&self) -> String {
        if self.is_animated {
            format!(
                "{}_anim_chunk_{:03}",
                self.category, self.category_chunk_index
            )
        } else {
            format!("{}_chunk_{:03}", self.category, self.category_chunk_index)
        }
    }
}

/// Non-fatal diagnostic warning emitted during atlas decoding or baking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtlasBuildWarning {
    /// An animated sprite's full strip exceeded the atlas size limit and fell back to static Frame 0.
    SkippedAnimation {
        sprite_id: mtk_resource::ResourceLocation,
        category: String,
        strip_width: u32,
        strip_height: u32,
        frame_width: u32,
        frame_height: u32,
        frame_count: u32,
        max_width: u32,
        max_height: u32,
    },
    /// A static sprite exceeded the standalone texture dimension ceiling and was proportionally
    /// downscaled to preserve GPU and DCC compatibility.
    DownscaledSprite {
        sprite_id: mtk_resource::ResourceLocation,
        category: String,
        original_width: u32,
        original_height: u32,
        scaled_width: u32,
        scaled_height: u32,
        max_dim: u32,
    },
    /// A sprite's PNG payload failed to decode and was skipped so the remaining pack could still bake.
    CorruptSprite {
        sprite_id: mtk_resource::ResourceLocation,
        category: String,
        reason: String,
    },
}

impl AtlasBuildWarning {
    /// Canonical sprite identifier associated with this warning.
    pub fn sprite_id(&self) -> &mtk_resource::ResourceLocation {
        match self {
            Self::SkippedAnimation { sprite_id, .. }
            | Self::DownscaledSprite { sprite_id, .. }
            | Self::CorruptSprite { sprite_id, .. } => sprite_id,
        }
    }

    /// Atlas category associated with this warning.
    pub fn category(&self) -> &str {
        match self {
            Self::SkippedAnimation { category, .. }
            | Self::DownscaledSprite { category, .. }
            | Self::CorruptSprite { category, .. } => category,
        }
    }

    /// Deterministic sort key so parallel decoding/baking yields identical warning ordering.
    pub(crate) fn sort_key(&self) -> (&str, &mtk_resource::ResourceLocation, u8) {
        let kind = match self {
            Self::SkippedAnimation { .. } => 0,
            Self::DownscaledSprite { .. } => 1,
            Self::CorruptSprite { .. } => 2,
        };
        (self.category(), self.sprite_id(), kind)
    }

    /// Formats a human-readable warning string with an optional resolved resource-pack attribution.
    pub fn format_message(&self, pack_desc: Option<&str>) -> String {
        let pack_suffix = pack_desc
            .map(|p| format!(" from pack '{p}'"))
            .unwrap_or_default();
        match self {
            Self::SkippedAnimation {
                sprite_id,
                category,
                strip_width,
                strip_height,
                frame_width,
                frame_height,
                frame_count,
                max_width,
                max_height,
            } => format!(
                "Skipped animated texture '{sprite_id}' (category '{category}', strip {strip_width}x{strip_height}, {frame_count} frames of {frame_width}x{frame_height}){pack_suffix}: exceeds max atlas size ({max_width}x{max_height}), using static Frame 0."
            ),
            Self::DownscaledSprite {
                sprite_id,
                category,
                original_width,
                original_height,
                scaled_width,
                scaled_height,
                max_dim,
            } => format!(
                "Downscaled oversized texture '{sprite_id}' (category '{category}', {original_width}x{original_height} -> {scaled_width}x{scaled_height}){pack_suffix}: exceeds standalone texture ceiling ({max_dim}px)."
            ),
            Self::CorruptSprite {
                sprite_id,
                category,
                reason,
            } => format!(
                "Skipped corrupt texture '{sprite_id}' (category '{category}'){pack_suffix}: {reason}."
            ),
        }
    }
}

/// Complete output containing all baked atlas sheets and authoritative address table.
#[derive(Debug, Clone)]
pub struct BakedAtlas {
    pub chunks: Vec<BakedAtlasChunk>,
    pub address_map: AtlasAddressMap,
    pub warnings: Vec<AtlasBuildWarning>,
}

impl BakedAtlas {
    /// Total number of baked atlas sheets / chunks.
    pub fn chunk_count(&self) -> usize {
        if !self.chunks.is_empty() {
            self.chunks.len()
        } else {
            self.address_map.chunks.len()
        }
    }

    /// Lookup chunk descriptor from address map by chunk ID.
    pub fn get_chunk_meta(
        &self,
        chunk_id: u16,
    ) -> Option<&crate::atlas::address_map::AtlasChunkMeta> {
        self.address_map.get_chunk_meta(chunk_id)
    }
}

/// Top-level coordinator for building vanilla Minecraft atlases with PBR sync.
pub struct AtlasBuilder {
    pub(crate) config: AtlasBuilderConfig,
}

/// Default OpenGL Normal buffer fill color: flat tangent-space normal (X=0.5, Y=0.5, Z=1.0, Height=1.0).
pub const NORMAL_DEFAULT_RGBA: [u8; 4] = [128, 128, 255, 255];

/// Default ORM buffer fill color: AO=1.0, Roughness=1.0, Metallic=0.0, Emission=0.0.
pub const ORM_DEFAULT_RGBA: [u8; 4] = [255, 255, 0, 0];

/// Unified container for companion PBR layers during atlas chunk assembly.
#[derive(Debug, Default)]
pub struct PbrLayerBuffers {
    pub normal: Option<RgbaBuffer>,
    pub specular: Option<RgbaBuffer>,
    pub overlay: Option<RgbaBuffer>,
    pub normal_gl: Option<RgbaBuffer>,
    pub orm: Option<RgbaBuffer>,
    pub aux: Option<RgbaBuffer>,
}

impl PbrLayerBuffers {
    /// Constructs buffers for all active PBR layers with standard neutral fill colors.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        width: u32,
        height: u32,
        has_normal: bool,
        has_specular: bool,
        has_overlay: bool,
        has_normal_gl: bool,
        has_orm: bool,
        has_aux: bool,
    ) -> Self {
        Self {
            normal: if has_normal {
                Some(RgbaBuffer::solid(
                    width,
                    height,
                    NORMAL_DEFAULT_RGBA[0],
                    NORMAL_DEFAULT_RGBA[1],
                    NORMAL_DEFAULT_RGBA[2],
                    NORMAL_DEFAULT_RGBA[3],
                ))
            } else {
                None
            },
            specular: if has_specular {
                Some(RgbaBuffer::new(width, height))
            } else {
                None
            },
            overlay: if has_overlay {
                Some(RgbaBuffer::new(width, height))
            } else {
                None
            },
            normal_gl: if has_normal_gl {
                Some(RgbaBuffer::solid(
                    width,
                    height,
                    NORMAL_DEFAULT_RGBA[0],
                    NORMAL_DEFAULT_RGBA[1],
                    NORMAL_DEFAULT_RGBA[2],
                    NORMAL_DEFAULT_RGBA[3],
                ))
            } else {
                None
            },
            orm: if has_orm {
                Some(RgbaBuffer::solid(
                    width,
                    height,
                    ORM_DEFAULT_RGBA[0],
                    ORM_DEFAULT_RGBA[1],
                    ORM_DEFAULT_RGBA[2],
                    ORM_DEFAULT_RGBA[3],
                ))
            } else {
                None
            },
            aux: if has_aux {
                Some(RgbaBuffer::new(width, height))
            } else {
                None
            },
        }
    }

    /// Blits all active PBR companion layers of a sprite with padding.
    pub fn blit_sprite_layers(
        &mut self,
        sp: &crate::DecodedSprite,
        inner_x: u32,
        inner_y: u32,
        width: u32,
        height: u32,
        padding: u32,
    ) {
        super::blit_and_pad_optional_layer(
            &mut self.normal,
            &sp.normal,
            inner_x,
            inner_y,
            width,
            height,
            padding,
        );
        super::blit_and_pad_optional_layer(
            &mut self.specular,
            &sp.specular,
            inner_x,
            inner_y,
            width,
            height,
            padding,
        );
        super::blit_and_pad_optional_layer(
            &mut self.overlay,
            &sp.overlay,
            inner_x,
            inner_y,
            width,
            height,
            padding,
        );
        super::blit_and_pad_optional_layer(
            &mut self.normal_gl,
            &sp.normal_gl,
            inner_x,
            inner_y,
            width,
            height,
            padding,
        );
        super::blit_and_pad_optional_layer(
            &mut self.orm,
            &sp.orm,
            inner_x,
            inner_y,
            width,
            height,
            padding,
        );
        super::blit_and_pad_optional_layer(
            &mut self.aux,
            &sp.aux,
            inner_x,
            inner_y,
            width,
            height,
            padding,
        );
    }
}
