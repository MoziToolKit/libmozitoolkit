use std::collections::HashMap;
use std::sync::Arc;

use crate::mesher::shading::{
    resolve_palette_meshing_data_for_state, ModelSource, PaletteMeshingData,
};
use crate::storage::PaddedVoxelArray;
use crate::types::MesherConfig;

/// RFC v3.2: Pre-resolves dynamic model data for any sparse block entities in `padded`.
pub(super) fn pre_resolve_block_entities(
    padded: &PaddedVoxelArray,
    config: &MesherConfig,
) -> HashMap<u16, Arc<PaletteMeshingData>> {
    let mut entity_meshing_entries = HashMap::new();
    if padded.block_entities.is_empty() {
        return entity_meshing_entries;
    }

    let mut resolved_cache: HashMap<(&str, &mtk_model::BlockEntityData), Arc<PaletteMeshingData>> =
        HashMap::new();

    for (&local_idx, be) in &padded.block_entities {
        // Shelf host blocks use their normal resource-pack blockstate model; displayed items are
        // emitted additively by `emit_section_shelf_items`.
        if matches!(be, mtk_model::BlockEntityData::Shelf { .. }) {
            continue;
        }
        // TransformedBlocks containers (e.g. `yuushya:showblock`) define geometry solely via
        // transformed child layers; suppress host-cube fallback.
        if matches!(be, mtk_model::BlockEntityData::TransformedBlocks { .. }) {
            entity_meshing_entries.insert(local_idx, Arc::new(PaletteMeshingData::Empty));
            continue;
        }
        let lx = (local_idx >> 8) as usize;
        let ly = ((local_idx >> 4) & 15) as usize;
        let lz = (local_idx & 15) as usize;
        let px = lx + 1;
        let py = ly + 1;
        let pz = lz + 1;
        let pal_idx = padded.get_padded_idx(px, py, pz) as usize;
        if pal_idx < padded.palette.len() {
            let state_str = padded.palette[pal_idx].as_str();
            if let Some(cached) = resolved_cache.get(&(state_str, be)) {
                entity_meshing_entries.insert(local_idx, Arc::clone(cached));
                continue;
            }

            let baked = mtk_model::BuiltinModelRegistry::bake_block_entity(state_str, Some(be));
            if let Some(baked_model) = baked {
                let source = ModelSource::Single(&baked_model);
                let m_data = Arc::new(resolve_palette_meshing_data_for_state(
                    state_str, &source, config,
                ));
                resolved_cache.insert((state_str, be), Arc::clone(&m_data));
                entity_meshing_entries.insert(local_idx, m_data);
            }
        }
    }
    entity_meshing_entries
}
