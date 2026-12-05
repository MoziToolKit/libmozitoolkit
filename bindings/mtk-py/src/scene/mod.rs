//! # `mtk-py` Scene Interchange Bindings
//!
//! Exposes `.mtkscene` scene package reading and end-to-end scene interchange export
//! to Python.

pub mod exporter;
pub mod metadata;
pub mod reader;

pub use exporter::export_scene_package;
pub use reader::{load_and_mesh_scene_package, PyScenePackageReader};
