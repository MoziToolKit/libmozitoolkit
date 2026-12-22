use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use glam::IVec3;
use mtk_voxel::{MesherConfig, VoxelWorld};
use mtk_voxel_storage::VoxelStorage;

use super::BenchWorldArgs;

/// Parses `min_x,min_y,min_z,max_x,max_y,max_z` into an inclusive `(min, max)` block box.
fn parse_bounds(raw: &str) -> Result<(IVec3, IVec3), Box<dyn std::error::Error>> {
    let values: Vec<i32> = raw
        .split(',')
        .map(|part| part.trim().parse::<i32>())
        .collect::<Result<_, _>>()
        .map_err(|error| format!("invalid --bounds '{raw}': {error}"))?;
    if values.len() != 6 {
        return Err(format!(
            "--bounds needs 6 comma-separated integers, got {}",
            values.len()
        )
        .into());
    }
    Ok((
        IVec3::new(values[0], values[1], values[2]),
        IVec3::new(values[3], values[4], values[5]),
    ))
}

pub(super) fn run_bench_world(args: BenchWorldArgs) -> Result<(), Box<dyn std::error::Error>> {
    println!("============================================================");
    println!(" MoziToolKit - Real World Meshing Benchmark");
    println!(" cache      : {:?}", args.cache);
    println!(" save       : {:?}", args.save);
    println!("============================================================");

    // 1. Open the real asset cache. Every payload is used exactly as the host uses it.
    let reader = mtk_package::AssetCacheReader::open(&args.cache)?;
    let manifest = reader.manifest()?;
    let contents = reader.contents();

    let asset_start = Instant::now();
    let models = contents.models()?.ok_or(
        "asset cache has no baked model database; refusing to benchmark the fallback-cube path",
    )?;
    let atlas = contents.atlas_mapping()?;
    let biome_resolver = contents.biome_resolver()?;
    let colormaps = contents.colormaps()?;
    let ctm_solver = if args.no_ctm {
        None
    } else {
        contents.ctm_solver()?
    };
    let banner_baker = reader.load_banner_baker()?;
    let asset_ms = asset_start.elapsed().as_secs_f64() * 1000.0;

    println!(
        " manifest   : fmt={} packs={} models={} atlas_chunks={}",
        manifest.format_version, manifest.pack_count, manifest.baked_models, manifest.atlas_chunks
    );
    println!(
        " assets     : {:.0} ms (models={} atlas={} biome={} colormaps={} ctm={})",
        asset_ms,
        models.len(),
        atlas.is_some(),
        biome_resolver.is_some(),
        colormaps.is_some(),
        ctm_solver.is_some()
    );

    // 2. Load the save selection.
    let (min, max) = parse_bounds(&args.bounds)?;
    let mut storage = VoxelStorage::new();
    let load_start = Instant::now();
    let section_count = mtk_save::SaveLoader::load_box_into_storage(
        &args.save,
        &args.dimension,
        min,
        max,
        &mut storage,
    )?;
    let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;
    println!(
        " load       : {:.1} ms ({} sections, bounds {:?}..{:?})",
        load_ms, section_count, min, max
    );

    // 3. Mesh it with the same config the addon builds.
    let mut config = MesherConfig {
        enable_ao: true,
        mesh_fluids: true,
        weld_mode: if args.no_weld {
            mtk_voxel_storage::WeldMode::None
        } else {
            mtk_voxel_storage::WeldMode::Manifold
        },
        origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
        ctm_solver: ctm_solver.map(Arc::new),
        atlas_address_map: atlas.map(Arc::new),
        biome_resolver: biome_resolver.map(Arc::new),
        colormaps,
        ..MesherConfig::default()
    };
    config.selection_bounds = Some((
        [min.x, min.y, min.z],
        [max.x - min.x + 1, max.y - min.y + 1, max.z - min.z + 1],
    ));

    let mut world = VoxelWorld::from_storage(storage, Some(config), None, Some(Arc::new(models)));
    world.num_threads = args.threads;
    let mut textures = mtk_block_entity_textures::BlockEntityTextures::default();
    textures.set_banner_baker(banner_baker);
    world.set_block_entity_textures(Some(Box::new(textures)));

    println!();
    println!(
        " {:<9} {:>10} {:>10} {:>12} {:>10} {:>10} {:>10}",
        "iteration", "total ms", "quads", "quads/s", "extract", "meshing", "assemble"
    );

    let mut runs: Vec<serde_json::Value> = Vec::with_capacity(args.iterations);
    let mut best_ms = f64::MAX;
    let mut best_quads = 0usize;

    for iteration in 0..args.iterations.max(1) {
        let started = Instant::now();
        let mesh = world.rebuild_all()?;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let quads = mesh.quad_count();
        let verts = mesh.vertex_count();

        let mut stage_ms: HashMap<String, f64> = HashMap::new();
        let mut stages_json = Vec::new();
        if let Some(profile) = world.last_profile.as_ref() {
            for stage in &profile.stages {
                let name = stage.name.to_string();
                let ms = stage.duration_us as f64 / 1000.0;
                stage_ms.insert(name.clone(), ms);
                stages_json.push(serde_json::json!({
                    "name": name,
                    "category": stage.category,
                    "depth": stage.depth,
                    "ms": ms,
                    "items": stage.items_count,
                }));
            }
        }

        println!(
            " {:<9} {:>10.1} {:>10} {:>12.0} {:>10.1} {:>10.1} {:>10.1}",
            iteration,
            elapsed_ms,
            quads,
            quads as f64 / (elapsed_ms / 1000.0),
            stage_ms.get("extract_padded").copied().unwrap_or(0.0),
            stage_ms.get("parallel_meshing").copied().unwrap_or(0.0),
            stage_ms.get("assemble").copied().unwrap_or(0.0),
        );

        if elapsed_ms < best_ms {
            best_ms = elapsed_ms;
            best_quads = quads;
        }

        runs.push(serde_json::json!({
            "iteration": iteration,
            "total_ms": elapsed_ms,
            "quads": quads,
            "verts": verts,
            "quads_per_sec": quads as f64 / (elapsed_ms / 1000.0),
            "stages": stages_json,
        }));
    }

    println!();
    println!(
        " best       : {:.1} ms -> {:.0} quads/s ({})",
        best_ms,
        best_quads as f64 / (best_ms / 1000.0),
        match (args.no_ctm, args.no_weld) {
            (true, true) => "no CTM, no weld",
            (true, false) => "no CTM",
            (false, true) => "no weld",
            (false, false) => "CTM on",
        }
    );
    println!(
        " note       : 'best' excludes save I/O ({:.1} ms) and host injection.",
        load_ms
    );

    if args.json {
        let payload = serde_json::json!({
            "cache": args.cache,
            "save": args.save,
            "dimension": args.dimension,
            "bounds": { "min": [min.x, min.y, min.z], "max": [max.x, max.y, max.z] },
            "manifest": {
                "format_version": manifest.format_version,
                "pack_count": manifest.pack_count,
                "baked_models": manifest.baked_models,
                "atlas_chunks": manifest.atlas_chunks,
            },
            "load_ms": load_ms,
            "runs": runs,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_bounds;
    use glam::IVec3;

    #[test]
    fn bounds_require_six_integers_in_min_max_order() {
        let (min, max) = parse_bounds("-64,-64,-64,512,320,512").expect("valid bounds");
        assert_eq!(min, IVec3::new(-64, -64, -64));
        assert_eq!(max, IVec3::new(512, 320, 512));
    }

    #[test]
    fn bounds_reject_wrong_arity_and_garbage() {
        assert!(parse_bounds("-64,-64,-64,512,320").is_err());
        assert!(parse_bounds("a,b,c,d,e,f").is_err());
        assert!(parse_bounds("").is_err());
    }
}
