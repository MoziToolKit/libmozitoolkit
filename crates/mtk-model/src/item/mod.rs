#![forbid(unsafe_code)]
//! Procedural extruded item models and 2D-to-3D meshing.

pub mod generator;
pub mod options;
mod png_bake;
pub mod selector;

pub use generator::bake_item_generated_model;
pub use options::ItemMeshOptions;
pub use png_bake::bake_item_from_png_bytes;
pub use selector::ItemModelSelector;
