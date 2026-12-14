//! Three.js / WebGPU render-ready mesh batching bridge for WebAssembly.
//!
//! Thin `#[wasm_bindgen]` wrapper over `libmtk::build_render_scene`, exposing
//! zero-copy linear memory pointers for Three.js `BufferAttribute` construction.

use libmtk::RenderBatch;
use mtk_core::{MeshData, WeldMode};
use mtk_package::PackageManifest;
use mtk_texture::{AtlasAddressMap, AtlasChunkMeta};
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[derive(Serialize)]
struct WasmMetadataPayload<'a> {
    manifest: &'a PackageManifest,
    texture_names: &'a [String],
    atlas_chunks: &'a [AtlasChunkMeta],
}

pub(crate) fn serialize_metadata_json(
    manifest: &PackageManifest,
    texture_names: &[String],
    atlas_mapping: Option<&AtlasAddressMap>,
) -> Result<String, JsValue> {
    let atlas_chunks: &[AtlasChunkMeta] = atlas_mapping.map(|m| m.chunks.as_slice()).unwrap_or(&[]);
    let payload = WasmMetadataPayload {
        manifest,
        texture_names,
        atlas_chunks,
    };
    serde_json::to_string(&payload).map_err(|e| JsValue::from_str(&e.to_string()))
}

pub(crate) fn build_render_scene(
    mesh: &MeshData,
    atlas_mapping: Option<&AtlasAddressMap>,
    weld_mode: WeldMode,
) -> WasmRenderScene {
    let scene = libmtk::build_render_scene(mesh, atlas_mapping, weld_mode);
    WasmRenderScene {
        batches: scene
            .batches
            .into_iter()
            .map(|inner| Some(WasmRenderBatch { inner }))
            .collect(),
        total_vertices: scene.total_vertices,
        total_triangles: scene.total_triangles,
    }
}

/// Single atlas-chunk mesh batch with aligned `PerVertex` buffers for Three.js / WebGPU.
#[wasm_bindgen]
pub struct WasmRenderBatch {
    inner: RenderBatch,
}

#[wasm_bindgen]
impl WasmRenderBatch {
    #[wasm_bindgen(getter)]
    pub fn chunk_id(&self) -> i32 {
        self.inner.chunk_id
    }

    /// Render pass layer: `"opaque"`, `"cutout"`, or `"translucent"`.
    #[wasm_bindgen(getter)]
    pub fn render_layer(&self) -> String {
        self.inner.render_layer.as_str().to_string()
    }

    #[wasm_bindgen(getter)]
    pub fn is_animated(&self) -> bool {
        self.inner.is_animated
    }

    #[wasm_bindgen(getter)]
    pub fn has_animation(&self) -> bool {
        self.inner.has_animation()
    }

    #[wasm_bindgen(getter)]
    pub fn vertex_count(&self) -> usize {
        self.inner.vertex_count()
    }

    #[wasm_bindgen(getter)]
    pub fn triangle_count(&self) -> usize {
        self.inner.triangle_count()
    }

    #[wasm_bindgen(getter)]
    pub fn albedo_chunk_id(&self) -> Option<String> {
        self.inner.albedo_chunk_id.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn overlay_chunk_id(&self) -> Option<String> {
        self.inner.overlay_chunk_id.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn normal_chunk_id(&self) -> Option<String> {
        self.inner.normal_chunk_id.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn orm_chunk_id(&self) -> Option<String> {
        self.inner.orm_chunk_id.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn aux_chunk_id(&self) -> Option<String> {
        self.inner.aux_chunk_id.clone()
    }

    pub fn positions_ptr(&self) -> *const f32 {
        self.inner.positions.as_ptr()
    }

    pub fn positions_len(&self) -> usize {
        self.inner.positions.len()
    }

    pub fn normals_ptr(&self) -> *const f32 {
        self.inner.normals.as_ptr()
    }

    pub fn normals_len(&self) -> usize {
        self.inner.normals.len()
    }

    pub fn uvs_ptr(&self) -> *const f32 {
        self.inner.uvs.as_ptr()
    }

    pub fn uvs_len(&self) -> usize {
        self.inner.uvs.len()
    }

    /// Linear `[tint_r, tint_g, tint_b, ao]` attributes, 4 floats per vertex.
    pub fn colors_ptr(&self) -> *const f32 {
        self.inner.colors.as_ptr()
    }

    pub fn colors_len(&self) -> usize {
        self.inner.colors.len()
    }

    /// `[base_tint_factor, overlay_tint_factor]` weights, 2 floats per vertex.
    pub fn tint_weights_ptr(&self) -> *const f32 {
        self.inner.tint_weights.as_ptr()
    }

    pub fn tint_weights_len(&self) -> usize {
        self.inner.tint_weights.len()
    }

    /// Greedy-mesh atlas UV window `[u_min, v_min, u_size, v_size]` (4 floats per vertex; `[1, 1, 0, 0]` = direct UV).
    pub fn uv_transforms_ptr(&self) -> *const f32 {
        self.inner.uv_transforms.as_ptr()
    }

    pub fn uv_transforms_len(&self) -> usize {
        self.inner.uv_transforms.len()
    }

    pub fn indices_ptr(&self) -> *const u32 {
        self.inner.indices.as_ptr()
    }

    pub fn indices_len(&self) -> usize {
        self.inner.indices.len()
    }

    /// Optional per-vertex `[total_frames, frametime, interpolate]` (3 floats per vertex).
    pub fn anim_timings_ptr(&self) -> *const f32 {
        self.inner.anim_timings.as_ptr()
    }

    pub fn anim_timings_len(&self) -> usize {
        self.inner.anim_timings.len()
    }

    /// Optional per-vertex `[frame_width, frame_height, 0]` (3 floats per vertex).
    pub fn anim_frame_sizes_ptr(&self) -> *const f32 {
        self.inner.anim_frame_sizes.as_ptr()
    }

    pub fn anim_frame_sizes_len(&self) -> usize {
        self.inner.anim_frame_sizes.len()
    }
}

/// Collection of per-chunk render batches ready for Three.js consumption.
#[wasm_bindgen]
pub struct WasmRenderScene {
    batches: Vec<Option<WasmRenderBatch>>,
    total_vertices: usize,
    total_triangles: usize,
}

#[wasm_bindgen]
impl WasmRenderScene {
    #[wasm_bindgen(getter)]
    pub fn batch_count(&self) -> usize {
        self.batches.len()
    }

    #[wasm_bindgen(getter)]
    pub fn total_vertices(&self) -> usize {
        self.total_vertices
    }

    #[wasm_bindgen(getter)]
    pub fn total_triangles(&self) -> usize {
        self.total_triangles
    }

    /// Moves ownership of batch `index` out to JS without copying geometry buffers.
    pub fn take_batch(&mut self, index: usize) -> Result<WasmRenderBatch, JsValue> {
        let slot = self
            .batches
            .get_mut(index)
            .ok_or_else(|| JsValue::from_str("Render batch index out of bounds"))?;
        slot.take()
            .ok_or_else(|| JsValue::from_str("Render batch already taken"))
    }
}
