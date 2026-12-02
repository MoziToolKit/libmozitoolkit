use std::collections::HashMap;

use mtk_texture::{BannerBaker, RgbaBuffer};

use crate::scene::exporter::cropper::{
    AtlasLayerSource, BiomeAssetSource, CtmAssetSource, EntityAssetSource, SceneAtlasSource,
    SceneSourceCapabilities,
};
use crate::MtkError;

pub(super) struct MockAtlasSource {
    pub(super) textures: HashMap<String, RgbaBuffer>,
    pub(super) colormaps: HashMap<String, Vec<u8>>,
    pub(super) biome_resolver_json: Option<String>,
    pub(super) ctm_rules_json: Option<String>,
}

impl AtlasLayerSource for MockAtlasSource {
    fn get_albedo(
        &mut self,
        _chunk_id: u16,
        chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, MtkError> {
        Ok(self.textures.get(&format!("{}.png", chunk_stem)).cloned())
    }
    fn get_normal(
        &mut self,
        _chunk_id: u16,
        chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, MtkError> {
        Ok(self.textures.get(&format!("{}_n.png", chunk_stem)).cloned())
    }
    fn get_orm(
        &mut self,
        _chunk_id: u16,
        chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, MtkError> {
        Ok(self
            .textures
            .get(&format!("{}_orm.png", chunk_stem))
            .cloned())
    }
    fn get_aux(
        &mut self,
        _chunk_id: u16,
        chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, MtkError> {
        Ok(self
            .textures
            .get(&format!("{}_aux.png", chunk_stem))
            .cloned())
    }
    fn get_overlay(
        &mut self,
        _chunk_id: u16,
        chunk_stem: &str,
    ) -> Result<Option<RgbaBuffer>, MtkError> {
        Ok(self
            .textures
            .get(&format!("{}_overlay.png", chunk_stem))
            .cloned())
    }
}

impl BiomeAssetSource for MockAtlasSource {
    fn get_colormap(&mut self, name: &str) -> Result<Option<Vec<u8>>, MtkError> {
        Ok(self.colormaps.get(name).cloned())
    }
    fn get_biome_resolver_json(&mut self) -> Result<Option<String>, MtkError> {
        Ok(self.biome_resolver_json.clone())
    }
}

impl CtmAssetSource for MockAtlasSource {
    fn get_ctm_rules_json(&mut self) -> Result<Option<String>, MtkError> {
        Ok(self.ctm_rules_json.clone())
    }
}

impl EntityAssetSource for MockAtlasSource {
    fn get_banner_baker(&mut self) -> Result<Option<BannerBaker>, MtkError> {
        Ok(None)
    }
}

impl SceneAtlasSource for MockAtlasSource {
    fn capabilities(&self) -> SceneSourceCapabilities {
        SceneSourceCapabilities {
            has_colormaps: !self.colormaps.is_empty(),
            has_biome_resolver: self.biome_resolver_json.is_some(),
            has_ctm_rules: self.ctm_rules_json.is_some(),
            has_banner_baker: false,
        }
    }
}
