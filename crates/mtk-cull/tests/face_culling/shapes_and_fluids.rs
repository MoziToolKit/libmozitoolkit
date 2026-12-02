use mtk_core::Direction;
use mtk_cull::{CullCategory, FaceCuller};

#[test]
fn test_double_slab_and_stairs_culling() {
    let culler = FaceCuller::default();
    let stone = culler.get_meta("minecraft:stone", None, None);
    let glass = culler.get_meta("minecraft:glass", None, None);
    let double_slab = culler.get_meta("minecraft:oak_slab[type=double]", None, None);
    let stairs_bottom =
        culler.get_meta("minecraft:oak_stairs[facing=north,half=bottom]", None, None);
    let stairs_top = culler.get_meta("minecraft:oak_stairs[facing=north,half=top]", None, None);

    // Double slab is solid cube
    assert_eq!(double_slab.category, CullCategory::SolidOpaque);
    assert!(double_slab.has_full_face(Direction::Up));
    assert!(double_slab.has_full_face(Direction::Down));

    // Double slab touching Stone: mutually culled
    assert!(!culler.should_render_face(
        &double_slab,
        Some(&stone),
        Direction::East,
        None,
        None,
        None
    ));
    assert!(!culler.should_render_face(
        &stone,
        Some(&double_slab),
        Direction::West,
        None,
        None,
        None
    ));

    // Double slab above Glass: Glass top face is culled (double slab bottom is full solid)
    assert!(!culler.should_render_face(
        &glass,
        Some(&double_slab),
        Direction::Up,
        None,
        None,
        None
    ));

    // Bottom stairs above Stone: stairs bottom is full solid, so Stone top face is culled
    assert!(!culler.should_render_face(
        &stone,
        Some(&stairs_bottom),
        Direction::Up,
        None,
        None,
        None
    ));

    // Top stairs above Stone: stairs bottom is not full, so Stone top face MUST render
    assert!(culler.should_render_face(&stone, Some(&stairs_top), Direction::Up, None, None, None));
}

#[test]
fn test_snow_layers_mutual_culling_at_same_height() {
    let culler = FaceCuller::default();
    let snow_a = culler.get_meta("minecraft:snow[layers=2]", None, None);
    let snow_b = culler.get_meta("minecraft:snow[layers=2]", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);

    // Snow A is at (0, 0, 0), Snow B is at (1, 0, 0).
    // A's East face touches B's West face. Both have height = 2/8 (0.25).
    // Touching side faces MUST be culled to eliminate internal double faces and SSS dark seams.
    assert!(!culler.should_render_face(&snow_a, Some(&snow_b), Direction::East, None, None, None));
    assert!(!culler.should_render_face(&snow_b, Some(&snow_a), Direction::West, None, None, None));

    // Snow top face towards air MUST render
    assert!(culler.should_render_face(&snow_a, None, Direction::Up, None, None, None));

    // Snow placed on stone: Snow bottom face is culled by stone's full top face
    assert!(!culler.should_render_face(&snow_a, Some(&stone), Direction::Down, None, None, None));
    // Underlying stone top face is also culled to allow seamless manifold welding
    assert!(!culler.should_render_face(&stone, Some(&snow_a), Direction::Up, None, None, None));
}

#[test]
fn test_snow_layers_different_heights() {
    let culler = FaceCuller::default();
    let snow_short = culler.get_meta("minecraft:snow[layers=2]", None, None);
    let snow_tall = culler.get_meta("minecraft:snow[layers=5]", None, None);

    // Short snow touching tall snow: short snow side (0.25) is 100% covered by tall snow (0.625) -> CULLED
    assert!(!culler.should_render_face(
        &snow_short,
        Some(&snow_tall),
        Direction::East,
        None,
        None,
        None
    ));
    // Tall snow facing short snow: remaining upper portion (0.25 to 0.625) is not occluded -> RENDERS
    assert!(culler.should_render_face(
        &snow_tall,
        Some(&snow_short),
        Direction::West,
        None,
        None,
        None
    ));
}

#[test]
fn test_iron_bars_cross_section_culling() {
    let culler = FaceCuller::default();
    let bar_west = culler.get_meta(
        "minecraft:iron_bars[east=true,west=false,north=false,south=false]",
        None,
        None,
    );
    let bar_east = culler.get_meta(
        "minecraft:iron_bars[east=false,west=true,north=false,south=false]",
        None,
        None,
    );

    // Touching cross-sections on X boundary (bar_west East vs bar_east West) must be culled
    assert!(!culler.should_render_face(
        &bar_west,
        Some(&bar_east),
        Direction::East,
        None,
        None,
        None
    ));
    assert!(!culler.should_render_face(
        &bar_east,
        Some(&bar_west),
        Direction::West,
        None,
        None,
        None
    ));

    // Unconnected direction retains render state against air
    assert!(culler.should_render_face(&bar_west, None, Direction::North, None, None, None));
}

#[test]
fn test_fence_cross_section_culling() {
    let culler = FaceCuller::default();
    let fence_west = culler.get_meta(
        "minecraft:oak_fence[east=true,west=false,north=false,south=false]",
        None,
        None,
    );
    let fence_east = culler.get_meta(
        "minecraft:oak_fence[east=false,west=true,north=false,south=false]",
        None,
        None,
    );

    // Touching cross-sections on X boundary (fence_west East vs fence_east West) must be culled
    assert!(!culler.should_render_face(
        &fence_west,
        Some(&fence_east),
        Direction::East,
        None,
        None,
        None
    ));
    assert!(!culler.should_render_face(
        &fence_east,
        Some(&fence_west),
        Direction::West,
        None,
        None,
        None
    ));
}

#[test]
fn test_culler_cache_eviction() {
    let culler = FaceCuller::default();
    for i in 0..FaceCuller::CACHE_CAPACITY {
        culler.get_meta(&format!("dummy:state_{}", i), None, None);
    }
    assert_eq!(culler.cache_len(), FaceCuller::CACHE_CAPACITY);

    // Getting a new state should evict oldest
    culler.get_meta("minecraft:emerald_block", None, None);
    assert_eq!(culler.cache_len(), FaceCuller::CACHE_CAPACITY);
}

#[test]
fn test_vegetation_and_transparent_culling() {
    let culler = FaceCuller::default();

    // 1. Kelp and Seagrass (canonical inherently submerged vanilla blocks)
    let kelp = culler.get_meta("minecraft:kelp[age=0]", None, None);
    let dry_kelp = culler.get_meta("minecraft:kelp[age=0,waterlogged=false]", None, None);
    let seagrass = culler.get_meta("minecraft:seagrass", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);
    let water = culler.get_meta("minecraft:water[level=0]", None, None);

    assert_eq!(kelp.category, CullCategory::NonOccluding);
    assert_eq!(seagrass.category, CullCategory::NonOccluding);
    assert!(kelp.is_waterlogged);
    assert!(seagrass.is_waterlogged);
    assert!(!dry_kelp.is_waterlogged);
    assert!(!kelp.has_full_face(Direction::Up));
    assert!(!kelp.has_full_face(Direction::Down));

    // Stone underneath kelp (direction Up from stone towards kelp): stone top face must RENDER
    assert!(culler.should_render_face(&stone, Some(&kelp), Direction::Up, None, None, None));
    // Stone underneath seagrass: stone top face must RENDER
    assert!(culler.should_render_face(&stone, Some(&seagrass), Direction::Up, None, None, None));

    // Water against waterlogged kelp: water boundary face skips rendering (culls) to avoid inner split walls
    assert!(!culler.should_render_face(&water, Some(&kelp), Direction::Down, None, None, None));
    // Water against waterlogged seagrass: water boundary face skips rendering (culls)
    assert!(!culler.should_render_face(&water, Some(&seagrass), Direction::Down, None, None, None));
    // Water against dry kelp: water boundary face MUST render
    assert!(culler.should_render_face(&water, Some(&dry_kelp), Direction::Down, None, None, None));

    // 2. Leaf litter
    let leaf_litter = culler.get_meta("minecraft:leaf_litter", None, None);
    assert_eq!(leaf_litter.category, CullCategory::NonOccluding);
    let dirt = culler.get_meta("minecraft:dirt", None, None);
    // Dirt underneath leaf litter must render its top face
    assert!(culler.should_render_face(&dirt, Some(&leaf_litter), Direction::Up, None, None, None));

    // 3. Leaves touching solid log
    let leaves = culler.get_meta("minecraft:oak_leaves", None, None);
    let log = culler.get_meta("minecraft:oak_log[axis=y]", None, None);
    assert_eq!(leaves.category, CullCategory::CutoutLeaves);
    assert!(leaves.has_empty_face(Direction::West));
    // Log facing leaves on East: log face must RENDER
    assert!(culler.should_render_face(&log, Some(&leaves), Direction::East, None, None, None));
    // Leaves facing solid log on West: leaves face against solid wall is CULLED
    assert!(!culler.should_render_face(&leaves, Some(&log), Direction::West, None, None, None));

    // 4. JSON metadata from Yefira
    let json_plant = culler.get_meta(
        r#"{"state":"minecraft:custom_flower","type":1,"opaque":0}"#,
        None,
        None,
    );
    assert_eq!(json_plant.category, CullCategory::NonOccluding);
    assert!(!json_plant.is_opaque);
    assert!(!json_plant.has_full_face(Direction::Down));
    assert!(culler.should_render_face(&stone, Some(&json_plant), Direction::Up, None, None, None));

    // 5. Block with opaque=0 hint does not cull neighbor
    let transparent_cube = culler.get_meta("minecraft:translucent_cube", None, Some(false));
    assert!(!transparent_cube.is_opaque);
    assert!(!transparent_cube.has_full_face(Direction::West));
    assert!(culler.should_render_face(
        &stone,
        Some(&transparent_cube),
        Direction::East,
        None,
        None,
        None
    ));
}

#[test]
fn test_height_aware_fluid_face_culling() {
    let culler = FaceCuller::default();
    let water = culler.get_meta("minecraft:water[level=0]", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);
    let bottom_slab = culler.get_meta("minecraft:oak_slab[type=bottom]", None, None);

    // A full block above a non-full fluid surface does not occlude the top face.
    assert!(culler.should_render_fluid_face(&water, None, Some(&stone), Direction::Up, 8.0 / 9.0));
    // Only a fluid surface that actually reaches y = 1.0 is occluded by a ceiling.
    assert!(!culler.should_render_fluid_face(&water, None, Some(&stone), Direction::Up, 1.0));
    // Empty occlusion shapes (glass, leaves, air-like decorations) never occlude.
    let glass = culler.get_meta("minecraft:glass", None, None);
    assert!(culler.should_render_fluid_face(&water, None, Some(&glass), Direction::Up, 1.0));

    // Horizontal faces use the maximum corner height of the side.
    assert!(!culler.should_render_fluid_face(&water, None, Some(&stone), Direction::East, 0.5));
    // A bottom slab only covers the lower half of a fluid side face.
    assert!(culler.should_render_fluid_face(
        &water,
        None,
        Some(&bottom_slab),
        Direction::East,
        8.0 / 9.0
    ));
    // A low flowing surface is fully hidden behind the same slab.
    assert!(!culler.should_render_fluid_face(
        &water,
        None,
        Some(&bottom_slab),
        Direction::East,
        0.4
    ));

    // Same-fluid boundaries and full-block floors stay culled.
    assert!(!culler.should_render_fluid_face(
        &water,
        None,
        Some(&water),
        Direction::East,
        8.0 / 9.0
    ));
    assert!(!culler.should_render_fluid_face(
        &water,
        None,
        Some(&stone),
        Direction::Down,
        8.0 / 9.0
    ));
}
