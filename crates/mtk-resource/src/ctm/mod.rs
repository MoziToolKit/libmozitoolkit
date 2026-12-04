mod algorithms;
pub(crate) mod mcmeta;
pub(crate) mod parser;
pub(crate) mod predicates;
mod solver;
mod tables;
mod types;

use parser::parse_ctm_properties;

pub use solver::{CtmSolver, NeighborSolidLookup, NeighborTileLookup};
pub use types::{
    extract_block_name, extract_state_axis, BlockMatch, ConnectLogic, CtmConnectPredicate,
    CtmMethod, CtmOrientationMode, CtmOverlayLayer, CtmResolvedFace, CtmRule, CtmSymmetry,
    CtmTileRef,
};

impl CtmRule {
    /// Parse an OptiFine / Continuity `.properties` file into a `CtmRule`.
    #[inline]
    pub fn parse_properties(source_path: &str, namespace: &str, content: &str) -> Option<Self> {
        parse_ctm_properties(source_path, namespace, content)
    }
}

#[cfg(test)]
mod tests {
    use super::tables::CTM_47_LOOKUP;
    use super::*;

    fn unwrap_single_loc(resolved: Option<CtmResolvedFace>) -> crate::identifier::ResourceLocation {
        match resolved.expect("expected resolved CTM face") {
            CtmResolvedFace::Single(t) => t.location,
            other => panic!("expected Single, got {:?}", other),
        }
    }

    #[test]
    fn test_ctm_47_lookup_table() {
        assert_eq!(CTM_47_LOOKUP[0b00000000], 0);
        assert_eq!(CTM_47_LOOKUP[0b11111111], 26);
        assert_eq!(CTM_47_LOOKUP[0b01010101], 46);
        // Corner degeneration: top-left corner isolated without top or left -> should map to 0
        assert_eq!(CTM_47_LOOKUP[0b10000000], 0);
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

        // Query bookshelf face
        use glam::IVec3;
        use mtk_core::Direction;
        let pos = IVec3::new(0, 0, 0);

        // North face: looking in +Z direction.
        // East (+X) is to the LEFT.
        // West (-X) is to the RIGHT.

        // 1. Neighbor at (1, 0, 0) (East = left) -> left connected -> tile 2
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

        // 2. Neighbor at (-1, 0, 0) (West = right) -> right connected -> tile 0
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

        use glam::IVec3;
        use mtk_core::Direction;
        let dummy = |_: IVec3| None::<&str>;

        // Continuity RepeatSpriteProvider on North face: spriteX = -x - 1, spriteY = -y
        // (-1, 0, 0) -> u=0, v=0 -> tile 0
        let t0 = unwrap_single_loc(solver.resolve_face(
            "minecraft:sandstone",
            Direction::North,
            IVec3::new(-1, 0, 0),
            None,
            None,
            dummy,
        ));
        assert_eq!(t0.path, "optifine/ctm/0");

        // (-2, 0, 0) -> Right (West) -> u=1, v=0 -> tile 1
        let t1 = unwrap_single_loc(solver.resolve_face(
            "minecraft:sandstone",
            Direction::North,
            IVec3::new(-2, 0, 0),
            None,
            None,
            dummy,
        ));
        assert_eq!(t1.path, "optifine/ctm/1");

        // (-1, -1, 0) -> Down -> u=0, v=1 -> tile 2
        let t2 = unwrap_single_loc(solver.resolve_face(
            "minecraft:sandstone",
            Direction::North,
            IVec3::new(-1, -1, 0),
            None,
            None,
            dummy,
        ));
        assert_eq!(t2.path, "optifine/ctm/2");

        // (-2, -1, 0) -> Right + Down -> u=1, v=1 -> tile 3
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
        let pos = glam::IVec3::new(0, 0, 0);
        // Neighbor at (-1, 0, 0) (West = right of North face) -> right connected -> tile 0
        let get_block = |p: glam::IVec3| {
            if p == glam::IVec3::new(-1, 0, 0) {
                Some("create:cogwheel")
            } else {
                None
            }
        };
        let tile = unwrap_single_loc(solver.resolve_face(
            "create:cogwheel",
            mtk_core::Direction::North,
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

        use glam::IVec3;
        use mtk_core::Direction;
        let pos = IVec3::new(0, 0, 0);

        // Helper to resolve face with a single neighbor
        let check = |face: Direction, neighbor_offset: IVec3| -> usize {
            let get_b = |p: IVec3| {
                if p == pos + neighbor_offset {
                    Some("minecraft:glass")
                } else {
                    None
                }
            };
            let tile = unwrap_single_loc(solver.resolve_face(
                "minecraft:glass",
                face,
                pos,
                None,
                None,
                get_b,
            ));
            tile.path
                .strip_prefix("optifine/ctm/default/")
                .unwrap()
                .parse::<usize>()
                .unwrap()
        };

        // No connections -> Tile 0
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

        // NORTH face: left is East (+X), right is West (-X), up is Up (+Y), down is Down (-Y)
        assert_eq!(check(Direction::North, IVec3::new(1, 0, 0)), 3); // Left connected -> Tile 3
        assert_eq!(check(Direction::North, IVec3::new(-1, 0, 0)), 1); // Right connected -> Tile 1
        assert_eq!(check(Direction::North, IVec3::new(0, 1, 0)), 36); // Up connected -> Tile 36
        assert_eq!(check(Direction::North, IVec3::new(0, -1, 0)), 12); // Down connected -> Tile 12

        // SOUTH face: left is West (-X), right is East (+X)
        assert_eq!(check(Direction::South, IVec3::new(-1, 0, 0)), 3); // Left connected -> Tile 3
        assert_eq!(check(Direction::South, IVec3::new(1, 0, 0)), 1); // Right connected -> Tile 1
        assert_eq!(check(Direction::South, IVec3::new(0, 1, 0)), 36); // Up connected -> Tile 36
        assert_eq!(check(Direction::South, IVec3::new(0, -1, 0)), 12); // Down connected -> Tile 12

        // EAST face: left is South (+Z), right is North (-Z)
        assert_eq!(check(Direction::East, IVec3::new(0, 0, 1)), 3); // Left connected -> Tile 3
        assert_eq!(check(Direction::East, IVec3::new(0, 0, -1)), 1); // Right connected -> Tile 1
        assert_eq!(check(Direction::East, IVec3::new(0, 1, 0)), 36); // Up connected -> Tile 36
        assert_eq!(check(Direction::East, IVec3::new(0, -1, 0)), 12); // Down connected -> Tile 12

        // WEST face: left is North (-Z), right is South (+Z)
        assert_eq!(check(Direction::West, IVec3::new(0, 0, -1)), 3); // Left connected -> Tile 3
        assert_eq!(check(Direction::West, IVec3::new(0, 0, 1)), 1); // Right connected -> Tile 1
        assert_eq!(check(Direction::West, IVec3::new(0, 1, 0)), 36); // Up connected -> Tile 36
        assert_eq!(check(Direction::West, IVec3::new(0, -1, 0)), 12); // Down connected -> Tile 12

        // UP face: left is West (-X), right is East (+X), up is North (-Z), down is South (+Z)
        assert_eq!(check(Direction::Up, IVec3::new(-1, 0, 0)), 3); // Left connected -> Tile 3
        assert_eq!(check(Direction::Up, IVec3::new(1, 0, 0)), 1); // Right connected -> Tile 1
        assert_eq!(check(Direction::Up, IVec3::new(0, 0, -1)), 36); // Up connected -> Tile 36
        assert_eq!(check(Direction::Up, IVec3::new(0, 0, 1)), 12); // Down connected -> Tile 12

        // DOWN face: left is West (-X), right is East (+X), up is South (+Z), down is North (-Z)
        assert_eq!(check(Direction::Down, IVec3::new(-1, 0, 0)), 3); // Left connected -> Tile 3
        assert_eq!(check(Direction::Down, IVec3::new(1, 0, 0)), 1); // Right connected -> Tile 1
        assert_eq!(check(Direction::Down, IVec3::new(0, 0, 1)), 36); // Up connected -> Tile 36
        assert_eq!(check(Direction::Down, IVec3::new(0, 0, -1)), 12); // Down connected -> Tile 12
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
            vec![crate::identifier::ResourceLocation::new(
                "yuushya",
                "block_/framed_raw_wood/acacia"
            )]
        );
        assert_eq!(
            rule.connect_logic,
            ConnectLogic::Textures(vec![crate::identifier::ResourceLocation::new(
                "yuushya",
                "block_/framed_raw_wood/acacia"
            )])
        );
    }

    #[test]
    fn test_ctm_compact_four_quadrant_resolution() {
        use glam::IVec3;
        use mtk_core::Direction;

        let rule = CtmRule::parse_properties(
            "optifine/ctm/compact/glass.properties",
            "minecraft",
            "matchBlocks=minecraft:glass\nmethod=ctm_compact\ntiles=0-4\n",
        )
        .unwrap();
        let solver = CtmSolver::new(vec![rule]);
        let pos = IVec3::ZERO;

        // 1. Isolated -> collapses to Single(tile 0)
        let isolated = solver
            .resolve_face("minecraft:glass", Direction::North, pos, None, None, |_| {
                None::<&str>
            })
            .unwrap();
        assert_eq!(
            unwrap_single_loc(Some(isolated)).path,
            "optifine/ctm/compact/0"
        );

        // 2. Top-left of a 2x2 square on North face (right = West(-X), down = Down(-Y), diag = (-1,-1,0))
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
                ); // TL: isolated
                assert_eq!(
                    q[1].as_ref().unwrap().location.path,
                    "optifine/ctm/compact/3"
                ); // TR: horizontal
                assert_eq!(
                    q[2].as_ref().unwrap().location.path,
                    "optifine/ctm/compact/2"
                ); // BL: vertical
                assert_eq!(
                    q[3].as_ref().unwrap().location.path,
                    "optifine/ctm/compact/1"
                ); // BR: full inner
            }
            other => panic!("expected Quadrants, got {:?}", other),
        }

        // 3. L-shape missing diagonal (-1, -1, 0) -> BR quadrant uses tile 4 (inner corner dot)
        let get_l_shape = |p: IVec3| {
            matches!((p.x, p.y, p.z), (-1, 0, 0) | (0, -1, 0)).then_some("minecraft:glass")
        };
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

    #[test]
    fn test_chisel_ctm_mcmeta_types_and_proxy() {
        use super::mcmeta::{finalize_chisel_entries, parse_chisel_ctm_mcmeta};
        use crate::identifier::ResourceLocation;
        use glam::IVec3;
        use mtk_core::Direction;

        let framed = ResourceLocation::new("yuushya", "block_/framed_bricks");
        let e_ctm = parse_chisel_ctm_mcmeta(
            &framed,
            "assets/yuushya/textures/block_/framed_bricks.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"type":"CTM","textures":["yuushya:block_/framed_bricks_ctm"]}}"#,
        )
        .unwrap();

        let bb_ctm = ResourceLocation::new("yuushya", "0extra/blackboard_ctm");
        let e_pat = parse_chisel_ctm_mcmeta(
            &bb_ctm,
            "assets/yuushya/textures/0extra/blackboard_ctm.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"type":"pattern","extra":{"width":2,"height":2}}}"#,
        )
        .unwrap();

        let bb_base = ResourceLocation::new("yuushya", "0extra/blackboard");
        let e_proxy = parse_chisel_ctm_mcmeta(
            &bb_base,
            "assets/yuushya/textures/0extra/blackboard.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"proxy":"yuushya:0extra/blackboard_ctm"}}"#,
        )
        .unwrap();

        let curtain = ResourceLocation::new("yuushya", "0extra/curtain_cyan");
        let e_pillar = parse_chisel_ctm_mcmeta(
            &curtain,
            "assets/yuushya/textures/0extra/curtain_cyan.png.mcmeta",
            br#"{"ctm":{"ctm_version":1,"type":"pillar","textures":["yuushya:0extra/curtain_cyan_vertical"]}}"#,
        )
        .unwrap();

        let rules = finalize_chisel_entries(vec![e_ctm, e_pat, e_proxy, e_pillar]);
        let solver = CtmSolver::new(rules);

        // Framed bricks connected on right + down + diag -> 4-quadrant with sprite-sheet sub-rects
        let get_2x2 = |p: IVec3| {
            matches!((p.x, p.y, p.z), (-1, 0, 0) | (0, -1, 0) | (-1, -1, 0))
                .then_some("yuushya:framed_bricks")
        };
        match solver
            .resolve_face(
                "yuushya:framed_bricks",
                Direction::North,
                IVec3::ZERO,
                Some(&framed),
                None,
                get_2x2,
            )
            .unwrap()
        {
            CtmResolvedFace::Quadrants(q) => {
                assert_eq!(q[0].as_ref().unwrap().location, framed);
                assert_eq!(q[0].as_ref().unwrap().uv_rect, [0.0, 0.0, 1.0, 1.0]);
                assert_eq!(q[1].as_ref().unwrap().uv_rect, [0.0, 0.5, 0.5, 1.0]); // BL cell = horizontal
                assert_eq!(q[2].as_ref().unwrap().uv_rect, [0.5, 0.0, 1.0, 0.5]); // TR cell = vertical
                assert_eq!(q[3].as_ref().unwrap().uv_rect, [0.0, 0.0, 0.5, 0.5]);
                // TL cell = inner
            }
            other => panic!("expected Quadrants, got {:?}", other),
        }

        // Proxy blackboard resolves to blackboard_ctm pattern sub-rect (North: sx = -x - 1)
        match solver
            .resolve_face(
                "yuushya:blackboard",
                Direction::North,
                IVec3::new(-1, 0, 0),
                Some(&bb_base),
                None,
                |_| None::<&str>,
            )
            .unwrap()
        {
            CtmResolvedFace::Single(t) => {
                assert_eq!(t.location, bb_ctm);
                assert_eq!(t.uv_rect, [0.0, 0.0, 0.5, 0.5]);
            }
            other => panic!("expected Single, got {:?}", other),
        }

        // Pillar curtain connected above only -> bottom tile = BR [0.5, 0.5, 1.0, 1.0]
        match solver
            .resolve_face(
                "yuushya:curtain_cyan",
                Direction::North,
                IVec3::ZERO,
                Some(&curtain),
                None,
                |p| (p == IVec3::new(0, 1, 0)).then_some("yuushya:curtain_cyan"),
            )
            .unwrap()
        {
            CtmResolvedFace::Single(t) => {
                assert_eq!(t.location.path, "0extra/curtain_cyan_vertical");
                assert_eq!(t.uv_rect, [0.5, 0.5, 1.0, 1.0]);
            }
            other => panic!("expected Single, got {:?}", other),
        }
    }
}
