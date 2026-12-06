use glam::IVec3;
use mtk_core::Direction;
use mtk_ctm::{ConnectLogic, CtmMethod, CtmResolvedFace, CtmRule, CtmSolver};
use mtk_resource::ResourceLocation;

fn unwrap_single_loc(resolved: Option<CtmResolvedFace>) -> ResourceLocation {
    match resolved.expect("expected resolved CTM face") {
        CtmResolvedFace::Single(t) => t.location,
        other => panic!("expected Single, got {:?}", other),
    }
}

#[test]
fn test_ctm_properties_parsing() {
    let prop_content = r#"
matchTiles=stone dirt
method=ctm
tiles=0-46
connect=block
faces=sides
weight=10
"#;
    let rule = CtmRule::parse_properties(
        "optifine/ctm/stone_ctm.properties",
        "minecraft",
        prop_content,
    )
    .unwrap();

    assert_eq!(rule.name, "stone_ctm");
    assert_eq!(rule.priority, 10);
    assert_eq!(rule.method, CtmMethod::Full);
    assert_eq!(rule.tiles.len(), 47);
    assert_eq!(
        rule.tiles[0],
        Some(ResourceLocation::parse("minecraft:optifine/ctm/0").unwrap())
    );
    assert_eq!(
        rule.tiles[46],
        Some(ResourceLocation::parse("minecraft:optifine/ctm/46").unwrap())
    );
    assert_eq!(rule.match_tiles.len(), 2);
    assert_eq!(rule.connect_logic, ConnectLogic::SameBlock);
}

#[test]
fn test_ctm_horizontal_and_vertical() {
    let content_h = r#"
matchBlocks=minecraft:bookshelf
method=horizontal
tiles=0 1 2 3
"#;
    let rule_h =
        CtmRule::parse_properties("optifine/ctm/bookshelf.properties", "minecraft", content_h)
            .unwrap();
    let solver = CtmSolver::new(vec![rule_h]);

    let pos = IVec3::new(0, 0, 0);

    let get_left = |p: IVec3| {
        if p == IVec3::new(1, 0, 0) {
            Some("minecraft:bookshelf")
        } else {
            None
        }
    };
    let tile_left = unwrap_single_loc(solver.resolve_face(
        "minecraft:bookshelf",
        Direction::North,
        pos,
        None,
        None,
        get_left,
    ));
    assert_eq!(tile_left.path, "optifine/ctm/2");

    let get_right = |p: IVec3| {
        if p == IVec3::new(-1, 0, 0) {
            Some("minecraft:bookshelf")
        } else {
            None
        }
    };
    let tile_right = unwrap_single_loc(solver.resolve_face(
        "minecraft:bookshelf",
        Direction::North,
        pos,
        None,
        None,
        get_right,
    ));
    assert_eq!(tile_right.path, "optifine/ctm/0");
}

#[test]
fn test_ctm_repeat_method() {
    let content_repeat = r#"
matchBlocks=sandstone
method=repeat
width=2
height=2
tiles=0 1 2 3
"#;
    let rule_repeat = CtmRule::parse_properties(
        "optifine/ctm/sandstone.properties",
        "minecraft",
        content_repeat,
    )
    .unwrap();
    let solver = CtmSolver::new(vec![rule_repeat]);

    let dummy = |_: IVec3| None::<&str>;

    let t0 = unwrap_single_loc(solver.resolve_face(
        "minecraft:sandstone",
        Direction::North,
        IVec3::new(-1, 0, 0),
        None,
        None,
        dummy,
    ));
    assert_eq!(t0.path, "optifine/ctm/0");

    let t1 = unwrap_single_loc(solver.resolve_face(
        "minecraft:sandstone",
        Direction::North,
        IVec3::new(-2, 0, 0),
        None,
        None,
        dummy,
    ));
    assert_eq!(t1.path, "optifine/ctm/1");

    let t2 = unwrap_single_loc(solver.resolve_face(
        "minecraft:sandstone",
        Direction::North,
        IVec3::new(-1, -1, 0),
        None,
        None,
        dummy,
    ));
    assert_eq!(t2.path, "optifine/ctm/2");

    let t3 = unwrap_single_loc(solver.resolve_face(
        "minecraft:sandstone",
        Direction::North,
        IVec3::new(-2, -1, 0),
        None,
        None,
        dummy,
    ));
    assert_eq!(t3.path, "optifine/ctm/3");
}

#[test]
fn test_ctm_custom_mod_namespace() {
    let content = r#"
matchBlocks=create:cogwheel
method=horizontal
tiles=0 1 2 3
"#;
    let rule = CtmRule::parse_properties(
        "assets/create/optifine/ctm/cogwheel.properties",
        "create",
        content,
    )
    .unwrap();
    assert_eq!(rule.match_blocks[0].block, "create:cogwheel");
    assert_eq!(rule.tiles[0].as_ref().unwrap().namespace, "create");
    assert_eq!(
        rule.tiles[0].as_ref().unwrap().path,
        "assets/create/optifine/ctm/0"
    );

    let solver = CtmSolver::new(vec![rule]);
    let pos = IVec3::new(0, 0, 0);
    let get_block = |p: IVec3| {
        if p == IVec3::new(-1, 0, 0) {
            Some("create:cogwheel")
        } else {
            None
        }
    };
    let tile = unwrap_single_loc(solver.resolve_face(
        "create:cogwheel",
        Direction::North,
        pos,
        None,
        None,
        get_block,
    ));
    assert_eq!(tile.to_string(), "create:assets/create/optifine/ctm/0");
}

#[test]
fn test_full_47_ctm_glass_all_directions() {
    let tiles_str = (0..=46)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let content = format!(
        "matchBlocks=glass\nmethod=ctm\ntiles={}\nconnect=block\n",
        tiles_str
    );
    let rule = CtmRule::parse_properties(
        "optifine/ctm/default/glass.properties",
        "minecraft",
        &content,
    )
    .unwrap();
    let solver = CtmSolver::new(vec![rule]);

    let pos = IVec3::new(0, 0, 0);

    let check = |face: Direction, neighbor_offset: IVec3| -> usize {
        let get_b = |p: IVec3| {
            if p == pos + neighbor_offset {
                Some("minecraft:glass")
            } else {
                None
            }
        };
        let tile =
            unwrap_single_loc(solver.resolve_face("minecraft:glass", face, pos, None, None, get_b));
        tile.path
            .strip_prefix("optifine/ctm/default/")
            .unwrap()
            .parse::<usize>()
            .unwrap()
    };

    let no_neighbor = |_: IVec3| None::<&str>;
    let t0 = unwrap_single_loc(solver.resolve_face(
        "minecraft:glass",
        Direction::North,
        pos,
        None,
        None,
        no_neighbor,
    ));
    assert_eq!(t0.path, "optifine/ctm/default/0");

    assert_eq!(check(Direction::North, IVec3::new(1, 0, 0)), 3);
    assert_eq!(check(Direction::North, IVec3::new(-1, 0, 0)), 1);
    assert_eq!(check(Direction::North, IVec3::new(0, 1, 0)), 36);
    assert_eq!(check(Direction::North, IVec3::new(0, -1, 0)), 12);

    assert_eq!(check(Direction::South, IVec3::new(-1, 0, 0)), 3);
    assert_eq!(check(Direction::South, IVec3::new(1, 0, 0)), 1);
    assert_eq!(check(Direction::South, IVec3::new(0, 1, 0)), 36);
    assert_eq!(check(Direction::South, IVec3::new(0, -1, 0)), 12);

    assert_eq!(check(Direction::East, IVec3::new(0, 0, 1)), 3);
    assert_eq!(check(Direction::East, IVec3::new(0, 0, -1)), 1);
    assert_eq!(check(Direction::East, IVec3::new(0, 1, 0)), 36);
    assert_eq!(check(Direction::East, IVec3::new(0, -1, 0)), 12);

    assert_eq!(check(Direction::West, IVec3::new(0, 0, -1)), 3);
    assert_eq!(check(Direction::West, IVec3::new(0, 0, 1)), 1);
    assert_eq!(check(Direction::West, IVec3::new(0, 1, 0)), 36);
    assert_eq!(check(Direction::West, IVec3::new(0, -1, 0)), 12);

    assert_eq!(check(Direction::Up, IVec3::new(-1, 0, 0)), 3);
    assert_eq!(check(Direction::Up, IVec3::new(1, 0, 0)), 1);
    assert_eq!(check(Direction::Up, IVec3::new(0, 0, -1)), 36);
    assert_eq!(check(Direction::Up, IVec3::new(0, 0, 1)), 12);

    assert_eq!(check(Direction::Down, IVec3::new(-1, 0, 0)), 3);
    assert_eq!(check(Direction::Down, IVec3::new(1, 0, 0)), 1);
    assert_eq!(check(Direction::Down, IVec3::new(0, 0, 1)), 36);
    assert_eq!(check(Direction::Down, IVec3::new(0, 0, -1)), 12);
}

#[test]
fn test_optifine_match_tiles_strips_textures_prefix() {
    let content = r#"
matchTiles=yuushya:textures/block_/framed_raw_wood/acacia
connectTiles=yuushya:textures/block_/framed_raw_wood/acacia.png
method=ctm_compact
tiles=0-4
"#;
    let rule = CtmRule::parse_properties(
        "optifine/ctm/compact/framed_acacia/a.properties",
        "yuushya",
        content,
    )
    .unwrap();
    assert_eq!(
        rule.match_tiles,
        vec![ResourceLocation::new(
            "yuushya",
            "block_/framed_raw_wood/acacia"
        )]
    );
    assert_eq!(
        rule.connect_logic,
        ConnectLogic::Textures(vec![ResourceLocation::new(
            "yuushya",
            "block_/framed_raw_wood/acacia"
        )])
    );
}

#[test]
fn test_ctm_compact_four_quadrant_resolution() {
    let rule = CtmRule::parse_properties(
        "optifine/ctm/compact/glass.properties",
        "minecraft",
        "matchBlocks=minecraft:glass\nmethod=ctm_compact\ntiles=0-4\n",
    )
    .unwrap();
    let solver = CtmSolver::new(vec![rule]);
    let pos = IVec3::ZERO;

    let isolated = solver
        .resolve_face("minecraft:glass", Direction::North, pos, None, None, |_| {
            None::<&str>
        })
        .unwrap();
    assert_eq!(
        unwrap_single_loc(Some(isolated)).path,
        "optifine/ctm/compact/0"
    );

    let get_2x2_tl = |p: IVec3| {
        matches!((p.x, p.y, p.z), (-1, 0, 0) | (0, -1, 0) | (-1, -1, 0))
            .then_some("minecraft:glass")
    };
    match solver
        .resolve_face(
            "minecraft:glass",
            Direction::North,
            pos,
            None,
            None,
            get_2x2_tl,
        )
        .unwrap()
    {
        CtmResolvedFace::Quadrants(q) => {
            assert_eq!(
                q[0].as_ref().unwrap().location.path,
                "optifine/ctm/compact/0"
            );
            assert_eq!(
                q[1].as_ref().unwrap().location.path,
                "optifine/ctm/compact/3"
            );
            assert_eq!(
                q[2].as_ref().unwrap().location.path,
                "optifine/ctm/compact/2"
            );
            assert_eq!(
                q[3].as_ref().unwrap().location.path,
                "optifine/ctm/compact/1"
            );
        }
        other => panic!("expected Quadrants, got {:?}", other),
    }

    let get_l_shape =
        |p: IVec3| matches!((p.x, p.y, p.z), (-1, 0, 0) | (0, -1, 0)).then_some("minecraft:glass");
    match solver
        .resolve_face(
            "minecraft:glass",
            Direction::North,
            pos,
            None,
            None,
            get_l_shape,
        )
        .unwrap()
    {
        CtmResolvedFace::Quadrants(q) => {
            assert_eq!(
                q[3].as_ref().unwrap().location.path,
                "optifine/ctm/compact/4"
            );
        }
        other => panic!("expected Quadrants, got {:?}", other),
    }
}

fn make_solver(properties: &str) -> CtmSolver {
    let rule = CtmRule::parse_properties("optifine/ctm/test.properties", "minecraft", properties)
        .expect("rule must parse");
    CtmSolver::new(vec![rule])
}

#[test]
fn applies_to_state_matches_block_rules_with_and_without_properties() {
    let solver = make_solver("matchBlocks=minecraft:bookshelf\nmethod=horizontal\ntiles=0-3\n");
    assert!(solver.applies_to_state("minecraft:bookshelf"));
    assert!(solver.applies_to_state("minecraft:bookshelf[waterlogged=false]"));
    assert!(solver.applies_to_state("bookshelf"));
    assert!(!solver.applies_to_state("minecraft:stone"));
    assert!(!solver.applies_to_state("minecraft:oak_bookshelf"));
}

#[test]
fn applies_to_state_matches_tile_rules_through_the_mesher_base_tile() {
    let solver = make_solver("matchTiles=glass\nmethod=ctm\ntiles=0-46\n");
    assert!(solver.applies_to_state("minecraft:glass"));
    assert!(!solver.applies_to_state("minecraft:black_stained_glass"));
    assert!(!solver.applies_to_state("minecraft:oak_door"));
}

#[test]
fn empty_solver_never_applies() {
    let solver = CtmSolver::new(Vec::new());
    assert!(!solver.applies_to_state("minecraft:glass"));
}
