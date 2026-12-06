use glam::IVec3;
use mtk_voxel::{build_section_padded_array, get_section_padded_array};
use mtk_voxel_storage::{SectionStorage, VoxelStorage};

#[test]
fn test_padded_array_construction() {
    let mut sec = SectionStorage::new(IVec3::new(1, 2, 3));
    sec.set_local(0, 0, 0, "minecraft:diamond_block");

    let padded = build_section_padded_array(&sec, |lx, ly, lz| {
        if lx == -1 && ly == 0 && lz == 0 {
            "minecraft:gold_block"
        } else {
            "minecraft:air"
        }
    });

    assert_eq!(padded.get_padded_state(1, 1, 1), "minecraft:diamond_block");
    assert_eq!(padded.get_padded_state(0, 1, 1), "minecraft:gold_block");
    assert_eq!(padded.get_padded_state(2, 2, 2), "minecraft:air");
}

#[test]
fn test_section_snapshot_3d_biome_padded_array() {
    let mut world = VoxelStorage::new();
    world.set_bounds(0, 0, 0, 16, 16, 16);

    let palette = vec!["minecraft:air".to_string(), "minecraft:stone".to_string()];
    let mut grid = vec![0u16; 4096];
    grid[0] = 1;

    let biome_palette = vec![
        "minecraft:taiga".to_string(),
        "minecraft:lush_caves".to_string(),
    ];
    let mut biome_indices = vec![0u16; 4096];
    for idx in 0..4096 {
        let rem = idx % (16 * 16);
        let ly = rem / 16;
        if ly < 8 {
            biome_indices[idx] = 1;
        } else {
            biome_indices[idx] = 0;
        }
    }

    world.set_section_snapshot(
        0,
        0,
        0,
        0,
        0,
        0,
        16,
        16,
        16,
        &palette,
        &grid,
        Some(&biome_palette),
        Some(&biome_indices),
    );

    let padded = get_section_padded_array(&world, IVec3::new(0, 0, 0));
    assert!(padded.biome_data.is_some());
    let cols = padded.biome_data.as_ref().unwrap();
    assert_eq!(
        cols.len(),
        1024,
        "PaddedArray with 3D biomes must have 1024 smoothed column entries"
    );
}
