//! # `mtk-py` Atlas Builder, Texture Baking, and Alpha Sampling Bindings
//!
//! Exposes Atlas generation, sprite stitching, UV mapping tables, and alpha sampling to Python.

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyMemoryView};

use mtk_resource::AtlasCategory;
use mtk_texture::{AtlasBuilder, AtlasBuilderConfig, BakedAtlas};

use crate::resource::PyResourcePackStack;

/// Complete baked atlas sheets and UV address map.
#[pyclass(name = "BakedAtlas")]
#[derive(Debug, Clone)]
pub struct PyBakedAtlas {
    pub(crate) inner: BakedAtlas,
    pub(crate) banner_baker: Option<std::sync::Arc<mtk_texture::BannerBaker>>,
    pub(crate) painting_variants:
        Option<std::sync::Arc<std::collections::HashMap<String, (u8, u8, String)>>>,
}

fn chunk_meta_to_dict<'py>(
    py: Python<'py>,
    cm: &mtk_texture::AtlasChunkMeta,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("chunk_id", cm.chunk_id)?;
    dict.set_item("category", &cm.category)?;
    dict.set_item("is_animated", cm.is_animated)?;
    dict.set_item("category_chunk_index", cm.category_chunk_index)?;
    dict.set_item("width", cm.width)?;
    dict.set_item("height", cm.height)?;
    dict.set_item("has_normal", cm.has_normal)?;
    dict.set_item("has_specular", cm.has_specular)?;
    dict.set_item("has_orm", cm.has_orm)?;
    dict.set_item("has_aux", cm.has_aux)?;
    dict.set_item("has_overlay", cm.has_overlay)?;
    dict.set_item("has_tint", cm.has_tint)?;
    dict.set_item("file_stem", cm.file_stem())?;
    dict.set_item(
        "pbr",
        cm.pbr
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))?,
    )?;

    let textures_list = pyo3::types::PyList::empty(py);
    for slot in cm.active_textures() {
        let slot_dict = PyDict::new(py);
        slot_dict.set_item("role", &slot.role)?;
        slot_dict.set_item("file_name", &slot.file_name)?;
        slot_dict.set_item("colorspace", &slot.colorspace)?;
        textures_list.append(slot_dict)?;
    }
    dict.set_item("textures", textures_list)?;

    Ok(dict)
}

#[pymethods]
impl PyBakedAtlas {
    /// Create a BakedAtlas wrapper from an atlas mapping JSON string.
    #[staticmethod]
    pub fn from_mapping_json(json_str: &str) -> PyResult<Self> {
        let address_map = mtk_texture::AtlasAddressMap::from_json(json_str)
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
        Ok(Self {
            inner: BakedAtlas {
                chunks: Vec::new(),
                address_map,
                skipped_animations: Vec::new(),
            },
            banner_baker: None,
            painting_variants: None,
        })
    }

    /// Returns chunk metadata dictionary by chunk ID:
    /// `{chunk_id, category, is_animated, width, height, has_normal, has_specular, has_orm, has_aux, has_overlay, file_stem, category_chunk_index, pbr, textures}`.
    pub fn get_chunk_info<'py>(
        &self,
        py: Python<'py>,
        chunk_id: u16,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        if let Some(cm) = self.inner.get_chunk_meta(chunk_id) {
            Ok(Some(chunk_meta_to_dict(py, cm)?))
        } else {
            Ok(None)
        }
    }

    /// Returns a list of dictionaries for all chunks in the atlas.
    pub fn get_all_chunks_info<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<Bound<'py, pyo3::types::PyList>> {
        let list = pyo3::types::PyList::empty(py);
        for cm in self.inner.address_map.get_chunks() {
            list.append(chunk_meta_to_dict(py, cm)?)?;
        }
        Ok(list)
    }

    /// Read-only memoryview of Albedo normalized float32 pixels (`width * height * 4`).
    /// `flip_v`: If True (default True for Blender convention), flips rows vertically.
    #[pyo3(signature = (index, flip_v=true))]
    pub fn get_chunk_albedo_f32<'py>(
        &self,
        py: Python<'py>,
        index: usize,
        flip_v: bool,
    ) -> PyResult<Bound<'py, PyMemoryView>> {
        if let Some(chunk) = self.inner.chunks.get(index) {
            let f32_buf = chunk.albedo.to_f32_buffer(flip_v);
            crate::buffer::create_owned_f32_memoryview(py, f32_buf)
        } else {
            Err(pyo3::exceptions::PyIndexError::new_err(
                "Chunk index out of bounds",
            ))
        }
    }

    /// Read-only memoryview of decoded Normal + height normalized float32 pixels (if present).
    /// RGB = OpenGL tangent normal, A = height.
    #[pyo3(signature = (index, flip_v=true))]
    pub fn get_chunk_normal_f32<'py>(
        &self,
        py: Python<'py>,
        index: usize,
        flip_v: bool,
    ) -> PyResult<Option<Bound<'py, PyMemoryView>>> {
        if let Some(chunk) = self.inner.chunks.get(index) {
            if let Some(ref n) = chunk.normal_gl {
                let f32_buf = n.to_f32_buffer(flip_v);
                Ok(Some(crate::buffer::create_owned_f32_memoryview(
                    py, f32_buf,
                )?))
            } else {
                Ok(None)
            }
        } else {
            Err(pyo3::exceptions::PyIndexError::new_err(
                "Chunk index out of bounds",
            ))
        }
    }

    /// Read-only memoryview of decoded ORM + emission normalized float32 pixels (if present).
    /// R = AO, G = roughness, B = metallic, A = emission mask.
    #[pyo3(signature = (index, flip_v=true))]
    pub fn get_chunk_orm_f32<'py>(
        &self,
        py: Python<'py>,
        index: usize,
        flip_v: bool,
    ) -> PyResult<Option<Bound<'py, PyMemoryView>>> {
        if let Some(chunk) = self.inner.chunks.get(index) {
            if let Some(ref orm) = chunk.orm {
                let f32_buf = orm.to_f32_buffer(flip_v);
                Ok(Some(crate::buffer::create_owned_f32_memoryview(
                    py, f32_buf,
                )?))
            } else {
                Ok(None)
            }
        } else {
            Err(pyo3::exceptions::PyIndexError::new_err(
                "Chunk index out of bounds",
            ))
        }
    }

    /// Read-only memoryview of decoded aux normalized float32 pixels (if present).
    /// R = encoded IOR, G = porosity, B = SSS weight, A = transmission mask.
    #[pyo3(signature = (index, flip_v=true))]
    pub fn get_chunk_aux_f32<'py>(
        &self,
        py: Python<'py>,
        index: usize,
        flip_v: bool,
    ) -> PyResult<Option<Bound<'py, PyMemoryView>>> {
        if let Some(chunk) = self.inner.chunks.get(index) {
            if let Some(ref aux) = chunk.aux {
                let f32_buf = aux.to_f32_buffer(flip_v);
                Ok(Some(crate::buffer::create_owned_f32_memoryview(
                    py, f32_buf,
                )?))
            } else {
                Ok(None)
            }
        } else {
            Err(pyo3::exceptions::PyIndexError::new_err(
                "Chunk index out of bounds",
            ))
        }
    }

    /// Read-only memoryview of Overlay companion normalized float32 pixels (if present).
    #[pyo3(signature = (index, flip_v=true))]
    pub fn get_chunk_overlay_f32<'py>(
        &self,
        py: Python<'py>,
        index: usize,
        flip_v: bool,
    ) -> PyResult<Option<Bound<'py, PyMemoryView>>> {
        if let Some(chunk) = self.inner.chunks.get(index) {
            if let Some(ref o) = chunk.overlay {
                let f32_buf = o.to_f32_buffer(flip_v);
                Ok(Some(crate::buffer::create_owned_f32_memoryview(
                    py, f32_buf,
                )?))
            } else {
                Ok(None)
            }
        } else {
            Err(pyo3::exceptions::PyIndexError::new_err(
                "Chunk index out of bounds",
            ))
        }
    }

    fn __repr__(&self) -> String {
        format!(
            "<BakedAtlas chunks={} sprites={}>",
            self.inner.chunks.len(),
            self.inner.address_map.sprites.len()
        )
    }
}

/// Atlas generator for Minecraft resource packs.
#[pyclass(name = "AtlasBuilder")]
#[derive(Debug, Clone)]
pub struct PyAtlasBuilder {
    config: AtlasBuilderConfig,
}

#[pymethods]
impl PyAtlasBuilder {
    /// `padding` defaults to the production policy (two texels, or one per mip level when
    /// larger). Pass an explicit value only to reproduce a legacy layout.
    #[new]
    #[pyo3(signature = (max_width=4096, max_height=4096, mip_level=0, padding=None))]
    pub fn new(max_width: u32, max_height: u32, mip_level: u32, padding: Option<u32>) -> Self {
        let config = AtlasBuilderConfig::production(max_width, max_height, mip_level);
        Self {
            config: AtlasBuilderConfig {
                padding: padding.unwrap_or(config.padding),
                ..config
            },
        }
    }

    /// Bakes an atlas category (e.g. `"blocks"`, `"items"`, `"particles"`) from the resource stack.
    #[pyo3(signature = (stack, category="blocks"))]
    pub fn build(
        &self,
        py: Python<'_>,
        stack: &PyResourcePackStack,
        category: &str,
    ) -> PyResult<PyBakedAtlas> {
        let cat = match category {
            "blocks" => AtlasCategory::Blocks,
            "items" => AtlasCategory::Items,
            "particles" => AtlasCategory::Particles,
            "paintings" => AtlasCategory::Paintings,
            "banner_patterns" => AtlasCategory::BannerPatterns,
            "shield_patterns" => AtlasCategory::ShieldPatterns,
            "shulker_boxes" => AtlasCategory::ShulkerBoxes,
            "chests" => AtlasCategory::Chests,
            "armor_trims" => AtlasCategory::ArmorTrims,
            _ => AtlasCategory::Blocks,
        };

        let builder = AtlasBuilder::new(self.config.clone());
        let mut baked = py
            .detach(|| builder.build_category(&stack.inner, &cat))
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

        mtk_material::decode_baked_atlas(&mut baked)
            .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(e.to_string()))?;

        Ok(PyBakedAtlas {
            inner: baked,
            banner_baker: None,
            painting_variants: None,
        })
    }
}

#[pyfunction]
#[pyo3(signature = (u, v, width, height, pixels, invert_y=false))]
pub fn sample_uv_alpha_f32(
    u: f32,
    v: f32,
    width: u32,
    height: u32,
    pixels: Vec<f32>,
    invert_y: bool,
) -> f32 {
    mtk_texture::sample_alpha_f32(width, height, &pixels, u, v, invert_y)
}

#[pyfunction]
#[pyo3(signature = (faces_uvs, width, height, pixels, mode="CENTER", threshold=0.01, invert_y=false))]
pub fn batch_analyze_transparent_faces_f32(
    py: Python<'_>,
    faces_uvs: Vec<Vec<(f32, f32)>>,
    width: u32,
    height: u32,
    pixels: Vec<f32>,
    mode: &str,
    threshold: f32,
    invert_y: bool,
) -> Vec<bool> {
    let faces_vecs: Vec<Vec<glam::Vec2>> = faces_uvs
        .into_iter()
        .map(|uvs| uvs.iter().map(|(u, v)| glam::Vec2::new(*u, *v)).collect())
        .collect();
    let sample_mode = mtk_texture::SampleMode::from_str(mode);
    py.detach(|| {
        mtk_texture::batch_analyze_transparent_faces_f32(
            &faces_vecs,
            width,
            height,
            &pixels,
            sample_mode,
            threshold,
            invert_y,
        )
    })
}
