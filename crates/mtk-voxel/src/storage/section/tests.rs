use super::*;

#[test]
fn test_section_storage_basic() {
    let mut sec = SectionStorage::new(IVec3::new(0, 0, 0));
    assert!(sec.is_empty());

    sec.set_local(0, 0, 0, "minecraft:stone");
    assert!(!sec.is_empty());
    assert_eq!(sec.get_local_state(0, 0, 0), "minecraft:stone");

    sec.set_local(0, 0, 0, "minecraft:air");
    assert!(sec.is_empty());
    assert_eq!(sec.get_local_state(0, 0, 0), "minecraft:air");
}

#[test]
fn test_extract_canonical_state() {
    assert_eq!(extract_canonical_state_str(""), "minecraft:air");
    assert_eq!(
        extract_canonical_state_str("minecraft:cave_air"),
        "minecraft:air"
    );
    assert_eq!(
        extract_canonical_state_str("minecraft:stone"),
        "minecraft:stone"
    );
    assert_eq!(
        extract_canonical_state_str("{\"state\":\"minecraft:dirt\"}"),
        "minecraft:dirt"
    );
}

#[test]
fn test_padded_array_construction() {
    let mut sec = SectionStorage::new(IVec3::new(1, 2, 3));
    sec.set_local(0, 0, 0, "minecraft:diamond_block");

    let padded = sec.build_padded_array(|lx, ly, lz| {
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
