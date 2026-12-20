mod address_map;
pub(crate) mod builder;
mod dynamic;
mod fallback;
mod pbr;

pub(crate) use address_map::AtlasKeySource;
pub use address_map::{
    is_known_translucent_texture_key, AtlasAddressMap, AtlasChunkMeta, AtlasSpriteLocation,
    AtlasTextureSlot, SpriteAlphaMode, SpriteKind,
};
pub use builder::{
    AtlasBuildWarning, AtlasBuilder, AtlasBuilderConfig, BakedAtlas, BakedAtlasChunk,
    DEFAULT_MAX_STANDALONE_DIM,
};
pub use dynamic::{
    dynamic_chunk_texture_id, dynamic_slot_pixel_rect, parse_dynamic_chunk_texture_id,
    DynamicAtlasChunk, DynamicAtlasManager, DynamicSlotInfo, DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID,
    DYNAMIC_ATLAS_HEIGHT, DYNAMIC_ATLAS_WIDTH, DYNAMIC_CHUNK_START,
};
pub(crate) use fallback::create_fallback_sprite;
pub use fallback::FALLBACK_TEXTURE_KEY;
pub use pbr::{IorEncoding, NormalConvention, PbrLayout, PbrMeta, PbrSourceFormat, RoughnessSpace};
