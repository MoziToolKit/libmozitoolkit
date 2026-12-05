use super::helpers::tuples_to_vec2;
use mtk_core as uv;
use pyo3::buffer::PyBuffer;
use pyo3::prelude::*;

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

/// Batch in-place UV scaling around each face's geometric UV center.
///
/// `uvs` must be a writable C-contiguous float32 buffer (`[u0, v0, u1, v1, ...]`).
/// Returns the number of faces scaled.
#[pyfunction]
pub fn scale_mesh_uvs_inplace<'py>(
    py: Python<'py>,
    uvs: &Bound<'py, PyAny>,
    face_loop_starts: &Bound<'py, PyAny>,
    face_loop_totals: &Bound<'py, PyAny>,
    scale_factor: f32,
) -> PyResult<usize> {
    use crate::mesh::topology::get_cow_slice_u32;

    let starts_slice = get_cow_slice_u32(face_loop_starts)?;
    let totals_slice = get_cow_slice_u32(face_loop_totals)?;

    let buf = PyBuffer::<f32>::get(uvs)?;
    if buf.readonly() {
        return Err(pyo3::exceptions::PyValueError::new_err(
            "uvs buffer must be writable for in-place scaling",
        ));
    }
    if !buf.is_c_contiguous() {
        return Err(pyo3::exceptions::PyValueError::new_err(
            "uvs buffer must be C-contiguous",
        ));
    }
    let len = buf.item_count();
    let ptr = buf.buf_ptr() as *mut f32;
    let starts_ref = starts_slice.as_ref();
    let totals_ref = totals_slice.as_ref();
    let uvs_mut = unsafe { std::slice::from_raw_parts_mut(ptr, len) };

    let scaled =
        py.detach(|| uv::scale_mesh_uvs_inplace(uvs_mut, starts_ref, totals_ref, scale_factor));
    Ok(scaled)
}
