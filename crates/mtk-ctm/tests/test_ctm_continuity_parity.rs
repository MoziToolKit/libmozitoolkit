//! Parity with Continuity's CTM properties reader.
//!
//! Reference: `../Continuity/src/main/java/me/pepperbell/continuity/client/...`
//! (`ContinuityClient` method registry, `BaseCtmProperties`, `BasicConnectingCtmProperties`,
//! `RandomCtmProperties`, `RepeatCtmProperties`, `CtmPropertiesLoader`).
//!
//! The decoder was written against OptiFine's docs; these tests pin the behaviour a pack author
//! actually gets from the mod that defines the format today.

use glam::IVec3;
use mtk_core::Direction;
use mtk_ctm::{CtmMethod, CtmRule};

fn parse(body: &str) -> Option<CtmRule> {
    CtmRule::parse_properties(
        "assets/minecraft/optifine/ctm/test.properties",
        "minecraft",
        body,
    )
}

fn rule(body: &str) -> CtmRule {
    parse(body).unwrap_or_else(|| panic!("rule must parse:\n{body}"))
}

/// `ContinuityClient` registers `bookshelf` as an alias of `horizontal`, and `h+v` / `v+h` as
/// aliases of the two 7-tile grid methods.
#[test]
fn method_aliases_from_the_mod_registry_are_accepted() {
    assert!(matches!(
        rule("method=bookshelf\nmatchTiles=bookshelf\ntiles=0-3\n").method,
        CtmMethod::Horizontal
    ));
    assert!(matches!(
        rule("method=h+v\nmatchTiles=stone\ntiles=0-6\n").method,
        CtmMethod::HorizontalVertical
    ));
    assert!(matches!(
        rule("method=v+h\nmatchTiles=stone\ntiles=0-6\n").method,
        CtmMethod::VerticalHorizontal
    ));
}

/// Continuity logs "Unknown 'method'" and drops the whole rule. Falling back to the 47-tile
/// method silently applies the wrong algorithm (and usually no tile at all).
#[test]
fn an_unknown_method_drops_the_rule() {
    assert!(
        parse("method=bogus\nmatchTiles=stone\ntiles=0-46\n").is_none(),
        "an unknown method must not silently become full CTM"
    );
}

#[test]
fn a_rule_without_tiles_is_dropped() {
    assert!(
        parse("method=ctm\nmatchTiles=stone\n").is_none(),
        "Continuity: missing 'tiles' invalidates the rule"
    );
}

/// Continuity validates the tile amount per method (`TileAmountValidator`): a 47-tile method with
/// four tiles is a broken rule, not a rule that silently does nothing.
#[test]
fn the_tile_amount_is_validated_per_method() {
    for (method, tiles, ok) in [
        ("ctm", "0-45", false), // needs at least 47
        ("ctm", "0-46", true),
        ("ctm_compact", "0-3", false), // needs at least 5
        ("ctm_compact", "0-4", true),
        ("horizontal", "0-3", true),
        ("horizontal", "0-4", false), // exactly 4
        ("vertical", "0-2", false),
        ("horizontal+vertical", "0-6", true),
        ("horizontal+vertical", "0-5", false),
        ("vertical+horizontal", "0-6", true),
        ("top", "0", true),
        ("top", "0-1", false),
        ("fixed", "0", true),
        ("fixed", "0-1", false),
    ] {
        let body = format!("method={method}\nmatchTiles=stone\ntiles={tiles}\n");
        assert_eq!(
            parse(&body).is_some(),
            ok,
            "method={method} tiles={tiles} should {} parse",
            if ok { "" } else { "not" }
        );
    }
}

/// `tiles` is split on `[ ,]` and accepts the `<skip>.png` / `<default>.png` spellings.
#[test]
fn tiles_accept_commas_and_suffixed_sentinels() {
    let comma = rule("method=random\nmatchTiles=stone\ntiles=0,1,2,3\n");
    assert_eq!(comma.tiles.len(), 4, "commas separate tiles like spaces");

    // `random` has no tile-count requirement, so the sentinels are what the test can observe.
    let sentinels = rule("method=random\nmatchTiles=stone\ntiles=0 <skip>.png 2 <default>.png\n");
    assert_eq!(sentinels.tiles.len(), 4);
    assert!(sentinels.tiles[1].is_none(), "<skip> means no tile");
    assert!(sentinels.tiles[3].is_none(), "<default> means no tile");
}

/// `biomes=!a b` excludes the listed biomes instead of listing them.
#[test]
fn a_negated_biome_list_excludes_biomes() {
    let rule = rule("method=ctm\nmatchTiles=stone\ntiles=0-46\nbiomes=!minecraft:plains\n");
    let face = Direction::North;
    let pos = IVec3::new(0, 64, 0);
    let stone_tile = mtk_resource::ResourceLocation::new("minecraft", "block/stone");
    assert!(
        !rule.matches_block(
            "minecraft:stone",
            face,
            pos,
            Some(&stone_tile),
            Some("minecraft:plains")
        ),
        "the negated biome must be excluded"
    );
    assert!(
        rule.matches_block(
            "minecraft:stone",
            face,
            pos,
            Some(&stone_tile),
            Some("minecraft:forest")
        ),
        "every other biome stays eligible"
    );
}

/// An unparsable `faces` list invalidates the rule; `all` short-circuits to every face.
#[test]
fn faces_parsing_matches_the_mod() {
    assert!(
        parse("method=ctm\nmatchTiles=stone\ntiles=0-46\nfaces=sideways\n").is_none(),
        "an unknown face invalidates the rule instead of silently meaning every face"
    );
    let all = rule("method=ctm\nmatchTiles=stone\ntiles=0-46\nfaces=all north\n");
    for face in [
        Direction::North,
        Direction::South,
        Direction::East,
        Direction::West,
        Direction::Up,
        Direction::Down,
    ] {
        assert!(all.faces.contains_dir(face), "faces=all covers {face:?}");
    }
}

/// `innerSeams=true` means "connect only when the block behind the neighbour does not connect":
/// the seam is interior to a thick wall, so its surface must not draw connected borders.
#[test]
fn inner_seams_needs_the_block_behind_the_neighbour() {
    let face = Direction::North; // -Z; the face's in-plane neighbours are up/down/east/west
    let pos = IVec3::new(0, 64, 0);
    let tangents = face.canonical_face_tangents();
    let stone = |p: IVec3| {
        matches!((p.x, p.y, p.z), (0, 65, 0) | (1, 64, 0) | (1, 65, 0)).then_some("minecraft:stone")
    };
    // Same in-plane neighbours, but the wall continues one block deeper (z = -1).
    let thick_stone = |p: IVec3| {
        stone(p).or_else(|| {
            matches!((p.x, p.y, p.z), (0, 65, -1) | (1, 64, -1) | (1, 65, -1))
                .then_some("minecraft:stone")
        })
    };

    let with_seams = rule("method=ctm\nmatchTiles=stone\ntiles=0-46\ninnerSeams=true\n");
    let without_seams = rule("method=ctm\nmatchTiles=stone\ntiles=0-46\n");

    let shell_tile = with_seams
        .solve_face_with_tangents("minecraft:stone", face, tangents, pos, &stone)
        .expect("tile");
    let thick_tile = with_seams
        .solve_face_with_tangents("minecraft:stone", face, tangents, pos, &thick_stone)
        .expect("tile");

    assert_eq!(
        shell_tile,
        without_seams
            .solve_face_with_tangents("minecraft:stone", face, tangents, pos, &stone)
            .expect("tile"),
        "a one-block shell connects exactly like innerSeams=false"
    );
    assert_ne!(
        thick_tile, shell_tile,
        "with stone behind the neighbours the seam is interior, so it must not connect"
    );
}

#[test]
fn higher_priority_pack_ctm_wins_even_with_different_file_path() {
    use mtk_ctm::CtmResolvedFace;
    use mtk_resource::{MemoryPack, ResourceLocation, ResourcePackStack};

    let mut lower = MemoryPack::new("lower_pack");
    lower.insert(
        "assets/minecraft/optifine/ctm/a_lower/glass.properties",
        b"matchBlocks=minecraft:glass\nmethod=fixed\ntiles=0\n".to_vec(),
    );

    let mut upper = MemoryPack::new("upper_pack");
    upper.insert(
        "assets/minecraft/optifine/ctm/z_upper/glass.properties",
        b"matchBlocks=minecraft:glass\nmethod=fixed\ntiles=0\n".to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(upper));
    stack.append_pack(Box::new(lower));

    let solver = mtk_ctm::build_ctm_solver(&stack).expect("build solver");
    let resolved = solver
        .resolve_face(
            "minecraft:glass",
            Direction::North,
            IVec3::ZERO,
            Some(&ResourceLocation::new("minecraft", "block/glass")),
            None,
            |_| None::<&str>,
        )
        .expect("resolved");
    match resolved {
        CtmResolvedFace::Single(t) => assert_eq!(t.location.path, "optifine/ctm/z_upper/0"),
        other => panic!("expected Single, got {other:?}"),
    }
}

#[test]
fn resource_condition_disables_base_ctm_when_higher_pack_overrides_texture() {
    use mtk_resource::{MemoryPack, ResourcePackStack};

    let mut base = MemoryPack::new("vanilla");
    base.insert(
        "version.json",
        br#"{"id":"26.2","name":"26.2","pack_version":{"resource_major":88,"resource_minor":0}}"#
            .to_vec(),
    );
    base.insert("assets/minecraft/textures/block/glass.png", b"v".to_vec());

    let mut ctm_pack = MemoryPack::new("continuity_default");
    ctm_pack.insert(
        "assets/minecraft/optifine/ctm/glass/glass.properties",
        b"matchBlocks=minecraft:glass\nmethod=fixed\ntiles=0\nresourceCondition=minecraft:textures/block/glass.png@default\n"
            .to_vec(),
    );

    // 1. Without a higher pack overriding glass.png, rule is active.
    let mut stack_active = ResourcePackStack::new();
    stack_active.append_pack(Box::new(ctm_pack.clone()));
    stack_active.append_pack(Box::new(base.clone()));
    assert_eq!(mtk_ctm::load_ctm_rules(&stack_active).unwrap().len(), 1);

    // 2. With a higher pack overriding glass.png, resourceCondition fails and rule is dropped.
    let mut custom_pack = MemoryPack::new("custom_textures");
    custom_pack.insert("assets/minecraft/textures/block/glass.png", b"c".to_vec());
    let mut stack_overridden = ResourcePackStack::new();
    stack_overridden.append_pack(Box::new(custom_pack));
    stack_overridden.append_pack(Box::new(ctm_pack));
    stack_overridden.append_pack(Box::new(base));
    assert_eq!(mtk_ctm::load_ctm_rules(&stack_overridden).unwrap().len(), 0);
}

#[test]
fn multipass_chaining_with_relative_match_tiles_matches_mizuno_pattern() {
    use mtk_ctm::{CtmResolvedFace, CtmSolver};
    use mtk_resource::ResourceLocation;

    // Pass 0: `dirt_path_top` -> `optifine/ctm/dirt_path/0` (fixed)
    let pass0 = CtmRule::parse_properties(
        "optifine/ctm/dirt_path/dirt_path.properties",
        "minecraft",
        "matchTiles=dirt_path_top\nmethod=fixed\ntiles=0\n",
    )
    .unwrap();
    // Pass 1: `./0.png` -> `optifine/ctm/dirt_path/50` (fixed)
    let pass1 = CtmRule::parse_properties(
        "optifine/ctm/dirt_path/dirt_path_a.properties",
        "minecraft",
        "matchTiles=./0.png\nmethod=fixed\ntiles=50\n",
    )
    .unwrap();

    assert_eq!(
        pass1.match_tiles,
        vec![ResourceLocation::new(
            "minecraft",
            "optifine/ctm/dirt_path/0"
        )]
    );

    let solver = CtmSolver::new(vec![pass0, pass1]);
    let base_tile = ResourceLocation::new("minecraft", "block/dirt_path_top");
    let resolved = solver
        .resolve_face(
            "minecraft:dirt_path",
            Direction::Up,
            IVec3::ZERO,
            Some(&base_tile),
            None,
            |_| None::<&str>,
        )
        .expect("multipass resolved");
    match resolved {
        CtmResolvedFace::Single(t) => assert_eq!(t.location.path, "optifine/ctm/dirt_path/50"),
        other => panic!("expected Single, got {other:?}"),
    }
}

#[test]
fn connect_tile_uses_neighbor_tile_lookup_across_different_blocks() {
    use mtk_ctm::{CtmResolvedFace, CtmSolver};
    use mtk_resource::ResourceLocation;

    let rule = CtmRule::parse_properties(
        "optifine/ctm/planks.properties",
        "minecraft",
        "matchTiles=oak_planks\nmethod=horizontal\nconnect=tile\ntiles=0-3\n",
    )
    .unwrap();
    let solver = CtmSolver::new(vec![rule]);
    let planks = ResourceLocation::new("minecraft", "block/oak_planks");
    let pos = IVec3::ZERO;
    // North face: West (-1, 0, 0) is right. Neighbor is a DIFFERENT block (`oak_slab`) sharing `block/oak_planks`!
    let get_block = |p: IVec3| (p == IVec3::new(-1, 0, 0)).then_some("minecraft:oak_slab");
    let get_tile = |p: IVec3, _d: Direction| (p == IVec3::new(-1, 0, 0)).then(|| planks.clone());

    let resolved = solver
        .resolve_face_with_tangents(
            "minecraft:oak_planks",
            Direction::North,
            Direction::North.canonical_face_tangents(),
            pos,
            Some(&planks),
            None,
            get_block,
            Some(&get_tile),
        )
        .expect("resolved");
    match resolved {
        // Right connected -> horizontal tile 0
        CtmResolvedFace::Single(t) => assert_eq!(t.location.path, "optifine/ctm/0"),
        other => panic!("expected Single, got {other:?}"),
    }
}

#[test]
fn glass_alias_legacy_heights_and_optifine_only() {
    assert!(matches!(
        rule("method=glass\nmatchTiles=glass\ntiles=0-46\n").method,
        CtmMethod::Full
    ));
    assert!(parse("method=fixed\nmatchTiles=stone\ntiles=0\noptifineOnly=true\n").is_none());

    let h_rule = rule("method=fixed\nmatchTiles=stone\ntiles=0\nminHeight=10\nmaxHeight=20\n");
    let stone = mtk_resource::ResourceLocation::new("minecraft", "block/stone");
    assert!(h_rule.matches_block(
        "minecraft:stone",
        Direction::North,
        IVec3::new(0, 15, 0),
        Some(&stone),
        None
    ));
    assert!(!h_rule.matches_block(
        "minecraft:stone",
        Direction::North,
        IVec3::new(0, 5, 0),
        Some(&stone),
        None
    ));
}

#[test]
fn standard_overlay_ctm_emits_sides_and_corners_without_replacing_base() {
    use mtk_ctm::CtmSolver;
    use mtk_resource::ResourceLocation;

    let ov = CtmRule::parse_properties(
        "optifine/ctm/overlay/grass.properties",
        "minecraft",
        "matchBlocks=minecraft:dirt\nfaces=top\nmethod=overlay\ntiles=0-16\nconnectBlocks=minecraft:grass_block\ntintBlock=minecraft:grass_block\ntintIndex=0\n",
    )
    .expect("overlay rule must parse");
    assert!(ov.is_overlay);

    let solver = CtmSolver::new(vec![ov]);
    let pos = IVec3::new(0, 64, 0);
    // Up face: left = West (-1,0,0), right = East (+1,0,0), up = North (0,0,-1), down = South (0,0,+1)
    // Place grass_block on BOTH West (left) and East (right) -> applications = 0b0101 -> emits 2 overlay quads [9, 7]!
    let get_block = |p: IVec3| match (p.x, p.y, p.z) {
        (-1, 64, 0) | (1, 64, 0) => Some("minecraft:grass_block"),
        _ => None,
    };
    let dirt_tile = ResourceLocation::new("minecraft", "block/dirt");

    // Overlay rule must NOT replace the base face.
    assert!(solver
        .resolve_face(
            "minecraft:dirt",
            Direction::Up,
            pos,
            Some(&dirt_tile),
            None,
            get_block,
        )
        .is_none());

    // Overlay resolver emits both left (9) and right (7) overlay quads with grass tint override.
    let overlays = solver.resolve_overlays_with_tangents(
        "minecraft:dirt",
        Direction::Up,
        Direction::Up.canonical_face_tangents(),
        pos,
        Some(&dirt_tile),
        None,
        get_block,
        None,
        None,
    );
    let paths: Vec<&str> = overlays.iter().map(|t| t.location.path.as_str()).collect();
    assert_eq!(
        paths,
        vec!["optifine/ctm/overlay/9", "optifine/ctm/overlay/7"]
    );
    assert_eq!(overlays[0].tint_index, Some(0));
    assert_eq!(
        overlays[0].tint_block.as_deref(),
        Some("minecraft:grass_block")
    );
}

#[test]
fn fusion_ctm_mcmeta_pieced_horizontal_vertical_and_overrides_folder() {
    use mtk_ctm::CtmResolvedFace;
    use mtk_resource::{MemoryPack, ResourceLocation, ResourcePackStack};

    let mut pack = MemoryPack::new("fusion_pack");
    pack.insert(
        "assets/minecraft/textures/block/mt-ct/glass.png.mcmeta",
        br#"{"fusion":{"type":"connecting","render_type":"translucent","layout":"pieced"}}"#
            .to_vec(),
    );
    pack.insert(
        "assets/minecraft/textures/block/mt-ct/bookshelf.png.mcmeta",
        br#"{"fusion":{"type":"connecting","layout":"horizontal"}}"#.to_vec(),
    );
    pack.insert(
        "assets/minecraft/textures/block/mt-ct/sandstone.png.mcmeta",
        br#"{"fusion":{"type":"connecting","layout":"vertical"}}"#.to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(pack));
    let solver = mtk_ctm::build_ctm_solver(&stack).expect("build fusion solver");
    assert_eq!(solver.rules.len(), 3);

    // 1. Fusion `pieced` (5x1 strip): 2x2 TL on North face -> 4 quadrants with 0.2-wide UV slices
    let glass_loc = ResourceLocation::new("minecraft", "block/mt-ct/glass");
    let get_2x2 = |p: IVec3| {
        matches!((p.x, p.y, p.z), (-1, 0, 0) | (0, -1, 0) | (-1, -1, 0))
            .then_some("minecraft:glass")
    };
    match solver
        .resolve_face(
            "minecraft:glass",
            Direction::North,
            IVec3::ZERO,
            Some(&glass_loc),
            None,
            get_2x2,
        )
        .expect("pieced glass")
    {
        CtmResolvedFace::Quadrants(q) => {
            assert_eq!(q[0].as_ref().unwrap().uv_rect, [0.0, 0.0, 0.2, 1.0]); // tile 0: isolated
            assert_eq!(q[1].as_ref().unwrap().uv_rect, [0.6, 0.0, 0.8, 1.0]); // tile 3: horizontal
            assert_eq!(q[2].as_ref().unwrap().uv_rect, [0.4, 0.0, 0.6, 1.0]); // tile 2: vertical
            assert_eq!(q[3].as_ref().unwrap().uv_rect, [0.2, 0.0, 0.4, 1.0]); // tile 1: inner
        }
        other => panic!("expected Quadrants, got {other:?}"),
    }

    // 2. Fusion `horizontal` (4x1 strip): isolated -> tile 0 of strip [0.0..0.25]
    let shelf_loc = ResourceLocation::new("minecraft", "block/mt-ct/bookshelf");
    match solver
        .resolve_face(
            "minecraft:bookshelf",
            Direction::North,
            IVec3::ZERO,
            Some(&shelf_loc),
            None,
            |_| None::<&str>,
        )
        .expect("horizontal bookshelf")
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.0, 0.0, 0.25, 1.0]),
        other => panic!("expected Single, got {other:?}"),
    }

    // 3. Fusion `vertical` (1x4 strip): connected above only -> bottom cap = strip tile 3 [0.75..1.0]
    let sand_loc = ResourceLocation::new("minecraft", "block/mt-ct/sandstone");
    match solver
        .resolve_face(
            "minecraft:sandstone",
            Direction::North,
            IVec3::ZERO,
            Some(&sand_loc),
            None,
            |p| (p == IVec3::new(0, 1, 0)).then_some("minecraft:sandstone"),
        )
        .expect("vertical sandstone")
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.0, 0.75, 1.0, 1.0]),
        other => panic!("expected Single, got {other:?}"),
    }
}

/// Helper constructing a minimal 24-byte PNG IHDR header with given `(width, height)`.
fn fake_png_header(w: u32, h: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(24);
    buf.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    buf.extend_from_slice(&13u32.to_be_bytes());
    buf.extend_from_slice(b"IHDR");
    buf.extend_from_slice(&w.to_be_bytes());
    buf.extend_from_slice(&h.to_be_bytes());
    buf
}

#[test]
fn fusion_full_8x8_and_8x6_and_simple_and_compact_layout_parity() {
    use mtk_ctm::CtmResolvedFace;
    use mtk_resource::{MemoryPack, ResourceLocation, ResourcePackStack};

    let mut pack = MemoryPack::new("fusion_layouts");
    // Legacy square 128x128 `full` (like Yuushya `fusion/assets/minecraft/textures/block/oak_planks_framed.png`)
    pack.insert(
        "assets/minecraft/textures/block/oak_planks_framed.png",
        fake_png_header(128, 128),
    );
    pack.insert(
        "assets/minecraft/textures/block/oak_planks_framed.png.mcmeta",
        br#"{"fusion":{"type":"connecting","layout":"full"}}"#.to_vec(),
    );
    // Modern 128x96 (8:6) `full`
    pack.insert(
        "assets/minecraft/textures/block/modern_full.png",
        fake_png_header(128, 96),
    );
    pack.insert(
        "assets/minecraft/textures/block/modern_full.png.mcmeta",
        br#"{"fusion":{"type":"connecting","layout":"full"}}"#.to_vec(),
    );
    // 4x4 `simple` (like Yuushya `podzol_overlay.png`)
    pack.insert(
        "assets/minecraft/textures/block/podzol_overlay.png",
        fake_png_header(64, 64),
    );
    pack.insert(
        "assets/minecraft/textures/block/podzol_overlay.png.mcmeta",
        br#"{"fusion":{"type":"connecting","layout":"simple"}}"#.to_vec(),
    );
    // 5x1 whole-face `compact`
    pack.insert(
        "assets/minecraft/textures/block/compact_strip.png.mcmeta",
        br#"{"fusion":{"type":"connecting","layout":"compact"}}"#.to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(pack));
    let solver = mtk_ctm::build_ctm_solver(&stack).expect("build fusion solver");

    let all_connected = |_: IVec3| Some("minecraft:oak_planks");
    let isolated = |_: IVec3| None::<&str>;
    // Front edge on Up face: up=North(0,0,-1), left=West(-1,0,0), right=East(1,0,0), UL=(-1,0,-1), UR=(1,0,-1)
    let front_edge = |p: IVec3| {
        matches!(
            (p.x, p.y, p.z),
            (0, 0, -1) | (-1, 0, 0) | (1, 0, 0) | (-1, 0, -1) | (1, 0, -1)
        )
        .then_some("minecraft:oak_planks")
    };

    // 1. Legacy 8x8 `full` oak_planks_framed:
    //    - all 8 connected (OptiFine 26) -> Fusion cell (col=2, row=2) = [0.25, 0.25, 0.375, 0.375]
    //    - isolated (OptiFine 0)         -> Fusion cell (col=0, row=0) = [0.0, 0.0, 0.125, 0.125]
    //    - front edge (OptiFine 38)      -> Fusion cell (col=2, row=3) = [0.25, 0.375, 0.375, 0.5]
    let oak_loc = ResourceLocation::new("minecraft", "block/oak_planks_framed");
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::Up,
            IVec3::ZERO,
            Some(&oak_loc),
            None,
            all_connected,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.25, 0.25, 0.375, 0.375]),
        other => panic!("expected Single, got {other:?}"),
    }
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::Up,
            IVec3::ZERO,
            Some(&oak_loc),
            None,
            isolated,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.0, 0.0, 0.125, 0.125]),
        other => panic!("expected Single, got {other:?}"),
    }
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::Up,
            IVec3::ZERO,
            Some(&oak_loc),
            None,
            front_edge,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.25, 0.375, 0.375, 0.5]),
        other => panic!("expected Single, got {other:?}"),
    }

    // 2. Modern 8x6 `full`: all 8 connected -> (col=2, row=2) on 8x6 grid = [0.25, 2/6, 0.375, 3/6]
    let mod_loc = ResourceLocation::new("minecraft", "block/modern_full");
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::Up,
            IVec3::ZERO,
            Some(&mod_loc),
            None,
            all_connected,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => {
            assert!((t.uv_rect[0] - 0.25).abs() < 1e-6);
            assert!((t.uv_rect[1] - (2.0 / 6.0)).abs() < 1e-6);
            assert!((t.uv_rect[2] - 0.375).abs() < 1e-6);
            assert!((t.uv_rect[3] - (3.0 / 6.0)).abs() < 1e-6);
        }
        other => panic!("expected Single, got {other:?}"),
    }

    // 3. `simple` 4x4: all 4 cardinals -> (col=1, row=0) = [0.25, 0.0, 0.5, 0.25]
    let simple_loc = ResourceLocation::new("minecraft", "block/podzol_overlay");
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::Up,
            IVec3::ZERO,
            Some(&simple_loc),
            None,
            all_connected,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.25, 0.0, 0.5, 0.25]),
        other => panic!("expected Single, got {other:?}"),
    }

    // 4. `compact` 5x1 whole-face: all 8 connected -> col 1 = [0.2, 0.0, 0.4, 1.0]
    let compact_loc = ResourceLocation::new("minecraft", "block/compact_strip");
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::Up,
            IVec3::ZERO,
            Some(&compact_loc),
            None,
            all_connected,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.2, 0.0, 0.4, 1.0]),
        other => panic!("expected Single, got {other:?}"),
    }
}

#[test]
fn ctm_compact_tile_replacements_and_skip_quadrant() {
    use mtk_ctm::{CtmResolvedFace, CtmSolver};
    use mtk_resource::ResourceLocation;

    // Mirrors Yuushya `compact/chiseled_quartz/l.properties`
    let r = rule(
        "matchTiles=chiseled_quartz_block\nconnect=block\nmethod=ctm_compact\ntiles=0-12\nctm.14=6\n",
    );
    let solver = CtmSolver::new(vec![r]);
    let tile = ResourceLocation::new("minecraft", "block/chiseled_quartz_block");
    // OptiFine index 14 = L + R + D + DL + DR on North face (left=+X, right=-X, down=-Y)
    let get_top_edge = |p: IVec3| {
        matches!(
            (p.x, p.y, p.z),
            (1, 0, 0) | (-1, 0, 0) | (0, -1, 0) | (1, -1, 0) | (-1, -1, 0)
        )
        .then_some("minecraft:chiseled_quartz_block")
    };
    match solver
        .resolve_face(
            "minecraft:chiseled_quartz_block",
            Direction::North,
            IVec3::ZERO,
            Some(&tile),
            None,
            get_top_edge,
        )
        .expect("ctm.14 replacement must produce Single(tile 6)")
    {
        CtmResolvedFace::Single(t) => {
            assert_eq!(t.location.path, "assets/minecraft/optifine/ctm/6")
        }
        other => panic!("expected Single(tile 6), got {other:?}"),
    }

    // `<skip>` in tile 1 preserves other quadrants while leaving inner quadrant `None`.
    let skip_rule = rule("matchBlocks=glass\nmethod=ctm_compact\ntiles=0 <skip> 2 3 4\n");
    let skip_solver = CtmSolver::new(vec![skip_rule]);
    let get_2x2 = |p: IVec3| {
        matches!((p.x, p.y, p.z), (-1, 0, 0) | (0, -1, 0) | (-1, -1, 0))
            .then_some("minecraft:glass")
    };
    match skip_solver
        .resolve_face(
            "minecraft:glass",
            Direction::North,
            IVec3::ZERO,
            None,
            None,
            get_2x2,
        )
        .expect("skip quadrant must not drop entire face")
    {
        CtmResolvedFace::Quadrants(q) => {
            assert!(q[0].is_some());
            assert!(q[1].is_some());
            assert!(q[2].is_some());
            assert!(q[3].is_none(), "BR inner quadrant uses <skip> -> None");
        }
        other => panic!("expected Quadrants, got {other:?}"),
    }
}

#[test]
fn heights_negative_dotdot_and_parenthesized_ranges() {
    let r = rule("matchBlocks=stone\nmethod=fixed\ntiles=0\nheights=(-64)-(-10),10..20,100..\n");
    assert!(r.matches_block(
        "minecraft:stone",
        Direction::Up,
        IVec3::new(0, -62, 0),
        None,
        None
    ));
    assert!(r.matches_block(
        "minecraft:stone",
        Direction::Up,
        IVec3::new(0, -10, 0),
        None,
        None
    ));
    assert!(!r.matches_block(
        "minecraft:stone",
        Direction::Up,
        IVec3::new(0, 0, 0),
        None,
        None
    ));
    assert!(r.matches_block(
        "minecraft:stone",
        Direction::Up,
        IVec3::new(0, 15, 0),
        None,
        None
    ));
    assert!(r.matches_block(
        "minecraft:stone",
        Direction::Up,
        IVec3::new(0, 250, 0),
        None,
        None
    ));

    let r_neg = rule("matchBlocks=stone\nmethod=fixed\ntiles=0\nheights=-64-0\n");
    assert!(r_neg.matches_block(
        "minecraft:stone",
        Direction::Up,
        IVec3::new(0, -62, 0),
        None,
        None
    ));
    assert!(!r_neg.matches_block(
        "minecraft:stone",
        Direction::Up,
        IVec3::new(0, 1, 0),
        None,
        None
    ));
}

#[test]
fn properties_continuation_axis_faces_repeat_and_hv_secondary() {
    use mtk_ctm::CtmSolver;

    // Line continuation + colon separator + repeat width*height validation
    let r_cont =
        rule("method: repeat\nmatchBlocks: stone\nwidth=2\nheight=2\ntiles=0 1 \\\n  2 3\n");
    assert_eq!(r_cont.tiles.len(), 4);
    assert!(
        parse("method=repeat\nmatchBlocks=stone\nwidth=2\nheight=2\ntiles=0 1 2\n").is_none(),
        "repeat with wrong tile count must be dropped"
    );

    // `faces=sides` on `axis=x` log: Up/Down become sides while East/West become ends.
    let r_sides = rule("matchBlocks=oak_log\nmethod=fixed\ntiles=0\nfaces=sides\n");
    assert!(r_sides.matches_block(
        "minecraft:oak_log[axis=x]",
        Direction::Up,
        IVec3::ZERO,
        None,
        None
    ));
    assert!(!r_sides.matches_block(
        "minecraft:oak_log[axis=x]",
        Direction::East,
        IVec3::ZERO,
        None,
        None
    ));

    // `h+v` secondary connection with diagonal neighbor present suppresses vertical cap (maps to 3).
    let r_hv = rule("matchBlocks=stone\nmethod=h+v\ntiles=0-6\n");
    let hv_solver = CtmSolver::new(vec![r_hv]);
    // North face: down=(0,-1,0), down+left=(1,-1,0). Without diagonal -> 6; with diagonal -> 3.
    let down_only = |p: IVec3| (p == IVec3::new(0, -1, 0)).then_some("minecraft:stone");
    let down_and_dl =
        |p: IVec3| matches!((p.x, p.y, p.z), (0, -1, 0) | (1, -1, 0)).then_some("minecraft:stone");
    let t_down = match hv_solver
        .resolve_face(
            "minecraft:stone",
            Direction::North,
            IVec3::ZERO,
            None,
            None,
            down_only,
        )
        .unwrap()
    {
        mtk_ctm::CtmResolvedFace::Single(t) => t.location.path,
        _ => panic!("expected Single"),
    };
    let t_diag = match hv_solver
        .resolve_face(
            "minecraft:stone",
            Direction::North,
            IVec3::ZERO,
            None,
            None,
            down_and_dl,
        )
        .unwrap()
    {
        mtk_ctm::CtmResolvedFace::Single(t) => t.location.path,
        _ => panic!("expected Single"),
    };
    assert!(t_down.ends_with("/6"), "down only -> tile 6, got {t_down}");
    assert!(
        t_diag.ends_with("/3"),
        "down+diagonal -> tile 3, got {t_diag}"
    );
}

#[test]
fn standard_overlay_respects_solid_and_full_cube_checks() {
    use mtk_ctm::CtmSolver;
    use mtk_resource::ResourceLocation;

    let ov = rule(
        "matchBlocks=dirt\nconnectBlocks=grass_block\nmethod=overlay\ntiles=0-16\nfaces=top\n",
    );
    let solver = CtmSolver::new(vec![ov]);
    let dirt_tile = ResourceLocation::new("minecraft", "block/dirt");
    let get_block = |p: IVec3| (p == IVec3::new(-1, 0, 0)).then_some("minecraft:grass_block");

    // Neighbor is NOT full cube -> no overlay
    let non_full = |_p: IVec3| (false, false);
    let res_non_full = solver.resolve_overlays_with_tangents(
        "minecraft:dirt",
        Direction::Up,
        Direction::Up.canonical_face_tangents(),
        IVec3::ZERO,
        Some(&dirt_tile),
        None,
        get_block,
        None,
        Some(&non_full),
    );
    assert!(res_non_full.is_empty());

    // Neighbor is full cube AND front is NOT solid render -> overlay tile 9 (left)
    let full_open = |p: IVec3| (p == IVec3::new(-1, 0, 0), false);
    let res_open = solver.resolve_overlays_with_tangents(
        "minecraft:dirt",
        Direction::Up,
        Direction::Up.canonical_face_tangents(),
        IVec3::ZERO,
        Some(&dirt_tile),
        None,
        get_block,
        None,
        Some(&full_open),
    );
    assert_eq!(res_open.len(), 1);
    assert!(res_open[0].location.path.ends_with("/9"));
}

#[test]
fn chisel_ctm_connect_inside_ignore_states_connect_to_and_plane_types() {
    use mtk_ctm::CtmResolvedFace;
    use mtk_resource::{MemoryPack, ResourceLocation, ResourcePackStack};

    let mut pack = MemoryPack::new("chisel_parity");
    // 1. Default Chisel `ctm` (`connect_inside` omitted -> false -> `inner_seams = true`; `ignore_states` -> false -> SameState)
    pack.insert(
        "assets/yuushya/textures/block/framed.png.mcmeta",
        br#"{"ctm":{"ctm_version":1,"type":"CTM","textures":["yuushya:block/framed_ctm"]}}"#
            .to_vec(),
    );
    // 2. Explicit `connect_inside: true` + `ignore_states: true`
    pack.insert(
        "assets/yuushya/textures/block/framed_inside.png.mcmeta",
        br#"{"ctm":{"ctm_version":1,"type":"CTM","textures":["yuushya:block/framed_ctm"],"extra":{"connect_inside":true,"ignore_states":true}}}"#
            .to_vec(),
    );
    // 3. `connect_to` predicate + `ctm_horizontal`
    pack.insert(
        "assets/yuushya/textures/block/horiz.png.mcmeta",
        br#"{"ctm":{"ctm_version":1,"type":"ctm_horizontal","extra":{"connect_to":[{"block":"minecraft:stone"}]}}}"#
            .to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(pack));
    let solver = mtk_ctm::build_ctm_solver(&stack).expect("build chisel solver");

    let framed = ResourceLocation::new("yuushya", "block/framed");
    let framed_in = ResourceLocation::new("yuushya", "block/framed_inside");
    let horiz = ResourceLocation::new("yuushya", "block/horiz");

    // T-pillar overhang scenario on North face (-Z):
    // Center at (0,0,0), neighbor above at (0,1,0), overhang in front of above at (0,1,-1).
    let pillar_with_overhang = |p: IVec3| {
        matches!((p.x, p.y, p.z), (0, 1, 0) | (0, 1, -1)).then_some("yuushya:framed[axis=y]")
    };
    // Default Chisel (`connect_inside=false` -> `inner_seams=true`): must NOT connect upward -> Single(isolated base)
    match solver
        .resolve_face(
            "yuushya:framed[axis=y]",
            Direction::North,
            IVec3::ZERO,
            Some(&framed),
            None,
            pillar_with_overhang,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => {
            assert_eq!(t.location, framed, "overhang must break connection")
        }
        other => panic!("expected Single(isolated), got {other:?}"),
    }
    // With `connect_inside=true`: connects upward even with overhang -> Quadrants
    assert!(matches!(
        solver
            .resolve_face(
                "yuushya:framed[axis=y]",
                Direction::North,
                IVec3::ZERO,
                Some(&framed_in),
                None,
                pillar_with_overhang,
            )
            .unwrap(),
        CtmResolvedFace::Quadrants(_)
    ));

    // Default `ignore_states=false` (SameState): different blockstate does NOT connect
    let diff_state = |p: IVec3| (p == IVec3::new(0, 1, 0)).then_some("yuushya:framed[axis=x]");
    assert!(matches!(
        solver
            .resolve_face(
                "yuushya:framed[axis=y]",
                Direction::North,
                IVec3::ZERO,
                Some(&framed),
                None,
                diff_state,
            )
            .unwrap(),
        CtmResolvedFace::Single(_)
    ));
    // With `ignore_states=true` (SameBlock): connects across different blockstates
    assert!(matches!(
        solver
            .resolve_face(
                "yuushya:framed[axis=y]",
                Direction::North,
                IVec3::ZERO,
                Some(&framed_in),
                None,
                diff_state,
            )
            .unwrap(),
        CtmResolvedFace::Quadrants(_)
    ));

    // `ctm_horizontal` + `connect_to: [minecraft:stone]`: right neighbor (-1,0,0) on North face -> tile 0 = BL [0,0.5,0.5,1]
    let stone_right = |p: IVec3| (p == IVec3::new(-1, 0, 0)).then_some("minecraft:stone");
    match solver
        .resolve_face(
            "yuushya:horiz",
            Direction::North,
            IVec3::ZERO,
            Some(&horiz),
            None,
            stone_right,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.0, 0.5, 0.5, 1.0]),
        other => panic!("expected Single(BL), got {other:?}"),
    }
}

#[test]
fn fusion_model_and_mcmeta_connections_predicate_tree() {
    use mtk_ctm::CtmResolvedFace;
    use mtk_resource::{MemoryPack, ResourceLocation, ResourcePackStack};

    let mut pack = MemoryPack::new("fusion_preds");
    // Model specifies `and(is_same_block, is_face_visible)` for `oak_planks_framed`
    pack.insert(
        "assets/minecraft/models/block/oak_planks.json",
        br#"{
            "loader": "fusion:model",
            "type": "connecting",
            "connections": {
                "type": "and",
                "predicates": [
                    {"type": "is_same_block"},
                    {"type": "is_face_visible"}
                ]
            },
            "parent": "minecraft:block/cube_all",
            "textures": {"all": "minecraft:block/oak_planks_framed"}
        }"#
        .to_vec(),
    );
    pack.insert(
        "assets/minecraft/textures/block/oak_planks_framed.png",
        fake_png_header(128, 128),
    );
    pack.insert(
        "assets/minecraft/textures/block/oak_planks_framed.png.mcmeta",
        br#"{"fusion":{"type":"connecting","layout":"full"}}"#.to_vec(),
    );

    let mut stack = ResourcePackStack::new();
    stack.append_pack(Box::new(pack));
    let solver = mtk_ctm::build_ctm_solver(&stack).expect("build fusion pred solver");
    let oak = ResourceLocation::new("minecraft", "block/oak_planks_framed");

    // Overhang at (0,1,-1) occludes North face of (0,1,0) -> `is_face_visible` returns false -> isolated (0,0)
    let occluded = |p: IVec3| {
        matches!((p.x, p.y, p.z), (0, 1, 0) | (0, 1, -1)).then_some("minecraft:oak_planks")
    };
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::North,
            IVec3::ZERO,
            Some(&oak),
            None,
            occluded,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.0, 0.0, 0.125, 0.125]),
        other => panic!("expected isolated (0,0), got {other:?}"),
    }

    // Without overhang, (0,1,0) is visible -> connects upward (OptiFine 36 -> Fusion (0,3) = [0, 0.375, 0.125, 0.5])
    let open = |p: IVec3| (p == IVec3::new(0, 1, 0)).then_some("minecraft:oak_planks");
    match solver
        .resolve_face(
            "minecraft:oak_planks",
            Direction::North,
            IVec3::ZERO,
            Some(&oak),
            None,
            open,
        )
        .unwrap()
    {
        CtmResolvedFace::Single(t) => assert_eq!(t.uv_rect, [0.0, 0.375, 0.125, 0.5]),
        other => panic!("expected up-only (0,3), got {other:?}"),
    }
}
