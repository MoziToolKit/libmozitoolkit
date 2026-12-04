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
use mtk_resource::{CtmMethod, CtmRule};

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
    use mtk_resource::{CtmResolvedFace, MemoryPack, ResourceLocation, ResourcePackStack};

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

    let solver = stack.build_ctm_solver().expect("build solver");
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
    assert_eq!(stack_active.load_ctm_rules().unwrap().len(), 1);

    // 2. With a higher pack overriding glass.png, resourceCondition fails and rule is dropped.
    let mut custom_pack = MemoryPack::new("custom_textures");
    custom_pack.insert("assets/minecraft/textures/block/glass.png", b"c".to_vec());
    let mut stack_overridden = ResourcePackStack::new();
    stack_overridden.append_pack(Box::new(custom_pack));
    stack_overridden.append_pack(Box::new(ctm_pack));
    stack_overridden.append_pack(Box::new(base));
    assert_eq!(stack_overridden.load_ctm_rules().unwrap().len(), 0);
}

#[test]
fn multipass_chaining_with_relative_match_tiles_matches_mizuno_pattern() {
    use mtk_resource::{CtmResolvedFace, CtmSolver, ResourceLocation};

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
    use mtk_resource::{CtmResolvedFace, CtmSolver, ResourceLocation};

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
    use mtk_resource::{CtmSolver, ResourceLocation};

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
    use mtk_resource::{CtmResolvedFace, MemoryPack, ResourceLocation, ResourcePackStack};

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
    let solver = stack.build_ctm_solver().expect("build fusion solver");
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
            assert_eq!(q[0].uv_rect, [0.0, 0.0, 0.2, 1.0]); // tile 0: isolated
            assert_eq!(q[1].uv_rect, [0.6, 0.0, 0.8, 1.0]); // tile 3: horizontal
            assert_eq!(q[2].uv_rect, [0.4, 0.0, 0.6, 1.0]); // tile 2: vertical
            assert_eq!(q[3].uv_rect, [0.2, 0.0, 0.4, 1.0]); // tile 1: inner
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
