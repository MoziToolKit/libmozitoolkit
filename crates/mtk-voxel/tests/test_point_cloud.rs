use glam::IVec3;
use mtk_cull::FaceCuller;
use mtk_voxel::{MesherConfig, ModelSource, SectionMesher};
use mtk_voxel_storage::{VoxelPointCloud, VoxelStorage};

#[test]
fn test_user_carving_via_point_cloud_deletion() {
    // 1. Create a 4x4x4 solid stone cube (64 blocks total)
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    for x in 0..4 {
        for y in 0..4 {
            for z in 0..4 {
                world.set_block(x, y, z, "minecraft:stone", Some("minecraft:plains"));
            }
        }
    }

    let culler = FaceCuller::default();
    let config = MesherConfig {
        enable_greedy_meshing: false,
        ..Default::default()
    };

    // 2. Initial meshing of the solid cube:
    // Outer boundary has 4*4 = 16 faces per direction * 6 directions = 96 quads (192 triangles)
    let padded = mtk_voxel::get_section_padded_array(&world, IVec3::new(0, 0, 0));
    let initial_mesh =
        SectionMesher::mesh_section(&padded, &culler, |_| ModelSource::None, &config);
    let initial_quad_count = initial_mesh.quad_count();
    assert_eq!(
        initial_quad_count, 96,
        "Initial 4x4x4 solid cube should only have 96 outer quads"
    );

    // 3. Extract unculled point cloud -> must have all 64 points
    let original_cloud = world.to_point_cloud(&config.to_transform());
    assert_eq!(original_cloud.len(), 64);

    // 4. Simulate user in Blender Edit Mode selecting and deleting internal blocks
    // User deletes a 2x2x2 cavity inside the cube: [1..=2, 1..=2, 1..=2] (8 blocks deleted)
    let mut modified_cloud = VoxelPointCloud::new();
    for i in 0..original_cloud.len() {
        let bx = original_cloud.block_x[i];
        let by = original_cloud.block_y[i];
        let bz = original_cloud.block_z[i];

        let in_cavity = (1..=2).contains(&bx) && (1..=2).contains(&by) && (1..=2).contains(&bz);
        if !in_cavity {
            modified_cloud.push(
                [
                    original_cloud.positions[i * 3],
                    original_cloud.positions[i * 3 + 1],
                    original_cloud.positions[i * 3 + 2],
                ],
                [bx, by, bz],
                original_cloud.state_at(i).unwrap().to_string(),
                original_cloud.biome_at(i).unwrap().to_string(),
                original_cloud.light_levels[i],
            );
        }
    }
    assert_eq!(modified_cloud.len(), 56, "64 - 8 = 56 blocks remain");

    // 5. Reconstruct VoxelStorage from modified point cloud and remesh
    let carved_world = VoxelStorage::from_point_cloud(&modified_cloud);
    assert_eq!(
        carved_world.get_block(1, 1, 1),
        "minecraft:air",
        "Deleted block is now air"
    );

    let carved_padded = mtk_voxel::get_section_padded_array(&carved_world, IVec3::new(0, 0, 0));
    let carved_mesh =
        SectionMesher::mesh_section(&carved_padded, &culler, |_| ModelSource::None, &config);

    // 6. Verify that carving out the 2x2x2 cavity exposed new internal cavity faces!
    // Internal cavity has 2*2 = 4 faces per direction * 6 directions = 24 new inner quads.
    // Total quads = 96 outer quads + 24 inner quads = 120 quads.
    assert_eq!(
        carved_mesh.quad_count(),
        120,
        "Mesh should now include both outer and carved inner cavity faces"
    );
    assert!(carved_mesh.quad_count() > initial_quad_count);
}
