//! Block-entity, static-entity (paintings/item frames), and filled-map decoders.

pub(crate) mod block_entity;
mod item_components;
pub(crate) mod map;
pub(crate) mod static_entity;

pub use block_entity::decode_block_entity_nbt;
pub use map::FilledMapData;
pub use static_entity::decode_static_entity_nbt;
