use mtk_core::{calculate_uv_area, get_uv_bounds, get_uv_center, is_uv_collapsed, scale_uv, Vec2};

#[test]
fn test_uv_area_quad() {
    let quad = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(0.0, 1.0),
    ];
    assert!((calculate_uv_area(&quad) - 1.0).abs() < 1e-6);
}

#[test]
fn test_uv_bounds_and_center() {
    let quad = vec![
        Vec2::new(0.2, 0.3),
        Vec2::new(0.8, 0.3),
        Vec2::new(0.8, 0.7),
        Vec2::new(0.2, 0.7),
    ];
    let bounds = get_uv_bounds(&quad);
    assert!((bounds.min.x - 0.2).abs() < 1e-6);
    assert!((bounds.max.x - 0.8).abs() < 1e-6);
    assert!((bounds.min.y - 0.3).abs() < 1e-6);
    assert!((bounds.max.y - 0.7).abs() < 1e-6);
    assert!((bounds.width() - 0.6).abs() < 1e-6);
    assert!((bounds.height() - 0.4).abs() < 1e-6);

    let center = get_uv_center(&quad);
    assert!((center.x - 0.5).abs() < 1e-6);
    assert!((center.y - 0.5).abs() < 1e-6);
}

#[test]
fn test_uv_collapse_detection() {
    let collapsed_line = vec![
        Vec2::new(0.5, 0.5),
        Vec2::new(0.5, 0.5),
        Vec2::new(0.5, 0.5),
    ];
    assert!(is_uv_collapsed(&collapsed_line, None, None, None));

    let valid_quad = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(0.0, 1.0),
    ];
    assert!(!is_uv_collapsed(&valid_quad, None, None, None));
}

#[test]
fn test_scale_uv() {
    let quad = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(0.0, 1.0),
    ];
    let scaled = scale_uv(&quad, 0.5);
    assert!((scaled[0].x - 0.25).abs() < 1e-6);
    assert!((scaled[0].y - 0.25).abs() < 1e-6);
    assert!((scaled[2].x - 0.75).abs() < 1e-6);
    assert!((scaled[2].y - 0.75).abs() < 1e-6);
}
