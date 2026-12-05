use super::container::VoxelStorage;
use glam::IVec3;

#[test]
fn biome_only_change_still_marks_the_section_dirty() {
    let mut storage = VoxelStorage::new();
    storage.set_block(3, 64, 3, "minecraft:grass_block", Some("minecraft:plains"));
    storage.clear_dirty_sections();

    // Same blockstate, different biome: the baked tint changes, so the section must be
    // remeshed even though `set_local` reports "unchanged".
    let changed = storage.set_block(3, 64, 3, "minecraft:grass_block", Some("minecraft:desert"));

    assert!(!changed, "blockstate is identical");
    assert_eq!(storage.get_biome(3, 64, 3), "minecraft:desert");
    assert!(
        storage.dirty_sections.contains(&IVec3::new(0, 4, 0)),
        "biome-only edit must dirty the section, got {:?}",
        storage.dirty_sections
    );
}

#[test]
fn corner_edit_dirties_every_diagonal_neighbour() {
    let mut storage = VoxelStorage::new();
    // Local (0,0,0) of section (1,1,1) sits on the shared corner of 8 sections: the
    // mesher samples all of them through the 18^3 padded array.
    storage.set_block(16, 16, 16, "minecraft:stone", None);
    storage.clear_dirty_sections();

    storage.set_block(16, 16, 16, "minecraft:dirt", None);

    let expected: Vec<IVec3> = (-1..=0)
        .flat_map(|dx| {
            (-1..=0).flat_map(move |dy| (-1..=0).map(move |dz| IVec3::new(1 + dx, 1 + dy, 1 + dz)))
        })
        .filter(|c| *c != IVec3::new(1, 1, 1))
        .collect();

    assert_eq!(expected.len(), 7);
    for coord in expected {
        assert!(
            storage.dirty_sections.contains(&coord),
            "corner edit must dirty neighbour {coord:?}, got {:?}",
            storage.dirty_sections
        );
    }
}
