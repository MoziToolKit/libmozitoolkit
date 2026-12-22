use mtk_voxel::{MesherConfig, VoxelWorld};
use mtk_voxel_storage::WeldMode;

#[test]
fn test_voxel_world_lifecycle_and_used_chunks() {
    let config = MesherConfig {
        weld_mode: WeldMode::Manifold,
        origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
        ..Default::default()
    };

    let mut world = VoxelWorld::new(Some(config), None, None);
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(0, 0, 0, "minecraft:stone", None);
    world.set_block(1, 0, 0, "minecraft:dirt", None);

    let mesh = world.rebuild_all().unwrap();
    assert!(!mesh.is_empty());
    assert!(mesh.vertex_count() > 0);

    // Initial used chunks (unit cubes default to chunk 0 without atlas)
    let used_chunks = world.used_chunk_ids();
    assert_eq!(used_chunks, &[0]);

    // Test incremental delta modification. (0,0,0) is a section corner, so the mesher's
    // 3x3x3 padded neighbourhood invalidates all 8 touching sections.
    world.set_block(0, 0, 0, "minecraft:air", None);
    let rebuilt = world.rebuild_dirty().unwrap();
    assert_eq!(rebuilt.len(), 8);

    let updated_mesh = world.get_world_mesh().unwrap();
    assert!(!updated_mesh.is_empty());

    // Verify used chunk IDs remain intact after incremental delta rebuild
    assert_eq!(world.used_chunk_ids(), &[0]);
}

#[test]
fn test_voxel_world_rebuild_with_progress() {
    use mtk_core::ProgressReport;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let mut world = VoxelWorld::new(None, None, None);
    world.set_bounds(0, 0, 0, 32, 16, 16);
    world.set_block(0, 0, 0, "minecraft:stone", None);
    world.set_block(16, 0, 0, "minecraft:stone", None);

    let progress_events = Arc::new(AtomicUsize::new(0));
    let pe_clone = Arc::clone(&progress_events);

    let cb = move |r: ProgressReport| {
        pe_clone.fetch_add(1, Ordering::SeqCst);
        assert!(r.current <= r.total);
    };

    let mesh = world.rebuild_all_with_progress(Some(&cb)).unwrap();
    assert!(!mesh.is_empty());
    // Should have reported progress for meshing and assembly
    assert!(progress_events.load(Ordering::SeqCst) >= 2);
}

#[test]
fn test_voxel_world_clear_cache_and_hot_reload() {
    let mut world = VoxelWorld::new(None, None, None);
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(0, 0, 0, "minecraft:stone", None);

    let mesh = world.rebuild_all().unwrap();
    assert!(!mesh.is_empty());
    assert!(world.get_world_mesh().is_some());
    assert!(!world.get_section_cache().is_empty());
    assert!(world.storage.dirty_sections.is_empty());

    // Clear cache
    world.clear_cache();
    assert!(world.get_world_mesh().is_none());
    assert!(world.get_section_cache().is_empty());
    assert!(world.used_chunk_ids().is_empty());
    assert!(!world.storage.dirty_sections.is_empty());

    // Incremental or full remesh rebuilds everything
    let rebuilt = world.rebuild_dirty().unwrap();
    assert_eq!(rebuilt.len(), 1);
    assert!(world.get_world_mesh().is_some());
    assert!(!world.get_section_cache().is_empty());

    // Hot reload assets also purges mesh cache
    world.hot_reload_assets(None, None, None);
    assert!(world.get_world_mesh().is_none());
    assert!(world.get_section_cache().is_empty());
    assert!(!world.storage.dirty_sections.is_empty());
}

#[test]
fn test_voxel_world_incremental_empty_section_removes_cache() {
    let mut world = VoxelWorld::new(None, None, None);
    world.set_bounds(0, 0, 0, 32, 16, 16);
    // Section 0 has 1 block, Section 1 has 1 block
    world.set_block(0, 0, 0, "minecraft:stone", None);
    world.set_block(16, 0, 0, "minecraft:stone", None);

    let mesh = world.rebuild_all().unwrap();
    assert!(!mesh.is_empty());
    assert_eq!(world.get_section_cache().len(), 2);

    // Completely empty Section 0 by setting to air
    world.set_block(0, 0, 0, "minecraft:air", None);
    assert!(world
        .storage
        .dirty_sections
        .contains(&glam::IVec3::new(0, 0, 0)));

    let rebuilt = world.rebuild_dirty().unwrap();
    // DeltaMesher must return Section 0 as empty MeshData
    assert!(rebuilt
        .iter()
        .any(|(coord, m)| *coord == glam::IVec3::new(0, 0, 0) && m.is_empty()));

    // Crucial check: section_mesh_cache must now ONLY contain Section 1 (Section 0 removed!)
    assert_eq!(world.get_section_cache().len(), 1);
    assert!(!world
        .get_section_cache()
        .contains_key(&glam::IVec3::new(0, 0, 0)));
    assert!(world
        .get_section_cache()
        .contains_key(&glam::IVec3::new(1, 0, 0)));

    // World mesh must only have geometry from Section 1 (welded cube = 8 vertices)
    let unified = world.get_world_mesh().unwrap();
    assert_eq!(unified.vertex_count(), 8);
}

fn canonical_vertex_positions(mesh: &mtk_core::MeshData) -> Vec<[u32; 3]> {
    let mut positions: Vec<[u32; 3]> = mesh
        .positions
        .iter()
        .map(|p| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()])
        .collect();
    positions.sort_unstable();
    positions
}

fn assert_no_duplicate_vertex_positions(mesh: &mtk_core::MeshData) {
    let mut seen = std::collections::HashSet::new();
    for p in &mesh.positions {
        let key = [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
        assert!(
            seen.insert(key),
            "duplicate vertex position survived assembly: {p:?}"
        );
    }
}

#[test]
fn test_incremental_rebuild_preserves_cross_section_seam_welding() {
    let config = MesherConfig {
        weld_mode: WeldMode::Manifold,
        origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
        ..Default::default()
    };

    let mut world = VoxelWorld::new(Some(config), None, None);
    world.set_bounds(0, 0, 0, 32, 16, 16);
    // Two cubes facing each other across the x = 16 Section seam. Their shared face is
    // culled, and the four rim vertices on the seam must be welded into one manifold.
    world.set_block(15, 0, 0, "minecraft:stone", None);
    world.set_block(16, 0, 0, "minecraft:stone", None);

    let full = world.rebuild_all().unwrap();
    assert_eq!(full.vertex_count(), 12);
    assert_eq!(full.face_count(), 10);
    assert_no_duplicate_vertex_positions(full);

    // An unrelated edit inside Section 0 forces the incremental (dirty) assembly path.
    // Local x = 0 touches the -X boundary, so the neighbour section is invalidated too.
    world.set_block(0, 5, 5, "minecraft:dirt", None);
    let rebuilt = world.rebuild_dirty().unwrap();
    assert_eq!(rebuilt.len(), 2);

    let incremental = world.get_world_mesh().unwrap().clone();
    // Two welded cubes (12) + one welded dirt cube (8).
    assert_eq!(incremental.vertex_count(), 20);
    assert_eq!(incremental.face_count(), 16);
    assert_no_duplicate_vertex_positions(&incremental);

    // Incremental assembly must agree with a from-scratch rebuild.
    let full_again = world.rebuild_all().unwrap().clone();
    assert_eq!(incremental.vertex_count(), full_again.vertex_count());
    assert_eq!(incremental.face_count(), full_again.face_count());
    assert_eq!(
        canonical_vertex_positions(&incremental),
        canonical_vertex_positions(&full_again)
    );
    assert_no_duplicate_vertex_positions(&full_again);
}

#[test]
fn test_incremental_seam_welding_with_unaligned_selection_bounds() {
    let config = MesherConfig {
        weld_mode: WeldMode::Manifold,
        origin_anchor: mtk_voxel_storage::OriginAnchor::BoundsBottomCenter,
        ..Default::default()
    };

    let mut world = VoxelWorld::new(Some(config), None, None);
    // Selection origin is not Section-aligned: the origin-centering offset is fractional
    // relative to the 16-block Section grid, so the seam predicate must still find x = 16.
    world.set_bounds(5, 64, 5, 32, 16, 16);
    world.set_block(15, 64, 5, "minecraft:stone", None);
    world.set_block(16, 64, 5, "minecraft:stone", None);

    let full = world.rebuild_all().unwrap();
    assert_eq!(full.vertex_count(), 12);
    assert_no_duplicate_vertex_positions(full);

    world.set_block(5, 70, 10, "minecraft:dirt", None);
    world.rebuild_dirty().unwrap();
    let incremental = world.get_world_mesh().unwrap();
    assert_eq!(incremental.vertex_count(), 20);
    assert_no_duplicate_vertex_positions(incremental);
}

#[test]
#[cfg(feature = "serde")]
fn test_voxel_world_manifest_export_import() {
    let mut world = VoxelWorld::new(None, None, None);
    world.set_bounds(0, 0, 0, 16, 16, 16);
    world.set_block(0, 0, 0, "minecraft:stone", None);
    world.rebuild_all().unwrap();

    let meta = world.export_manifest_metadata();
    assert_eq!(meta["size_x"], 16);

    let mut restored = VoxelWorld::new(None, None, None);
    assert!(restored.import_manifest_metadata(&meta));
    let (min_x, _, _, sz_x, _, _) = restored.storage.get_bounds();
    assert_eq!(min_x, 0);
    assert_eq!(sz_x, 16);
}

#[test]
fn test_rebuild_world_empty_mesh_does_not_panic() {
    let mut world = VoxelWorld::new(None, None, None);
    // World is completely empty (no sections or blocks)
    let res = world.rebuild_all();
    assert!(res.is_ok());
    let mesh = res.unwrap();
    assert_eq!(mesh.vertex_count(), 0);
    assert_eq!(mesh.triangle_count(), 0);

    // Rebuild with progress callback
    let res_cb = world.rebuild_all_with_progress(None);
    assert!(res_cb.is_ok());
}

/// End-to-end proof for biome-only edits: the rebuilt mesh must carry a different tint.
///
/// `set_block` reports "unchanged" when the blockstate is identical, so this only works if
/// the biome write itself marks the section dirty (V-04) and the mesher samples the new biome.
#[test]
fn biome_only_change_updates_the_baked_tint() {
    use mtk_core::attribute_constants::ATTR_BIOME_TINT_COLOR;
    use mtk_core::AttributeData;

    fn tint_of(mesh: &mtk_core::MeshData) -> Vec<[f32; 4]> {
        match &mesh
            .get_custom_attribute(ATTR_BIOME_TINT_COLOR)
            .expect("biome tint corner attribute")
            .data
        {
            AttributeData::Float4(values) => values.clone(),
            other => panic!("expected Float4 tint data, got {other:?}"),
        }
    }

    let mut world = VoxelWorld::new(None, None, None);
    world.set_bounds(0, 0, 0, 16, 16, 16);
    // Blockstate identical in both calls; only the biome differs.
    world.set_block(4, 0, 4, "minecraft:grass_block", Some("minecraft:plains"));
    let before = tint_of(world.rebuild_all().unwrap());

    let changed = world.set_block(4, 0, 4, "minecraft:grass_block", Some("minecraft:desert"));
    assert!(!changed, "blockstate did not change");

    let rebuilt = world.rebuild_dirty().unwrap();
    assert!(
        !rebuilt.is_empty(),
        "a biome-only edit must trigger an incremental remesh"
    );

    let after = tint_of(world.get_world_mesh().unwrap());
    assert_eq!(before.len(), after.len(), "tint buffer size must match");
    assert_ne!(
        before, after,
        "desert tint must differ from plains tint for a grass block"
    );
}

/// End-to-end proof for diagonal-neighbour invalidation (V-05).
///
/// A block at `(15,0,15)` shades its top face from the cells around `(16,1,16)`, which live in
/// the *diagonal* section `(1,0,1)`. Editing that cell must remesh section `(0,0,0)`; before
/// the fix only the six orthogonal neighbours were invalidated and the AO stayed stale.
#[test]
fn diagonal_edit_updates_neighbour_section_ao() {
    use mtk_core::{AttributeData, MeshData};

    fn ao_of(world: &mut VoxelWorld, coord: glam::IVec3) -> Vec<f32> {
        let rebuild = world.rebuild_dirty().unwrap();
        let rebuilt = rebuild
            .iter()
            .find(|(c, _)| *c == coord)
            .map(|(_, mesh)| mesh.clone())
            .or_else(|| world.get_section_cache().get(&coord).map(|m| (**m).clone()));
        let mesh: MeshData = rebuilt.expect("section must have a cached mesh");
        match &mesh
            .get_custom_attribute(mtk_core::attribute_constants::ATTR_AO)
            .expect("ao attribute")
            .data
        {
            AttributeData::Float(values) => values.clone(),
            other => panic!("expected Float ao data, got {other:?}"),
        }
    }

    let mut world = VoxelWorld::new(None, None, None);
    world.set_bounds(0, 0, 0, 32, 16, 32);

    // Shaded block in section (0,0,0), touching the (+X,+Z) section corner.
    world.set_block(15, 0, 15, "minecraft:stone", None);
    world.rebuild_all().unwrap();
    let before = ao_of(&mut world, glam::IVec3::new(0, 0, 0));
    assert!(
        before.iter().all(|value| (*value - 1.0).abs() < 1e-5),
        "an isolated block starts fully lit, got {before:?}"
    );

    // Occluder in the diagonal section (1,0,1) touching the same corner.
    world.set_block(16, 1, 16, "minecraft:stone", None);

    let rebuilt = world.rebuild_dirty().unwrap();
    assert!(
        rebuilt
            .iter()
            .any(|(coord, _)| *coord == glam::IVec3::new(0, 0, 0)),
        "section (0,0,0) must be rebuilt after a diagonal edit, got {:?}",
        rebuilt.iter().map(|(c, _)| *c).collect::<Vec<_>>()
    );

    let after = ao_of(&mut world, glam::IVec3::new(0, 0, 0));
    assert_ne!(
        before, after,
        "diagonal occluder must darken the neighbour section's corner AO"
    );
    assert!(
        after.iter().any(|value| *value < 1.0),
        "at least one corner must be shaded, got {after:?}"
    );
}

#[test]
fn test_per_vertex_weld_mode_preserves_normals_and_welds_coplanar_seams() {
    use glam::Vec3;

    let config = MesherConfig {
        weld_mode: WeldMode::PerVertex,
        origin_anchor: mtk_voxel_storage::OriginAnchor::WORLD_ORIGIN,
        ..Default::default()
    };

    let mut world = VoxelWorld::new(Some(config), None, None);
    world.set_bounds(0, 0, 0, 32, 16, 16);
    world.set_block(15, 0, 0, "minecraft:stone", None);
    world.set_block(16, 0, 0, "minecraft:stone", None);

    let mesh = world.rebuild_all().unwrap();
    // 10 exposed faces: 8 corners welded by (pos, normal) -> 4 * 6 + 4 * 2 = 32 vertices
    // (vs 12 in Manifold or 40 in None).
    assert_eq!(mesh.face_count(), 10);
    assert_eq!(mesh.vertex_count(), 32);

    let quads = mesh.reconstruct_quad_indices();
    for q in quads.as_chunks::<4>().0 {
        let p0 = Vec3::from_slice(&mesh.positions[q[0] as usize]);
        let p1 = Vec3::from_slice(&mesh.positions[q[1] as usize]);
        let p2 = Vec3::from_slice(&mesh.positions[q[2] as usize]);
        let geom_n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        for &vi in q {
            let n = Vec3::from_slice(&mesh.normals[vi as usize]);
            assert!(
                geom_n.dot(n) > 0.99,
                "vertex {vi} normal {n:?} disagrees with quad geometric normal {geom_n:?}"
            );
        }
    }
}

#[test]
fn test_fixed_world_anchor_preserves_section_cache_on_bounds_resize() {
    use glam::IVec3;
    use mtk_voxel_storage::OriginAnchor;
    use std::sync::Arc;

    let anchor = [10.0, 64.0, 20.0];
    let config = MesherConfig {
        origin_anchor: OriginAnchor::FixedWorld(anchor),
        ..Default::default()
    };

    let mut world = VoxelWorld::new(Some(config), None, None);
    world.set_bounds(0, 64, 0, 48, 16, 16);
    world.set_block(2, 64, 2, "minecraft:stone", None); // section (0, 4, 0)
    world.set_block(20, 64, 2, "minecraft:stone", None); // section (1, 4, 0)
    world.set_block(36, 64, 2, "minecraft:stone", None); // section (2, 4, 0)

    world.rebuild_all().unwrap();
    assert_eq!(world.resolved_origin_anchor(), anchor);
    assert_eq!(world.get_section_cache().len(), 3);

    let sec0_before = Arc::clone(world.get_section_cache().get(&IVec3::new(0, 4, 0)).unwrap());
    let sec1_before = Arc::clone(world.get_section_cache().get(&IVec3::new(1, 4, 0)).unwrap());
    let sec2_before = Arc::clone(world.get_section_cache().get(&IVec3::new(2, 4, 0)).unwrap());

    // 1. Expanding +X with a fixed anchor must preserve all cached sections with zero dirtying.
    assert!(world.set_bounds(0, 64, 0, 64, 16, 16));
    assert!(
        world.storage.dirty_sections.is_empty(),
        "Pure expansion under FixedWorld should not dirty existing sections: {:?}",
        world.storage.dirty_sections
    );
    assert!(Arc::ptr_eq(
        &sec0_before,
        world.get_section_cache().get(&IVec3::new(0, 4, 0)).unwrap()
    ));
    assert!(Arc::ptr_eq(
        &sec1_before,
        world.get_section_cache().get(&IVec3::new(1, 4, 0)).unwrap()
    ));
    assert!(Arc::ptr_eq(
        &sec2_before,
        world.get_section_cache().get(&IVec3::new(2, 4, 0)).unwrap()
    ));

    // 2. Shrinking +X to drop section (2, 4, 0) must keep interior section (0, 4, 0) cached
    //    and report region (2, 0) as removed (None) on incremental region rebuild.
    assert!(world.set_bounds(0, 64, 0, 32, 16, 16));
    assert!(
        !world.storage.dirty_sections.contains(&IVec3::new(0, 4, 0)),
        "Interior section (0, 4, 0) must stay clean when only +X shrinks"
    );
    assert!(
        world.storage.dirty_sections.contains(&IVec3::new(2, 4, 0)),
        "Pruned section (2, 4, 0) must be marked dirty so region rebuild evicts it"
    );

    let updated = world.rebuild_dirty_regions(1).unwrap();
    assert!(
        updated
            .iter()
            .any(|((rx, rz), mesh)| *rx == 2 && *rz == 0 && mesh.is_none()),
        "Pruned region (2, 0) must emit None: {:?}",
        updated
            .iter()
            .map(|(k, v)| (*k, v.is_some()))
            .collect::<Vec<_>>()
    );
    assert!(Arc::ptr_eq(
        &sec0_before,
        world.get_section_cache().get(&IVec3::new(0, 4, 0)).unwrap()
    ));
    assert!(!world.get_section_cache().contains_key(&IVec3::new(2, 4, 0)));

    // 3. Updating to a different anchor invalidates the cache; setting the same anchor is a no-op.
    assert!(!world.set_origin_anchor(OriginAnchor::FixedWorld(anchor)));
    assert_eq!(world.get_section_cache().len(), 2);
    assert!(world.set_origin_anchor(OriginAnchor::WORLD_ORIGIN));
    assert!(world.get_section_cache().is_empty());
    assert_eq!(world.resolved_origin_anchor(), [0.0, 0.0, 0.0]);
}
