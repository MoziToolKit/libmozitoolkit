use std::io::{Read, Seek};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use glam::IVec3;
use mtk_voxel_storage::SectionStorage;

use super::plan::BoxSelectionBounds;
use crate::entities::static_entity::parse_static_entities_from_chunk;
use crate::error::SaveError;
use crate::format::chunk::ChunkParser;
use crate::format::region::RegionFile;

/// One `.mca` file plus the chunk range of the selection that falls inside it.
pub(super) struct RegionPlan {
    pub(super) path: PathBuf,
    pub(super) xs: RangeInclusive<i32>,
    pub(super) zs: RangeInclusive<i32>,
}

pub(super) fn decode_region_file(
    plan: &RegionPlan,
    sel: &BoxSelectionBounds,
    target_data_version: i32,
) -> Result<Vec<(IVec3, SectionStorage)>, SaveError> {
    let mut region_file = match RegionFile::open(&plan.path) {
        Ok(region_file) => region_file,
        Err(_) => return Ok(Vec::new()),
    };
    decode_region_reader(
        &mut region_file,
        plan.xs.clone(),
        plan.zs.clone(),
        sel,
        target_data_version,
    )
}

pub(super) fn parse_and_clip_chunk_sections(
    decompressed: &[u8],
    sel: &BoxSelectionBounds,
    target_data_version: i32,
) -> Result<Vec<(IVec3, SectionStorage)>, SaveError> {
    let sections = ChunkParser::parse_chunk_to_target(
        decompressed,
        sel.min_sec_y,
        sel.max_sec_y,
        target_data_version,
    )?;

    let mut out = Vec::with_capacity(sections.len());
    for mut section in sections {
        if !section.block_entities.is_empty() {
            let sec_base_x = section.coord.x * 16;
            let sec_base_y = section.coord.y * 16;
            let sec_base_z = section.coord.z * 16;
            section.block_entities.retain(|&local_idx, _| {
                let lx = ((local_idx >> 8) & 15) as i32;
                let ly = ((local_idx >> 4) & 15) as i32;
                let lz = (local_idx & 15) as i32;
                let wx = sec_base_x + lx;
                let wy = sec_base_y + ly;
                let wz = sec_base_z + lz;
                wx >= sel.true_min.x
                    && wx <= sel.true_max.x
                    && wy >= sel.true_min.y
                    && wy <= sel.true_max.y
                    && wz >= sel.true_min.z
                    && wz <= sel.true_max.z
            });
        }

        out.push((section.coord, section));
    }
    Ok(out)
}

pub(super) fn parse_and_clip_chunk_static_entities(
    decompressed: &[u8],
    sel: &BoxSelectionBounds,
    target_data_version: i32,
) -> Result<Vec<mtk_model::StaticEntityData>, SaveError> {
    let mut found = Vec::new();
    for entity in parse_static_entities_from_chunk(decompressed, target_data_version)? {
        let [wx, wy, wz] = entity.block_pos;
        if wx >= sel.true_min.x
            && wx <= sel.true_max.x
            && wy >= sel.true_min.y
            && wy <= sel.true_max.y
            && wz >= sel.true_min.z
            && wz <= sel.true_max.z
        {
            found.push(entity);
        }
    }
    Ok(found)
}

pub(super) fn decode_region_reader<'a, R: Read + Seek>(
    region_file: &mut RegionFile<'a, R>,
    xs: RangeInclusive<i32>,
    zs: RangeInclusive<i32>,
    sel: &BoxSelectionBounds,
    target_data_version: i32,
) -> Result<Vec<(IVec3, SectionStorage)>, SaveError> {
    let mut out: Vec<(IVec3, SectionStorage)> = Vec::new();
    for cx in xs {
        for cz in zs.clone() {
            if !region_file.has_chunk(cx, cz) {
                continue;
            }

            let decompressed = match region_file.read_chunk_decompressed(cx, cz)? {
                Some(bytes) => bytes,
                None => continue,
            };

            out.extend(parse_and_clip_chunk_sections(
                &decompressed,
                sel,
                target_data_version,
            )?);
        }
    }

    Ok(out)
}

struct EntityRegionPlan {
    entities_mca: Option<PathBuf>,
    region_mca: Option<PathBuf>,
    xs: RangeInclusive<i32>,
    zs: RangeInclusive<i32>,
}

pub(super) fn load_static_entities_in_box(
    entities_dir: Option<&Path>,
    region_dir: &Path,
    sel: &BoxSelectionBounds,
    target_data_version: i32,
) -> Result<Vec<mtk_model::StaticEntityData>, SaveError> {
    let mut plans: Vec<EntityRegionPlan> = Vec::new();
    for rx in sel.min_reg_x..=sel.max_reg_x {
        for rz in sel.min_reg_z..=sel.max_reg_z {
            let filename = format!("r.{}.{}.mca", rx, rz);
            let entities_mca = entities_dir
                .map(|d| d.join(&filename))
                .filter(|p| p.exists());
            let region_mca = Some(region_dir.join(&filename)).filter(|p| p.exists());
            if entities_mca.is_some() || region_mca.is_some() {
                plans.push(EntityRegionPlan {
                    entities_mca,
                    region_mca,
                    xs: sel.region_chunk_range_x(rx),
                    zs: sel.region_chunk_range_z(rz),
                });
            }
        }
    }
    if plans.is_empty() {
        return Ok(Vec::new());
    }

    let decode_entities_region =
        |plan: &EntityRegionPlan| -> Result<Vec<mtk_model::StaticEntityData>, SaveError> {
            let mut entities_rf = plan
                .entities_mca
                .as_deref()
                .and_then(|p| RegionFile::open(p).ok());
            let mut region_rf = plan
                .region_mca
                .as_deref()
                .and_then(|p| RegionFile::open(p).ok());
            let mut found = Vec::new();
            for cx in plan.xs.clone() {
                for cz in plan.zs.clone() {
                    let decompressed = if let Some(ref mut erf) = entities_rf {
                        if erf.has_chunk(cx, cz) {
                            erf.read_chunk_decompressed(cx, cz)?
                        } else if let Some(ref mut rrf) = region_rf {
                            if rrf.has_chunk(cx, cz) {
                                rrf.read_chunk_decompressed(cx, cz)?
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else if let Some(ref mut rrf) = region_rf {
                        if rrf.has_chunk(cx, cz) {
                            rrf.read_chunk_decompressed(cx, cz)?
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    let Some(decompressed) = decompressed else {
                        continue;
                    };
                    found.extend(parse_and_clip_chunk_static_entities(
                        &decompressed,
                        sel,
                        target_data_version,
                    )?);
                }
            }
            Ok(found)
        };

    #[cfg(feature = "parallel")]
    let per_region: Result<Vec<Vec<mtk_model::StaticEntityData>>, SaveError> = {
        use rayon::prelude::*;
        mtk_core::threading::install(|| plans.par_iter().map(decode_entities_region).collect())
    };

    #[cfg(not(feature = "parallel"))]
    let per_region: Result<Vec<Vec<mtk_model::StaticEntityData>>, SaveError> =
        plans.iter().map(decode_entities_region).collect();

    Ok(per_region?.into_iter().flatten().collect())
}
