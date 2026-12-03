//! Dynamic Atlas Chunk and Manager for runtime-registered entities.

mod chunk;
mod manager;

pub use chunk::{
    dynamic_chunk_texture_id, dynamic_slot_pixel_rect, parse_dynamic_chunk_texture_id,
    DynamicAtlasChunk, DynamicSlotInfo, DEFAULT_DYNAMIC_ENTITIES_CHUNK_ID, DYNAMIC_ATLAS_HEIGHT,
    DYNAMIC_ATLAS_WIDTH, DYNAMIC_CHUNK_START,
};
pub use manager::DynamicAtlasManager;

#[cfg(test)]
pub(crate) use chunk::{DYNAMIC_TOTAL_SLOTS, MAX_DYNAMIC_CHUNKS};

#[cfg(test)]
mod tests;
