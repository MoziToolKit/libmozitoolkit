//! Host-agnostic GPU render-batch conversion from `MeshData`.
//!
//! Converts `MeshData` (`PerLoop` UVs/colors and corner AO attributes) into per-atlas-chunk
//! `PerVertex` indexed geometry batches ready for Three.js / WebGPU / wgpu consumption.

mod batch_builder;
mod scene_builder;

pub use mtk_texture::SpriteAlphaMode as RenderLayer;
pub use scene_builder::build_render_scene;

/// Single atlas-chunk & render-layer mesh batch with aligned `PerVertex` buffers.
#[derive(Debug, Clone)]
pub struct RenderBatch {
    pub chunk_id: i32,
    pub render_layer: RenderLayer,
    pub is_animated: bool,
    pub albedo_chunk_id: Option<String>,
    pub overlay_chunk_id: Option<String>,
    pub normal_chunk_id: Option<String>,
    pub orm_chunk_id: Option<String>,
    pub aux_chunk_id: Option<String>,
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub uvs: Vec<f32>,
    /// Linear `[tint_r, tint_g, tint_b, ao]` per vertex.
    pub colors: Vec<f32>,
    /// `[base_tint_factor, overlay_tint_factor]` per vertex.
    pub tint_weights: Vec<f32>,
    /// Greedy-mesh atlas UV window `[u_min, v_min, u_size, v_size]` per vertex (`[1, 1, 0, 0]` = direct atlas UV).
    pub uv_transforms: Vec<f32>,
    pub indices: Vec<u32>,
    /// Optional per-vertex `[total_frames, frametime, interpolate]` (3 floats per vertex).
    pub anim_timings: Vec<f32>,
    /// Optional per-vertex `[frame_width, frame_height, 0]` (3 floats per vertex).
    pub anim_frame_sizes: Vec<f32>,
}

impl RenderBatch {
    /// Returns `true` if this batch contains animated face attributes.
    pub fn has_animation(&self) -> bool {
        !self.anim_timings.is_empty()
    }

    /// Number of vertices in this batch.
    pub fn vertex_count(&self) -> usize {
        self.positions.len() / 3
    }

    /// Number of triangles in this batch.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// Collection of per-chunk `PerVertex` render batches.
#[derive(Debug, Clone, Default)]
pub struct RenderScene {
    pub batches: Vec<RenderBatch>,
    pub total_vertices: usize,
    pub total_triangles: usize,
}
