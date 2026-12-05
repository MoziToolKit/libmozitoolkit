use super::vec2_to_tuples;
use crate::buffer::{borrow_f32_or_aligned_bytes, borrow_u32, try_with_mut_f32_buffer};
use glam::Vec2;
use pyo3::prelude::*;
use pyo3::types::PyList;

#[pyfunction]
#[pyo3(signature = (verts, uvs, normal=None, force=false, min_slope_threshold=0.005))]
pub fn repair_quad_fluid_uv(
    verts: Vec<(f32, f32, f32)>,
    uvs: Vec<(f32, f32)>,
    normal: Option<(f32, f32, f32)>,
    force: bool,
    min_slope_threshold: f32,
) -> PyResult<(bool, Vec<(f32, f32)>)> {
    if verts.len() != 4 || uvs.len() != 4 {
        return Err(pyo3::exceptions::PyValueError::new_err(
            "repair_quad_fluid_uv requires exactly 4 vertices and 4 UV coordinates",
        ));
    }

    let v_arr = [
        glam::Vec3::new(verts[0].0, verts[0].1, verts[0].2),
        glam::Vec3::new(verts[1].0, verts[1].1, verts[1].2),
        glam::Vec3::new(verts[2].0, verts[2].1, verts[2].2),
        glam::Vec3::new(verts[3].0, verts[3].1, verts[3].2),
    ];
    let mut uv_arr = [
        Vec2::new(uvs[0].0, uvs[0].1),
        Vec2::new(uvs[1].0, uvs[1].1),
        Vec2::new(uvs[2].0, uvs[2].1),
        Vec2::new(uvs[3].0, uvs[3].1),
    ];
    let norm = normal.map(|(x, y, z)| glam::Vec3::new(x, y, z));

    let repaired =
        mtk_voxel::repair_quad_fluid_uv(&v_arr, &mut uv_arr, norm, force, min_slope_threshold);
    let out_uvs = vec2_to_tuples(&uv_arr);
    Ok((repaired, out_uvs))
}

#[pyfunction]
#[pyo3(signature = (verts_flat, uvs_flat, normals_flat=None, force=false, min_slope_threshold=0.005))]
pub fn batch_repair_fluid_uv<'py>(
    py: Python<'py>,
    verts_flat: &Bound<'py, PyAny>,
    uvs_flat: &Bound<'py, PyAny>,
    normals_flat: Option<&Bound<'py, PyAny>>,
    force: bool,
    min_slope_threshold: f32,
) -> PyResult<(usize, Bound<'py, PyAny>)> {
    let verts_buf = borrow_f32_or_aligned_bytes(verts_flat)?;
    let normals_buf = normals_flat.map(borrow_f32_or_aligned_bytes).transpose()?;
    let verts_slice = verts_buf.as_slice();
    let normals_slice = normals_buf.as_deref();

    if let Some(count) = try_with_mut_f32_buffer(uvs_flat, false, |uvs_mut| {
        Ok(mtk_voxel::batch_repair_fluid_uv(
            verts_slice,
            uvs_mut,
            normals_slice,
            force,
            min_slope_threshold,
        ))
    })? {
        return Ok((count, uvs_flat.clone()));
    }

    let mut uvs_vec: Vec<f32> = uvs_flat.extract()?;
    let count = mtk_voxel::batch_repair_fluid_uv(
        verts_slice,
        &mut uvs_vec,
        normals_slice,
        force,
        min_slope_threshold,
    );
    let py_list = PyList::new(py, &uvs_vec)?;
    Ok((count, py_list.into_any()))
}

/// In-place batch repair for inverted fluid UVs directly on indexed mesh geometry.
///
/// Modifies the `uvs` buffer directly in-place if it is a writable numpy ndarray / buffer.
/// Returns the number of quad faces whose UVs were repaired.
#[pyfunction]
#[pyo3(signature = (positions, loop_verts, face_loop_starts, face_loop_totals, uvs, face_indices=None, force=false, min_slope_threshold=0.005))]
pub fn repair_mesh_fluid_uv_inplace<'py>(
    py: Python<'py>,
    positions: &Bound<'py, PyAny>,
    loop_verts: &Bound<'py, PyAny>,
    face_loop_starts: &Bound<'py, PyAny>,
    face_loop_totals: &Bound<'py, PyAny>,
    uvs: &Bound<'py, PyAny>,
    face_indices: Option<&Bound<'py, PyAny>>,
    force: bool,
    min_slope_threshold: f32,
) -> PyResult<usize> {
    for (name, obj) in [
        ("positions", positions),
        ("loop_verts", loop_verts),
        ("face_loop_starts", face_loop_starts),
        ("face_loop_totals", face_loop_totals),
    ] {
        if obj.is(uvs) {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "{name} and uvs must not be the same object"
            )));
        }
    }
    if let Some(faces) = face_indices {
        if faces.is(uvs) {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "face_indices and uvs must not be the same object",
            ));
        }
    }

    let pos_slice = borrow_f32_or_aligned_bytes(positions)?;
    let loop_slice = borrow_u32(loop_verts)?;
    let starts_slice = borrow_u32(face_loop_starts)?;
    let totals_slice = borrow_u32(face_loop_totals)?;
    let faces_slice = face_indices.map(borrow_u32).transpose()?;

    let check_overlap = |uvs_start: usize, uvs_len_bytes: usize| -> PyResult<()> {
        let uvs_end = uvs_start + uvs_len_bytes;
        let check_buf = |name: &str, slice_start: usize, slice_len_bytes: usize| -> PyResult<()> {
            let slice_end = slice_start + slice_len_bytes;
            if (slice_start < uvs_end) && (uvs_start < slice_end) {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "{name} and uvs buffers must not overlap in memory"
                )));
            }
            Ok(())
        };

        check_buf(
            "positions",
            pos_slice.as_ptr() as usize,
            std::mem::size_of_val(&*pos_slice),
        )?;
        check_buf(
            "loop_verts",
            loop_slice.as_ptr() as usize,
            std::mem::size_of_val(&*loop_slice),
        )?;
        check_buf(
            "face_loop_starts",
            starts_slice.as_ptr() as usize,
            std::mem::size_of_val(&*starts_slice),
        )?;
        check_buf(
            "face_loop_totals",
            totals_slice.as_ptr() as usize,
            std::mem::size_of_val(&*totals_slice),
        )?;
        if let Some(ref faces) = faces_slice {
            check_buf(
                "face_indices",
                faces.as_ptr() as usize,
                std::mem::size_of_val(&**faces),
            )?;
        }
        Ok(())
    };

    if let Some(count) = try_with_mut_f32_buffer(uvs, true, |uvs_mut| {
        check_overlap(uvs_mut.as_ptr() as usize, std::mem::size_of_val(uvs_mut))?;
        Ok(py.detach(|| {
            mtk_voxel::repair_mesh_fluid_uv_inplace(
                &pos_slice,
                &loop_slice,
                &starts_slice,
                &totals_slice,
                uvs_mut,
                faces_slice.as_deref(),
                force,
                min_slope_threshold,
            )
        }))
    })? {
        return Ok(count);
    }

    Err(pyo3::exceptions::PyBufferError::new_err(
        "uvs parameter must be a writable C-contiguous f32 buffer (e.g. numpy.ndarray[float32])",
    ))
}
