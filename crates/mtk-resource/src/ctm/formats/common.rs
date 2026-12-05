use std::collections::HashMap;

use mtk_core::DirMask;
use serde_json::Value;

use crate::ctm::model::{ConnectLogic, CtmMethod, CtmOrientationMode, CtmOverlayLayer, CtmRule};
use crate::identifier::{ResourceLocation, DEFAULT_NAMESPACE};

pub(super) fn canonical_block(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{DEFAULT_NAMESPACE}:{trimmed}")
    }
}

pub(super) fn parse_json_properties_map(
    obj: &serde_json::Map<String, Value>,
) -> HashMap<String, Vec<String>> {
    let mut props = HashMap::new();
    for (k, v) in obj {
        let vals: Vec<String> = match v {
            Value::String(s) => vec![s.clone()],
            Value::Bool(b) => vec![b.to_string()],
            Value::Number(n) => vec![n.to_string()],
            Value::Array(arr) => arr
                .iter()
                .filter_map(|item| match item {
                    Value::String(s) => Some(s.clone()),
                    Value::Bool(b) => Some(b.to_string()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        if !vals.is_empty() {
            props.insert(k.clone(), vals);
        }
    }
    props
}

pub(super) fn grid_uv_rects(width: u32, height: u32) -> Vec<[f32; 4]> {
    let w = width as f32;
    let h = height as f32;
    let mut rects = Vec::with_capacity((width * height) as usize);
    for row in 0..height {
        let v0 = row as f32 / h;
        let v1 = (row + 1) as f32 / h;
        for col in 0..width {
            let u0 = col as f32 / w;
            let u1 = (col + 1) as f32 / w;
            rects.push([u0, v0, u1, v1]);
        }
    }
    rects
}

pub(super) fn make_mcmeta_rule(
    base_sprite: &ResourceLocation,
    source_path: &str,
    priority: i32,
    method: CtmMethod,
    tiles: Vec<Option<ResourceLocation>>,
    tile_uv_rects: Vec<[f32; 4]>,
    connect_logic: ConnectLogic,
    inner_seams: bool,
) -> CtmRule {
    let name = base_sprite
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&base_sprite.path)
        .to_string();
    let orientation_mode = match method {
        CtmMethod::Repeat { .. } | CtmMethod::Random { .. } | CtmMethod::Fixed => {
            CtmOrientationMode::None
        }
        _ => CtmOrientationMode::Texture,
    };
    CtmRule {
        name,
        source_path: source_path.to_string(),
        priority,
        pack_priority: 0,
        prioritized: true,
        is_overlay: false,
        method,
        tiles,
        tile_uv_rects,
        match_blocks: Vec::new(),
        match_tiles: vec![base_sprite.clone()],
        connect_logic,
        connect_blocks: Vec::new(),
        connect_tiles: Vec::new(),
        orientation_mode,
        overlay_layer: CtmOverlayLayer::Cutout,
        faces: DirMask::ALL,
        inner_seams,
        biomes: None,
        biomes_negated: false,
        height_ranges: None,
        tint_index: None,
        tint_block: None,
    }
}
