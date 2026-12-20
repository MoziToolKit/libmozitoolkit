//! # Python Mesh Attributes & Buffer Protocol Decoding
//!
//! Provides typed attribute buffer decoding, domain mapping, and Python conversions.

use pyo3::prelude::*;

use mtk_core::{AttributeData, AttributeDomain};

/// Parses a domain string into an `AttributeDomain`.
pub fn parse_domain_str(domain: &str) -> PyResult<AttributeDomain> {
    match domain.trim().to_lowercase().as_str() {
        "point" | "vertex" => Ok(AttributeDomain::Point),
        "corner" | "loop" | "face_varying" => Ok(AttributeDomain::Corner),
        "face" | "polygon" | "uniform" => Ok(AttributeDomain::Face),
        "mesh" | "global" | "constant" => Ok(AttributeDomain::Mesh),
        _ => Err(pyo3::exceptions::PyValueError::new_err(format!(
            "Invalid attribute domain '{}'. Expected 'point', 'corner', 'face', or 'mesh'",
            domain
        ))),
    }
}

fn decode_chunks<T, const N: usize>(
    raw_bytes: &[u8],
    type_name: &str,
    decode: impl Fn([u8; N]) -> T,
) -> PyResult<Vec<T>> {
    if !raw_bytes.len().is_multiple_of(N) {
        return Err(pyo3::exceptions::PyValueError::new_err(format!(
            "Buffer byte length not divisible by sizeof({type_name})"
        )));
    }
    let (chunks, _) = raw_bytes.as_chunks::<N>();
    Ok(chunks.iter().copied().map(decode).collect())
}

fn decode_f32_vec<const K: usize>(raw_bytes: &[u8], type_name: &str) -> PyResult<Vec<[f32; K]>> {
    let elem_bytes = K * 4;
    if !raw_bytes.len().is_multiple_of(elem_bytes) {
        return Err(pyo3::exceptions::PyValueError::new_err(format!(
            "Buffer byte length not divisible by sizeof({type_name})"
        )));
    }
    let mut out = Vec::with_capacity(raw_bytes.len() / elem_bytes);
    for group in raw_bytes.chunks_exact(elem_bytes) {
        let (lanes, _) = group.as_chunks::<4>();
        let mut arr = [0.0f32; K];
        for (dst, &src) in arr.iter_mut().zip(lanes.iter()) {
            *dst = f32::from_ne_bytes(src);
        }
        out.push(arr);
    }
    Ok(out)
}

/// Component layout a dtype string expects from a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtypeSpec {
    /// Bytes per component (`float4` arrives as a flat `float32` array, so this is 4).
    pub component_size: usize,
    /// Whether the buffer must hold floating point values (vs integer/boolean).
    pub is_float: bool,
}

/// Resolves the buffer layout a dtype string expects.
///
/// A float64 array handed to `float` fails here instead of being reinterpreted as two garbage
/// floats per element.
pub fn dtype_spec(dtype: &str) -> Option<DtypeSpec> {
    let (component_size, is_float) = match dtype.trim().to_lowercase().as_str() {
        "float" | "float32" | "f32" => (4, true),
        "float2" | "float3" | "float4" | "vec2" | "vec3" | "vec4" | "color" => (4, true),
        "int8" | "i8" | "uint8" | "u8" | "byte" | "bool" | "boolean" => (1, false),
        "int16" | "i16" | "uint16" | "u16" => (2, false),
        "int32" | "int" | "i32" | "uint32" | "u32" => (4, false),
        _ => return None,
    };
    Some(DtypeSpec {
        component_size,
        is_float,
    })
}

/// Parses raw bytes into typed `AttributeData` based on the given dtype specifier.
pub fn parse_attribute_buffer(dtype: &str, raw_bytes: &[u8]) -> PyResult<AttributeData> {
    match dtype.trim().to_lowercase().as_str() {
        "float" | "float32" | "f32" => Ok(AttributeData::Float(decode_chunks(
            raw_bytes,
            "float",
            f32::from_ne_bytes,
        )?)),
        "float2" | "vec2" => Ok(AttributeData::Float2(decode_f32_vec::<2>(
            raw_bytes, "float2",
        )?)),
        "float3" | "vec3" => Ok(AttributeData::Float3(decode_f32_vec::<3>(
            raw_bytes, "float3",
        )?)),
        "float4" | "vec4" | "color" => Ok(AttributeData::Float4(decode_f32_vec::<4>(
            raw_bytes, "float4",
        )?)),
        "int8" | "i8" => Ok(AttributeData::Int8(decode_chunks(
            raw_bytes,
            "int8",
            i8::from_ne_bytes,
        )?)),
        "int16" | "i16" => Ok(AttributeData::Int16(decode_chunks(
            raw_bytes,
            "int16",
            i16::from_ne_bytes,
        )?)),
        "int32" | "int" | "i32" => Ok(AttributeData::Int32(decode_chunks(
            raw_bytes,
            "int32",
            i32::from_ne_bytes,
        )?)),
        "uint8" | "u8" | "byte" => Ok(AttributeData::UInt8(raw_bytes.to_vec())),
        "uint16" | "u16" => Ok(AttributeData::UInt16(decode_chunks(
            raw_bytes,
            "uint16",
            u16::from_ne_bytes,
        )?)),
        "uint32" | "u32" => Ok(AttributeData::UInt32(decode_chunks(
            raw_bytes,
            "uint32",
            u32::from_ne_bytes,
        )?)),
        "bool" | "boolean" => {
            let mut vec = Vec::with_capacity(raw_bytes.len());
            for &b in raw_bytes {
                vec.push(b != 0);
            }
            Ok(AttributeData::Bool(vec))
        }
        _ => Err(pyo3::exceptions::PyValueError::new_err(format!(
            "Unsupported attribute data type '{}'",
            dtype
        ))),
    }
}

/// Returns the canonical mesh attribute schema as
/// `(name, domain, data_type, role)` tuples.
///
/// Hosts must treat this as the single source of truth instead of maintaining
/// their own attribute name/type tables.
#[pyfunction]
pub fn mesh_attribute_schema() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    mtk_core::MESH_ATTRIBUTE_SPECS
        .iter()
        .map(|spec| {
            (
                spec.name,
                spec.domain.as_str(),
                spec.data_type,
                spec.role.as_str(),
            )
        })
        .collect()
}

/// Returns attribute names that must never be written and should be purged
/// from legacy mesh data.
#[pyfunction]
pub fn retired_mesh_attributes() -> Vec<&'static str> {
    mtk_core::RETIRED_MESH_ATTRIBUTES.to_vec()
}
