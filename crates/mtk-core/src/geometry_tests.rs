use super::*;

#[test]
fn test_aabb2d_intersection() {
    let r1 = Aabb2d::from_min_max(0.0, 0.0, 1.0, 1.0);
    let r2 = Aabb2d::from_min_max(0.5, 0.5, 1.5, 1.5);
    let inter = r1.intersection(&r2).unwrap();
    assert_eq!(inter.min, Vec2::new(0.5, 0.5));
    assert_eq!(inter.max, Vec2::new(1.0, 1.0));
    assert_eq!(inter.area(), 0.25);
}

#[test]
fn test_unit_cube_normals() {
    for dir in Direction::ALL {
        let quad = Quad::unit_cube_face(dir);
        assert!(
            quad.normal.dot(dir.normal()) > 0.99,
            "Face normal mismatch for {:?}",
            dir
        );
    }
}

#[test]
fn test_mc_to_z_up_transforms() {
    let w = mc_world_to_z_up(10.0, 64.0, -20.0);
    assert_eq!(w, Vec3::new(10.0, 20.0, 64.0));
    let back = z_up_to_mc_world(w.x, w.y, w.z);
    assert_eq!(back, Vec3::new(10.0, 64.0, -20.0));
}

fn mat3_diff_sq(a: Mat3, b: Mat3) -> f32 {
    (a.x_axis - b.x_axis).length_squared()
        + (a.y_axis - b.y_axis).length_squared()
        + (a.z_axis - b.z_axis).length_squared()
}

#[test]
fn test_basis_matrices_orthogonality_and_invertibility() {
    assert!((MC_TO_Z_UP_BASIS.determinant() - 1.0).abs() < 1e-6);
    assert!((Z_UP_TO_MC_BASIS.determinant() - 1.0).abs() < 1e-6);
    let id1 = MC_TO_Z_UP_BASIS * Z_UP_TO_MC_BASIS;
    let id2 = Z_UP_TO_MC_BASIS * MC_TO_Z_UP_BASIS;
    assert!(mat3_diff_sq(id1, Mat3::IDENTITY) < 1e-6);
    assert!(mat3_diff_sq(id2, Mat3::IDENTITY) < 1e-6);
}

#[test]
fn test_rotation_basis_transformation_roundtrip() {
    use std::f32::consts::PI;
    let test_rotations = [
        Vec3::ZERO,
        Vec3::new(PI / 2.0, 0.0, 0.0),
        Vec3::new(0.0, PI, 0.0),
        Vec3::new(0.0, 0.0, PI / 4.0),
        Vec3::new(0.3, -0.7, 1.2),
    ];

    for r_mc in test_rotations {
        let r_z_up = mc_rotation_to_z_up(r_mc);
        let roundtrip = z_up_rotation_to_mc(r_z_up);
        let m_orig = Mat3::from_euler(EulerRot::XYZ, r_mc.x, r_mc.y, r_mc.z);
        let m_roundtrip = Mat3::from_euler(EulerRot::XYZ, roundtrip.x, roundtrip.y, roundtrip.z);
        assert!(
            mat3_diff_sq(m_orig, m_roundtrip) < 1e-4,
            "Rotation mismatch for original {:?}, got roundtrip {:?}",
            r_mc,
            roundtrip
        );
    }
}

#[test]
fn test_scale_basis_transformation() {
    let s_mc = Vec3::new(1.0, 2.0, 3.0);
    let s_z_up = mc_scale_to_z_up(s_mc);
    assert_eq!(s_z_up, Vec3::new(1.0, 3.0, 2.0));
    assert_eq!(z_up_scale_to_mc(s_z_up), s_mc);
}

#[test]
fn test_derive_quad_face_tangents() {
    for dir in Direction::ALL {
        let quad = Quad::unit_cube_face(dir);
        let (up, left) = derive_quad_face_tangents(&quad.vertices, &quad.uvs, dir, false);
        assert_eq!(
            (up, left),
            dir.canonical_face_tangents(),
            "Derived face tangents mismatch for {:?}",
            dir
        );
    }
}
