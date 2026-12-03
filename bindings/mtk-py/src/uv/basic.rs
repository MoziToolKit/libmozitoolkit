use super::helpers::{tuples_to_vec2, vec2_to_tuples};
use mtk_core as uv;
use pyo3::prelude::*;

#[pyfunction]
pub fn calculate_uv_area(uvs: Vec<(f32, f32)>) -> f32 {
    let vecs = tuples_to_vec2(&uvs);
    uv::calculate_uv_area(&vecs)
}

#[pyfunction]
pub fn get_uv_bounds(uvs: Vec<(f32, f32)>) -> (f32, f32, f32, f32, f32, f32) {
    let vecs = tuples_to_vec2(&uvs);
    let b = uv::get_uv_bounds(&vecs);
    (b.min.x, b.min.y, b.max.x, b.max.y, b.width(), b.height())
}

#[pyfunction]
pub fn get_uv_center(uvs: Vec<(f32, f32)>) -> (f32, f32) {
    let vecs = tuples_to_vec2(&uvs);
    let c = uv::get_uv_center(&vecs);
    (c.x, c.y)
}

#[pyfunction]
#[pyo3(signature = (uvs, area_threshold=None, dist_threshold=None, pixel_step=None))]
pub fn is_uv_collapsed(
    uvs: Vec<(f32, f32)>,
    area_threshold: Option<f32>,
    dist_threshold: Option<f32>,
    pixel_step: Option<(f32, f32)>,
) -> bool {
    let vecs = tuples_to_vec2(&uvs);
    uv::is_uv_collapsed(&vecs, area_threshold, dist_threshold, pixel_step)
}

#[pyfunction]
pub fn scale_uv(uvs: Vec<(f32, f32)>, scale_factor: f32) -> Vec<(f32, f32)> {
    let vecs = tuples_to_vec2(&uvs);
    let scaled = uv::scale_uv(&vecs, scale_factor);
    vec2_to_tuples(&scaled)
}
