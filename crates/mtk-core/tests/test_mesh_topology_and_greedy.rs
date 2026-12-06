use std::f32::consts::PI;

use mtk_core::attribute_constants::{
    ATTR_ANIM_FRAME_SIZE, ATTR_ANIM_TIMING, ATTR_BLOCK_X, ATTR_BLOCK_Y, ATTR_BLOCK_Z,
};
use mtk_core::{
    analyze_hard_edges, greedy_mesh_2d_mask, greedy_mesh_2d_values, greedy_span_1d, FaceAttributes,
    GreedyRect, MeshData, MESH_ATTRIBUTE_SPECS, RETIRED_MESH_ATTRIBUTES,
};

#[test]
fn test_analyze_hard_edges_cube() {
    let positions = vec![
        0.0, 0.0, 0.0, // 0
        1.0, 0.0, 0.0, // 1
        1.0, 1.0, 0.0, // 2
        0.0, 1.0, 0.0, // 3
        0.0, 0.0, 1.0, // 4
        1.0, 0.0, 1.0, // 5
        1.0, 1.0, 1.0, // 6
        0.0, 1.0, 1.0, // 7
    ];

    let edge_verts = vec![
        0, 1, 1, 2, 2, 3, 3, 0, // bottom 0..3
        4, 5, 5, 6, 6, 7, 7, 4, // top 4..7
        0, 4, 1, 5, 2, 6, 3, 7, // pillars 8..11
    ];

    let face_loop_starts = vec![0, 4, 8, 12, 16, 20];
    let face_loop_totals = vec![4, 4, 4, 4, 4, 4];
    let loop_verts = vec![
        0, 3, 2, 1, // bottom (-Z)
        4, 5, 6, 7, // top (+Z)
        0, 1, 5, 4, // front (-Y)
        2, 3, 7, 6, // back (+Y)
        0, 4, 7, 3, // left (-X)
        1, 2, 6, 5, // right (+X)
    ];

    let sharp_30_deg = 30.0 * PI / 180.0;
    let hard_mask = analyze_hard_edges(
        &positions,
        &edge_verts,
        &face_loop_starts,
        &face_loop_totals,
        &loop_verts,
        sharp_30_deg,
        None,
    );

    assert_eq!(hard_mask.len(), 12);
    assert!(hard_mask.iter().all(|&v| v == 1));

    let sharp_100_deg = 100.0 * PI / 180.0;
    let smooth_mask = analyze_hard_edges(
        &positions,
        &edge_verts,
        &face_loop_starts,
        &face_loop_totals,
        &loop_verts,
        sharp_100_deg,
        None,
    );
    assert!(smooth_mask.iter().all(|&v| v == 0));
}

#[test]
fn test_coplanar_quads_shared_edge_is_smooth() {
    let positions = vec![
        0.0, 0.0, 0.0, // 0
        1.0, 0.0, 0.0, // 1
        1.0, 1.0, 0.0, // 2
        0.0, 1.0, 0.0, // 3
        2.0, 0.0, 0.0, // 4
        2.0, 1.0, 0.0, // 5
    ];

    let edge_verts = vec![
        1, 2, // 0: Shared internal edge
        0, 1, // 1: Boundary
        2, 3, // 2: Boundary
        3, 0, // 3: Boundary
        1, 4, // 4: Boundary
        4, 5, // 5: Boundary
        5, 2, // 6: Boundary
    ];

    let face_loop_starts = vec![0, 4];
    let face_loop_totals = vec![4, 4];
    let loop_verts = vec![
        0, 1, 2, 3, // Quad 0
        1, 4, 5, 2, // Quad 1
    ];

    let mask = analyze_hard_edges(
        &positions,
        &edge_verts,
        &face_loop_starts,
        &face_loop_totals,
        &loop_verts,
        0.5,
        None,
    );

    assert_eq!(mask[0], 0, "Internal coplanar edge must be smooth");
    for i in 1..7 {
        assert_eq!(mask[i], 1, "Boundary edge {} must be hard", i);
    }
}

#[test]
fn test_greedy_mesh_empty_and_zero_size() {
    assert_eq!(greedy_mesh_2d_mask(&[], 0, 0), vec![]);
    assert_eq!(greedy_mesh_2d_mask(&[true; 4], 0, 4), vec![]);
    assert_eq!(greedy_mesh_2d_mask(&[false; 16], 4, 4), vec![]);
}

#[test]
fn test_greedy_mesh_full_solid() {
    let mask = vec![true; 16];
    let rects = greedy_mesh_2d_mask(&mask, 4, 4);
    assert_eq!(rects.len(), 1);
    assert_eq!(rects[0], GreedyRect::new(0, 0, 4, 4));
}

#[test]
fn test_greedy_mesh_single_pixel() {
    let mut mask = vec![false; 16];
    mask[5] = true;
    let rects = greedy_mesh_2d_mask(&mask, 4, 4);
    assert_eq!(rects.len(), 1);
    assert_eq!(rects[0], GreedyRect::new(1, 1, 1, 1));
}

#[test]
fn test_greedy_mesh_checkerboard() {
    let mut mask = vec![false; 16];
    for y in 0..4 {
        for x in 0..4 {
            if (x + y) % 2 == 0 {
                mask[y * 4 + x] = true;
            }
        }
    }
    let rects = greedy_mesh_2d_mask(&mask, 4, 4);
    assert_eq!(rects.len(), 8);
    for r in rects {
        assert_eq!(r.w, 1);
        assert_eq!(r.h, 1);
    }
}

#[test]
fn test_greedy_mesh_l_shape() {
    let mask = vec![
        true, false, false, //
        true, false, false, //
        true, true, true, //
    ];
    let rects = greedy_mesh_2d_mask(&mask, 3, 3);
    let total_area: u32 = rects.iter().map(|r| r.area()).sum();
    assert_eq!(total_area, 5);
    assert_eq!(rects.len(), 2);
}

#[test]
fn test_greedy_mesh_donut_hole() {
    let mask = vec![
        true, true, true, //
        true, false, true, //
        true, true, true, //
    ];
    let rects = greedy_mesh_2d_mask(&mask, 3, 3);
    let total_area: u32 = rects.iter().map(|r| r.area()).sum();
    assert_eq!(total_area, 8);
    assert_eq!(rects.len(), 4);
}

#[test]
fn test_greedy_mesh_values_partitions_distinct_colors() {
    let grid = vec![
        Some("A"),
        Some("B"), //
        Some("A"),
        Some("B"), //
    ];
    let rects = greedy_mesh_2d_values(&grid, 2, 2);
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[0], (GreedyRect::new(0, 0, 1, 2), "A"));
    assert_eq!(rects[1], (GreedyRect::new(1, 0, 1, 2), "B"));
}

#[test]
fn test_greedy_span_1d_cases() {
    assert_eq!(greedy_span_1d(&[]), vec![]);
    assert_eq!(greedy_span_1d(&[false, false]), vec![]);
    assert_eq!(greedy_span_1d(&[true, true, true]), vec![(0, 3)]);
    assert_eq!(
        greedy_span_1d(&[false, true, true, false, true]),
        vec![(1, 2), (4, 1)]
    );
}

#[test]
fn test_populate_standard_face_attributes_stays_within_schema() {
    let attrs = vec![FaceAttributes::new("minecraft:block/stone", 0)];
    let mut mesh = MeshData::new();
    mesh.populate_standard_face_attributes(&attrs, false);

    for name in mesh.custom_attributes.keys() {
        assert!(
            MESH_ATTRIBUTE_SPECS.iter().any(|spec| spec.name == name),
            "attribute {name} is not declared in MESH_ATTRIBUTE_SPECS"
        );
    }
    for name in RETIRED_MESH_ATTRIBUTES {
        assert!(
            mesh.get_custom_attribute(name).is_none(),
            "retired attribute {name} must not be emitted"
        );
    }
}

#[test]
fn test_standalone_faces_skip_world_and_animation_attributes() {
    let attrs = vec![FaceAttributes::new("minecraft:block/stone", 0)];
    let mut mesh = MeshData::new();
    mesh.populate_standard_face_attributes(&attrs, false);

    assert!(mesh.get_custom_attribute(ATTR_BLOCK_X).is_none());
    assert!(mesh.get_custom_attribute(ATTR_BLOCK_Y).is_none());
    assert!(mesh.get_custom_attribute(ATTR_BLOCK_Z).is_none());
    assert!(mesh.get_custom_attribute(ATTR_ANIM_TIMING).is_none());
    assert!(mesh.get_custom_attribute(ATTR_ANIM_FRAME_SIZE).is_none());
}

#[test]
fn test_world_faces_keep_block_coordinates() {
    let mut attr = FaceAttributes::new("minecraft:block/stone", 0);
    attr.block_pos = [1, 2, 3];
    let mut mesh = MeshData::new();
    mesh.populate_standard_face_attributes(&[attr], true);

    assert!(mesh.get_custom_attribute(ATTR_BLOCK_X).is_some());
    assert!(mesh.get_custom_attribute(ATTR_BLOCK_Y).is_some());
    assert!(mesh.get_custom_attribute(ATTR_BLOCK_Z).is_some());
}
