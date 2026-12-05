use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn test_resolve_dimension_region_dir_classic_and_modern() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "mtk_save_resolve_{}_{}",
        std::process::id(),
        unique
    ));
    let dim_nether = root.join("DIM-1/region");
    let dim_end = root.join("DIM1/region");
    std::fs::create_dir_all(&dim_nether).unwrap();
    std::fs::create_dir_all(&dim_end).unwrap();

    assert_eq!(
        SaveLoader::resolve_dimension_region_dir(&root, "the_nether"),
        Some(dim_nether.clone())
    );
    assert_eq!(
        SaveLoader::resolve_dimension_region_dir(&root, "minecraft:the_nether"),
        Some(dim_nether)
    );
    assert_eq!(
        SaveLoader::resolve_dimension_region_dir(&root, "the_end"),
        Some(dim_end)
    );

    let modern_nether = root.join("dimensions/minecraft/the_nether/region");
    std::fs::create_dir_all(&modern_nether).unwrap();
    assert_eq!(
        SaveLoader::resolve_dimension_region_dir(&root, "the_nether"),
        Some(modern_nether)
    );

    std::fs::remove_dir_all(&root).unwrap();
}
