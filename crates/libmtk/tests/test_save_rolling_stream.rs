#![cfg(all(feature = "save", feature = "zip"))]

//! Parity and rolling-context verification for `libmtk::start_save_region_stream`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use glam::IVec3;
use libmtk::{precompile_all_assets, start_save_region_stream, PrecompileConfig, SaveMeshRequest};
use mtk_package::AssetBundle;
use mtk_resource::{DirectoryPack, ResourcePackStack, ZipPack};
use mtk_save::SaveLoader;
use mtk_testkit::save_world;
use mtk_voxel::{MesherConfig, VoxelWorld};
use mtk_voxel_storage::VoxelStorage;

fn precompile_test_cache_from_assets() -> Option<PathBuf> {
    let mut stack = ResourcePackStack::new();
    let mut has_base = false;
    if let Some(jar) = mtk_testkit::fabric_jar() {
        if let Ok(pack) = ZipPack::from_file("VanillaJar", &jar) {
            stack.push_pack(Box::new(pack));
            has_base = true;
        }
    } else if let Some(dir) = mtk_testkit::real_assets_root() {
        stack.push_pack(Box::new(DirectoryPack::new("Vanilla", &dir)));
        has_base = true;
    }
    if !has_base {
        return None;
    }
    if let Some(rp) = mtk_testkit::resource_pack_zip() {
        if let Ok(pack) = ZipPack::from_file("CompanionPack", &rp) {
            stack.push_pack(Box::new(pack));
        }
    }

    let out_dir =
        std::env::temp_dir().join(format!("mtk_rolling_stream_cache_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).ok()?;

    let cfg = PrecompileConfig {
        atlas_category: "blocks".to_string(),
        ..Default::default()
    };
    let res = precompile_all_assets(&stack, &out_dir, &cfg).ok()?;
    Some(PathBuf::from(res.package_path))
}

fn find_ci_cache_package() -> Option<PathBuf> {
    static TEST_CACHE_PKG: OnceLock<Option<PathBuf>> = OnceLock::new();

    let mut candidate_dirs = Vec::new();
    if let Ok(dir) = std::env::var("MOZI_CACHE_DIR") {
        candidate_dirs.push(PathBuf::from(dir));
    }
    if let Ok(dir) = std::env::var("MTK_TEST_CACHE") {
        candidate_dirs.push(PathBuf::from(dir));
    }
    candidate_dirs
        .push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../MoziToolKit/.ci-cache"));

    for dir in candidate_dirs {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut pkgs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|entry| entry.path()))
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("mtkcache"))
                .collect();
            pkgs.sort();
            if let Some(valid) = pkgs.into_iter().find(|p| {
                mtk_package::PackageManifest::read_from_package(p)
                    .is_some_and(|m| m.format_version == mtk_package::ASSET_CACHE_FORMAT_VERSION)
            }) {
                return Some(valid);
            }
        }
    }

    TEST_CACHE_PKG
        .get_or_init(precompile_test_cache_from_assets)
        .clone()
}

fn assert_save_stream_parity(region_chunks: i32) {
    let Some(world_dir) = save_world() else {
        mtk_testkit::skip("no Minecraft save world available (set MTK_TEST_SAVE)");
        return;
    };
    let Some(cache_pkg) = find_ci_cache_package() else {
        mtk_testkit::skip("no precompiled .mtkcache available (set MOZI_CACHE_DIR)");
        return;
    };

    let bundle = AssetBundle::open(&cache_pkg).expect("open .mtkcache bundle");
    let model_db = bundle.models.clone().expect("models in cache bundle");
    let atlas_map = std::sync::Arc::new(
        bundle
            .atlas_mapping
            .clone()
            .expect("atlas_mapping in cache bundle"),
    );

    let cfg = MesherConfig {
        atlas_address_map: Some(atlas_map),
        origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
        enable_ao: true,
        mesh_fluids: true,
        ..Default::default()
    };

    let min_coord = IVec3::new(-32, 32, -32);
    let max_coord = IVec3::new(31, 95, 31); // 4x4 chunks (-2..=1, -2..=1)

    // Reference: monolithic full-world VoxelStorage -> VoxelWorld::rebuild_sections_only -> assemble_region
    let target_data_version = bundle.manifest().base_world_version.map(|v| v as i32);
    let mut ref_storage = VoxelStorage::new();
    SaveLoader::load_box_into_storage_with_progress(
        &world_dir,
        "overworld",
        min_coord,
        max_coord,
        &mut ref_storage,
        target_data_version,
        None,
    )
    .expect("reference SaveLoader::load_box_into_storage");

    let mut ref_world = VoxelWorld::from_storage(
        ref_storage,
        Some(cfg.clone()),
        Some(mtk_cull::FaceCuller::default()),
        Some(model_db.clone()),
    );
    ref_world
        .rebuild_sections_only(None)
        .expect("reference rebuild_sections_only");
    let ref_coords = ref_world
        .active_regions(region_chunks, Some((0, 0)))
        .expect("active_regions");
    let mut ref_regions = HashMap::new();
    for (rx, rz) in ref_coords {
        let mesh = ref_world
            .assemble_region(rx, rz, region_chunks)
            .expect("assemble_region");
        let cloud = ref_world
            .extract_region_point_cloud(rx, rz, region_chunks)
            .expect("extract_region_point_cloud");
        if mesh.is_some() || !cloud.is_empty() {
            ref_regions.insert((rx, rz), (mesh, cloud));
        }
    }

    // Rolling context save region stream
    let stream = start_save_region_stream(
        SaveMeshRequest {
            world_dir: &world_dir,
            dimension: "overworld",
            min_coord,
            max_coord,
            config: Some(cfg),
            culler: Some(mtk_cull::FaceCuller::default()),
            model_db: Some(model_db),
            num_threads: None,
            skin_cache_dir: None,
            cache_package_path: Some(&cache_pkg),
            force: true,
            progress: None,
            block_entity_textures: None,
            expected_content_hash: None,
            existing_region_hashes: None,
        },
        region_chunks,
        Some((0, 0)),
        true,
        4,
    )
    .expect("start_save_region_stream");

    let (items, timed_out) = stream.task.drain_all(120_000);
    assert!(!timed_out, "rolling save stream must finish within timeout");
    assert!(
        stream.task.error().is_none(),
        "rolling save stream error: {:?}",
        stream.task.error()
    );

    let mut rolling_regions = HashMap::new();
    for item in items {
        if item.mesh.is_some() || item.point_cloud.as_ref().is_some_and(|c| !c.is_empty()) {
            rolling_regions.insert(item.coord, (item.mesh, item.point_cloud));
        }
    }

    assert_eq!(
        rolling_regions.len(),
        ref_regions.len(),
        "non-empty region count mismatch for region_chunks={region_chunks}"
    );

    for (coord, (ref_mesh, ref_cloud)) in &ref_regions {
        let (roll_mesh, roll_cloud) = rolling_regions
            .get(coord)
            .unwrap_or_else(|| panic!("missing rolled region {coord:?}"));

        match (ref_mesh, roll_mesh) {
            (Some(rm), Some(lm)) => {
                assert_eq!(
                    lm.positions.len(),
                    rm.positions.len(),
                    "vertex count mismatch at region {coord:?}"
                );
                assert_eq!(
                    lm.indices.len(),
                    rm.indices.len(),
                    "index count mismatch at region {coord:?}"
                );
                assert_eq!(
                    lm.positions, rm.positions,
                    "positions mismatch at {coord:?}"
                );
                assert_eq!(lm.normals, rm.normals, "normals mismatch at {coord:?}");
                assert_eq!(lm.uvs, rm.uvs, "uvs mismatch at {coord:?}");
                assert_eq!(lm.colors, rm.colors, "colors mismatch at {coord:?}");
                assert_eq!(lm.indices, rm.indices, "indices mismatch at {coord:?}");
            }
            (None, None) => {}
            _ => panic!("mesh presence mismatch at region {coord:?}"),
        }

        let rc_len = roll_cloud.as_ref().map_or(0, |c| c.len());
        assert_eq!(
            rc_len,
            ref_cloud.len(),
            "point cloud count mismatch at {coord:?}"
        );
    }
}

#[test]
fn test_rolling_save_region_stream_parity_rc1_and_rc2() {
    assert_save_stream_parity(1);
    assert_save_stream_parity(2);
}

#[test]
fn test_save_region_and_unified_hash_skip_optimization() {
    use std::sync::Arc;

    let Some(world_dir) = save_world() else {
        mtk_testkit::skip("test_save_region_and_unified_hash_skip_optimization: no sample save");
        return;
    };
    let Some(cache_pkg) = find_ci_cache_package() else {
        mtk_testkit::skip(
            "test_save_region_and_unified_hash_skip_optimization: no precompiled .mtkcache",
        );
        return;
    };

    let bundle = AssetBundle::open(&cache_pkg).expect("open .mtkcache bundle");
    let model_db = bundle.models.clone().expect("models in cache bundle");
    let atlas_map = Arc::new(
        bundle
            .atlas_mapping
            .clone()
            .expect("atlas_mapping in cache bundle"),
    );

    let base_cfg = MesherConfig {
        coordinate_system: mtk_voxel_storage::CoordinateSystem::ZUpRightHanded,
        origin_anchor: mtk_voxel_storage::OriginAnchor::FixedWorld([0.0, 0.0, 0.0]),
        weld_mode: mtk_voxel_storage::WeldMode::Manifold,
        enable_ao: true,
        mesh_fluids: true,
        atlas_address_map: Some(atlas_map),
        ..Default::default()
    };

    // 1. Initial region stream across 3x1 chunks (cx=0..2, cz=0) with region_chunks=1
    let min_init = IVec3::new(0, 0, 0);
    let max_init = IVec3::new(47, 80, 15);
    let stream1 = start_save_region_stream(
        SaveMeshRequest {
            world_dir: &world_dir,
            dimension: "overworld",
            min_coord: min_init,
            max_coord: max_init,
            config: Some(base_cfg.clone()),
            culler: Some(mtk_cull::FaceCuller::default()),
            model_db: Some(Arc::clone(&model_db)),
            num_threads: None,
            skin_cache_dir: None,
            cache_package_path: Some(&cache_pkg),
            force: true,
            progress: None,
            block_entity_textures: None,
            expected_content_hash: None,
            existing_region_hashes: None,
        },
        1,
        None,
        true,
        4,
    )
    .expect("initial stream");
    let (items1, timed_out1) = stream1.task.drain_all(60_000);
    assert!(!timed_out1);
    assert!(stream1.skipped_regions.is_empty());
    assert_eq!(items1.len(), 3);
    assert_eq!(stream1.region_hashes.len(), 3);

    // 2. Identical refresh -> all 3 regions skipped immediately (0 built)
    let stream2 = start_save_region_stream(
        SaveMeshRequest {
            world_dir: &world_dir,
            dimension: "overworld",
            min_coord: min_init,
            max_coord: max_init,
            config: Some(base_cfg.clone()),
            culler: Some(mtk_cull::FaceCuller::default()),
            model_db: Some(Arc::clone(&model_db)),
            num_threads: None,
            skin_cache_dir: None,
            cache_package_path: Some(&cache_pkg),
            force: true,
            progress: None,
            block_entity_textures: None,
            expected_content_hash: None,
            existing_region_hashes: Some(stream1.region_hashes.clone()),
        },
        1,
        None,
        true,
        4,
    )
    .expect("noop refresh stream");
    assert_eq!(stream2.skipped_regions.len(), 3);
    assert_eq!(stream2.task.total_regions(), 0);
    assert!(stream2.task.is_finished());

    // 3. Expand +X to include cx=3 (max_x=63) with same FixedWorld anchor:
    //    interior (0,0) and (1,0) must be skipped; boundary (2,0) & new (3,0) must be built!
    let stream3 = start_save_region_stream(
        SaveMeshRequest {
            world_dir: &world_dir,
            dimension: "overworld",
            min_coord: min_init,
            max_coord: IVec3::new(63, 80, 15),
            config: Some(base_cfg.clone()),
            culler: Some(mtk_cull::FaceCuller::default()),
            model_db: Some(Arc::clone(&model_db)),
            num_threads: None,
            skin_cache_dir: None,
            cache_package_path: Some(&cache_pkg),
            force: true,
            progress: None,
            block_entity_textures: None,
            expected_content_hash: None,
            existing_region_hashes: Some(stream1.region_hashes.clone()),
        },
        1,
        None,
        true,
        4,
    )
    .expect("expanded stream");
    let (items3, timed_out3) = stream3.task.drain_all(60_000);
    assert!(!timed_out3);
    let skipped3: std::collections::BTreeSet<_> = stream3.skipped_regions.into_iter().collect();
    let built3: std::collections::BTreeSet<_> = items3.into_iter().map(|i| i.coord).collect();
    assert_eq!(
        skipped3,
        [(0, 0), (1, 0)].into_iter().collect(),
        "untouched interior regions must be skipped on +X expansion"
    );
    assert_eq!(
        built3,
        [(2, 0), (3, 0)].into_iter().collect(),
        "only boundary (2,0) and new (3,0) regions should rebuild"
    );

    // 4. Changing meshing option (enable_ao=false) must invalidate all hashes (0 skipped)
    let mut no_ao_cfg = base_cfg.clone();
    no_ao_cfg.enable_ao = false;
    let stream4 = start_save_region_stream(
        SaveMeshRequest {
            world_dir: &world_dir,
            dimension: "overworld",
            min_coord: min_init,
            max_coord: max_init,
            config: Some(no_ao_cfg),
            culler: Some(mtk_cull::FaceCuller::default()),
            model_db: Some(Arc::clone(&model_db)),
            num_threads: None,
            skin_cache_dir: None,
            cache_package_path: Some(&cache_pkg),
            force: true,
            progress: None,
            block_entity_textures: None,
            expected_content_hash: None,
            existing_region_hashes: Some(stream1.region_hashes.clone()),
        },
        1,
        None,
        true,
        4,
    )
    .expect("ao-changed stream");
    assert!(
        stream4.skipped_regions.is_empty(),
        "changing meshing config must invalidate cached region hashes"
    );
    let _ = stream4.task.drain_all(60_000);

    // 5. Unified single-mesh (`rc == 0`) hash-skip verification
    let mono1 = libmtk::load_and_mesh_save(SaveMeshRequest {
        world_dir: &world_dir,
        dimension: "overworld",
        min_coord: min_init,
        max_coord: max_init,
        config: Some(base_cfg.clone()),
        culler: Some(mtk_cull::FaceCuller::default()),
        model_db: Some(Arc::clone(&model_db)),
        num_threads: None,
        skin_cache_dir: None,
        cache_package_path: Some(&cache_pkg),
        force: true,
        progress: None,
        block_entity_textures: None,
        expected_content_hash: None,
        existing_region_hashes: None,
    })
    .expect("mono initial");
    assert!(!mono1.skipped);
    assert_ne!(mono1.content_hash, 0);

    let mono2 = libmtk::load_and_mesh_save(SaveMeshRequest {
        world_dir: &world_dir,
        dimension: "overworld",
        min_coord: min_init,
        max_coord: max_init,
        config: Some(base_cfg),
        culler: Some(mtk_cull::FaceCuller::default()),
        model_db: Some(model_db),
        num_threads: None,
        skin_cache_dir: None,
        cache_package_path: Some(&cache_pkg),
        force: true,
        progress: None,
        block_entity_textures: None,
        expected_content_hash: Some(mono1.content_hash),
        existing_region_hashes: None,
    })
    .expect("mono skipped");
    assert!(mono2.skipped, "identical unified refresh must skip meshing");
    assert_eq!(mono2.content_hash, mono1.content_hash);
    assert!(mono2.mesh.is_empty());
}
