use glam::IVec3;
use mtk_core::Aabb2d;
use mtk_core::Direction;
use mtk_cull::{CullCategory, FaceCuller, GlassCullMode, LeavesCullMode};

#[test]
fn test_solid_opaque_mutual_culling() {
    let culler = FaceCuller::default();
    let stone = culler.get_meta("minecraft:stone", None, None);
    let dirt = culler.get_meta("minecraft:dirt", None, None);
    let air = culler.get_meta("minecraft:air", None, None);

    assert_eq!(stone.category, CullCategory::SolidOpaque);
    assert!(stone.has_full_face(Direction::East));

    // Stone touching Dirt on East (+X): Stone East face should be culled
    assert!(!culler.should_render_face(&stone, Some(&dirt), Direction::East, None, None, None));
    // Dirt touching Stone on West (-X): Dirt West face should be culled
    assert!(!culler.should_render_face(&dirt, Some(&stone), Direction::West, None, None, None));

    // Stone touching Air: Stone face should be rendered
    assert!(culler.should_render_face(&stone, Some(&air), Direction::East, None, None, None));
    assert!(culler.should_render_face(&stone, None, Direction::East, None, None, None));
}

#[test]
fn test_glass_translucent_culling() {
    let mut culler = FaceCuller::default();
    let glass = culler.get_meta("minecraft:glass", None, None);
    let red_glass = culler.get_meta("minecraft:red_stained_glass", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);

    assert_eq!(glass.category, CullCategory::GlassTranslucent);

    // 1. Glass touching Glass: mutually culled
    assert!(!culler.should_render_face(&glass, Some(&glass), Direction::East, None, None, None));
    assert!(!culler.should_render_face(&glass, Some(&glass), Direction::West, None, None, None));

    // 2. In GROUP mode: Red Stained Glass touching Plain Glass -> culled
    culler.glass_cull_mode = GlassCullMode::Group;
    assert!(!culler.should_render_face(
        &red_glass,
        Some(&glass),
        Direction::East,
        None,
        None,
        None
    ));

    // 3. In SAME_BLOCK mode: Red Stained Glass touching Plain Glass -> rendered partition
    culler.glass_cull_mode = GlassCullMode::SameBlock;
    assert!(culler.should_render_face(&red_glass, Some(&glass), Direction::East, None, None, None));

    // 4. Glass touching Stone:
    // Glass touching Stone: Stone has full occlusion -> Glass culls its own face against Stone
    assert!(!culler.should_render_face(&glass, Some(&stone), Direction::East, None, None, None));
    // Stone touching Glass: Glass has empty occlusion shape -> Stone RENDERS its face against Glass
    assert!(culler.should_render_face(&stone, Some(&glass), Direction::West, None, None, None));
}

#[test]
fn test_cutout_leaves_modes() {
    let mut culler = FaceCuller::default();
    let oak_leaves = culler.get_meta("minecraft:oak_leaves", None, None);
    let birch_leaves = culler.get_meta("minecraft:birch_leaves", None, None);
    let oak_log = culler.get_meta("minecraft:oak_log", None, None);

    assert_eq!(oak_leaves.category, CullCategory::CutoutLeaves);
    assert_eq!(culler.leaves_cull_mode, LeavesCullMode::SingleFace);

    // 1. Fancy Mode: both leaves faces rendered (internal volume visible)
    culler.leaves_cull_mode = LeavesCullMode::Fancy;
    assert!(culler.should_render_face(
        &oak_leaves,
        Some(&birch_leaves),
        Direction::East,
        None,
        None,
        None
    ));
    assert!(culler.should_render_face(
        &birch_leaves,
        Some(&oak_leaves),
        Direction::West,
        None,
        None,
        None
    ));

    // 2. Single-Face Mode: exactly one face rendered between touching leaves
    culler.leaves_cull_mode = LeavesCullMode::SingleFace;
    let pos_a = IVec3::new(0, 0, 0);
    let pos_b = IVec3::new(1, 0, 0);
    let render_a = culler.should_render_face(
        &oak_leaves,
        Some(&oak_leaves),
        Direction::East,
        None,
        Some(pos_a),
        Some(pos_b),
    );
    let render_b = culler.should_render_face(
        &oak_leaves,
        Some(&oak_leaves),
        Direction::West,
        None,
        Some(pos_b),
        Some(pos_a),
    );
    // Exactly one of them should be true and the other false
    assert_ne!(render_a, render_b);
    assert!(render_a || render_b);

    // 3. Fast Mode: mutually culled
    culler.leaves_cull_mode = LeavesCullMode::Fast;
    assert!(!culler.should_render_face(
        &oak_leaves,
        Some(&birch_leaves),
        Direction::East,
        None,
        None,
        None
    ));
    assert!(!culler.should_render_face(
        &birch_leaves,
        Some(&oak_leaves),
        Direction::West,
        None,
        None,
        None
    ));

    // 4. Leaves touching Solid Log:
    // Leaf face against log -> culled (log has full occlusion)
    assert!(!culler.should_render_face(
        &oak_leaves,
        Some(&oak_log),
        Direction::Down,
        None,
        None,
        None
    ));
    // Log face against leaf -> rendered
    assert!(culler.should_render_face(
        &oak_log,
        Some(&oak_leaves),
        Direction::Up,
        None,
        None,
        None
    ));
}

#[test]
fn test_partial_shape_slab_occlusion() {
    let culler = FaceCuller::default();
    let bottom_slab = culler.get_meta("minecraft:oak_slab[type=bottom]", None, None);
    let top_slab = culler.get_meta("minecraft:oak_slab[type=top]", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);

    // Bottom slab on Stone (down direction) -> Stone has full face -> Bottom slab down face is CULLED
    assert!(!culler.should_render_face(
        &bottom_slab,
        Some(&stone),
        Direction::Down,
        None,
        None,
        None
    ));
    // Stone placed above bottom slab (up direction) -> bottom slab up is empty -> Stone RENDERS down face
    assert!(culler.should_render_face(
        &stone,
        Some(&bottom_slab),
        Direction::Down,
        None,
        None,
        None
    ));

    // Top slab below Stone (up direction) -> Stone has full face -> Top slab up face is CULLED
    assert!(!culler.should_render_face(&top_slab, Some(&stone), Direction::Up, None, None, None));
}

#[test]
fn test_fluid_culling() {
    let culler = FaceCuller::default();
    let water = culler.get_meta("minecraft:water", None, None);
    let lava = culler.get_meta("minecraft:lava", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);

    assert_eq!(water.category, CullCategory::Fluid);

    // Water touching Water: culled
    assert!(!culler.should_render_face(&water, Some(&water), Direction::East, None, None, None));
    assert!(!culler.should_render_face(&water, Some(&water), Direction::Up, None, None, None));
    // Water touching Lava: rendered (different fluid)
    assert!(culler.should_render_face(&water, Some(&lava), Direction::East, None, None, None));

    // Water under Stone ceiling: the canonical 8/9 surface does not touch the ceiling,
    // so the top face must stay visible (vanilla FluidRenderer: height < 1.0).
    assert!(culler.should_render_face(&water, Some(&stone), Direction::Up, None, None, None));
    // Stone bottom face facing water: rendered
    assert!(culler.should_render_face(&stone, Some(&water), Direction::Down, None, None, None));

    // Water bottom face touching stone floor: culled
    assert!(!culler.should_render_face(&water, Some(&stone), Direction::Down, None, None, None));
    // Water side face touching stone wall: culled
    assert!(!culler.should_render_face(&water, Some(&stone), Direction::East, None, None, None));

    // Water against waterlogged block above: culled
    let waterlogged_slab = culler.get_meta(
        "minecraft:oak_slab[type=bottom,waterlogged=true]",
        None,
        None,
    );
    assert!(!culler.should_render_face(
        &water,
        Some(&waterlogged_slab),
        Direction::Up,
        None,
        None,
        None
    ));
}

#[test]
fn test_quad_level_element_culling() {
    let culler = FaceCuller::default();
    let stone = culler.get_meta("minecraft:stone", None, None);
    let slab_top = culler.get_meta("minecraft:oak_slab[type=top]", None, None);
    let air = culler.get_meta("minecraft:air", None, None);

    // A partial element quad on bottom boundary
    let partial_bottom_quad = Aabb2d::from_min_max(0.0, 0.0, 1.0, 0.5);

    // When touching a solid stone below (down direction), the partial quad is completely occluded by stone's full top face
    assert!(!culler.should_render_face(
        &slab_top,
        Some(&stone),
        Direction::Down,
        Some(&[partial_bottom_quad]),
        None,
        None
    ));

    // When touching an empty air below, the partial quad is visible
    assert!(culler.should_render_face(
        &slab_top,
        Some(&air),
        Direction::Down,
        Some(&[partial_bottom_quad]),
        None,
        None
    ));
}

#[test]
fn test_non_full_blocks_do_not_cull_glass_or_solid_faces() {
    let culler = FaceCuller::default();
    let glass = culler.get_meta("minecraft:glass", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);

    let non_full_blocks = [
        "minecraft:oak_fence",
        "minecraft:spruce_fence_gate",
        "minecraft:glass_pane",
        "minecraft:white_stained_glass_pane",
        "minecraft:red_stained_glass_pane",
        "minecraft:iron_bars",
        "minecraft:cobblestone_wall",
        "minecraft:stone_brick_wall",
        "minecraft:oak_trapdoor",
        "minecraft:iron_trapdoor",
        "minecraft:oak_door",
        "minecraft:iron_door",
        "minecraft:white_carpet",
        "minecraft:moss_carpet",
        "minecraft:chest",
        "minecraft:trapped_chest",
        "minecraft:ender_chest",
        "minecraft:torch",
        "minecraft:lantern",
        "minecraft:soul_lantern",
        "minecraft:chain",
        "minecraft:lightning_rod",
        "minecraft:end_rod",
        "minecraft:flower_pot",
        "minecraft:conduit",
        "minecraft:bell",
        "minecraft:anvil",
        "minecraft:cauldron",
        "minecraft:hopper",
        "minecraft:brewing_stand",
        "minecraft:scaffolding",
        "minecraft:pointed_dripstone",
    ];

    for block_name in non_full_blocks {
        let n_meta = culler.get_meta(block_name, None, None);

        // 1. Non-full block placed on top of Glass -> Glass UP face MUST render
        assert!(
            culler.should_render_face(&glass, Some(&n_meta), Direction::Up, None, None, None),
            "Glass top face was erroneously culled under non-full block: {}",
            block_name
        );

        // 2. Non-full block placed on top of Stone -> Stone UP face MUST render
        assert!(
            culler.should_render_face(&stone, Some(&n_meta), Direction::Up, None, None, None),
            "Stone top face was erroneously culled under non-full block: {}",
            block_name
        );

        // 3. Non-full block placed to the side (East) of Glass -> Glass East face MUST render
        assert!(
            culler.should_render_face(&glass, Some(&n_meta), Direction::East, None, None, None),
            "Glass east face was erroneously culled next to non-full block: {}",
            block_name
        );

        // 4. Non-full block placed to the side (East) of Stone -> Stone East face MUST render
        assert!(
            culler.should_render_face(&stone, Some(&n_meta), Direction::East, None, None, None),
            "Stone east face was erroneously culled next to non-full block: {}",
            block_name
        );
    }
}

#[test]
fn test_glass_pane_and_stained_glass_pane_do_not_skip_rendering_with_glass_block() {
    let culler = FaceCuller::default();
    let glass = culler.get_meta("minecraft:glass", None, None);
    let red_glass = culler.get_meta("minecraft:red_stained_glass", None, None);
    let pane = culler.get_meta("minecraft:glass_pane", None, None);
    let red_pane = culler.get_meta("minecraft:red_stained_glass_pane", None, None);
    let white_pane = culler.get_meta("minecraft:white_stained_glass_pane", None, None);

    // Glass against glass pane in any direction must render
    assert!(culler.should_render_face(&glass, Some(&pane), Direction::Up, None, None, None));
    assert!(culler.should_render_face(&glass, Some(&red_pane), Direction::Up, None, None, None));
    assert!(culler.should_render_face(&glass, Some(&white_pane), Direction::Up, None, None, None));
    assert!(culler.should_render_face(&red_glass, Some(&pane), Direction::East, None, None, None));
    assert!(culler.should_render_face(
        &red_glass,
        Some(&red_pane),
        Direction::East,
        None,
        None,
        None
    ));
}

#[test]
fn test_ice_variants_opaque_vs_translucent_culling() {
    let culler = FaceCuller::default();
    let ice = culler.get_meta("minecraft:ice", None, None);
    let frosted_ice = culler.get_meta("minecraft:frosted_ice[age=0]", None, None);
    let brittle_ice = culler.get_meta("minecraft:brittle_ice[age=0]", None, None);
    let packed_ice = culler.get_meta("minecraft:packed_ice", None, None);
    let blue_ice = culler.get_meta("minecraft:blue_ice", None, None);
    let stone = culler.get_meta("minecraft:stone", None, None);

    for trans in [&ice, &frosted_ice, &brittle_ice] {
        assert_eq!(trans.category, CullCategory::GlassTranslucent);
        assert!(!trans.is_opaque);
        assert!(culler.should_render_face(&stone, Some(trans), Direction::Up, None, None, None));
    }

    for solid in [&packed_ice, &blue_ice] {
        assert_eq!(solid.category, CullCategory::SolidOpaque);
        assert!(solid.is_opaque);
        assert!(!culler.should_render_face(&stone, Some(solid), Direction::Up, None, None, None));
    }
}
