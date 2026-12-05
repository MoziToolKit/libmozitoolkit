//! # Python Bindings for Mesh Topology Analysis
//!
//! Exposes zero-copy hard/sharp edge analysis and dihedral angle computations
//! to Python and Blender via NumPy buffer protocol.

use pyo3::prelude::*;
use pyo3::types::PyBytes;

use crate::buffer::{borrow_f32, borrow_u32, borrow_u8};

/// Identifies hard and sharp edges based on dihedral face angles and open boundaries.
///
/// Returns a `PyBytes` buffer of length `num_edges`, with `1` for hard/sharp and `0` for smooth.
/// Supports zero-copy numpy buffers directly from Blender `foreach_get`.
#[pyfunction]
#[pyo3(signature = (positions, edge_verts, face_loop_starts, face_loop_totals, loop_verts, sharp_angle_rad, explicit_sharp_edges=None))]
pub fn analyze_mesh_hard_edges<'py>(
    py: Python<'py>,
    positions: &Bound<'py, PyAny>,
    edge_verts: &Bound<'py, PyAny>,
    face_loop_starts: &Bound<'py, PyAny>,
    face_loop_totals: &Bound<'py, PyAny>,
    loop_verts: &Bound<'py, PyAny>,
    sharp_angle_rad: f32,
    explicit_sharp_edges: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyBytes>> {
    let pos_slice = borrow_f32(positions)?;
    let edges_slice = borrow_u32(edge_verts)?;
    let starts_slice = borrow_u32(face_loop_starts)?;
    let totals_slice = borrow_u32(face_loop_totals)?;
    let loops_slice = borrow_u32(loop_verts)?;
    let explicit_slice = explicit_sharp_edges.map(borrow_u8).transpose()?;

    let mask = py.detach(|| {
        mtk_core::analyze_hard_edges(
            &pos_slice,
            &edges_slice,
            &starts_slice,
            &totals_slice,
            &loops_slice,
            sharp_angle_rad,
            explicit_slice.as_deref(),
        )
    });

    Ok(PyBytes::new(py, &mask))
}
