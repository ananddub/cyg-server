use super::*;

#[test]
fn nav_grid_2d_astar_avoids_walls() {
    // 4x3 grid with a wall at (1,0) and (1,1)
    #[rustfmt::skip]
    let solid = vec![
        0, 1, 0, 0,
        0, 1, 0, 0,
        0, 0, 0, 0,
    ];
    let grid = NavGrid2D::new(4, 3, solid);

    let path = grid.find_path((0, 0), (2, 0)).expect("path around wall");
    assert_eq!(path.first(), Some(&(0, 0)));
    assert_eq!(path.last(), Some(&(2, 0)));
    assert!(!path.contains(&(1, 0)));
    assert!(!path.contains(&(1, 1)));

    // Blocked goal returns None
    assert!(grid.find_path((0, 0), (1, 0)).is_none());
}

#[test]
fn nav_grid_8dir_corner_safe_and_json_loader() {
    let json = r#"{
        "width": 3,
        "height": 3,
        "solid": [
            0, 1, 0,
            0, 0, 0,
            0, 0, 0
        ]
    }"#;
    let grid = NavGrid2D::from_json(json).unwrap();
    // (0,0) cannot cut diagonally to (1,1) if blocked? Wait: (1,0) is wall, (0,1) is open,
    // so corner-cutting check blocks (0,0)->(1,1) because (1,0) is solid!
    let path = grid.find_path_8dir((0, 0), (2, 0)).unwrap();
    assert_eq!(path.first(), Some(&(0, 0)));
    assert_eq!(path.last(), Some(&(2, 0)));
    // Must go down to (0,1) instead of cutting diagonally across wall (1,0)
    assert_eq!(path[1], (0, 1));

    let bad = NavGrid2D::from_json(r#"{"width": 2, "height": 2, "solid": [0]}"#);
    assert!(matches!(bad, Err(NavError::InvalidDimensions { .. })));
}

#[test]
fn nav_mesh_2d_trimesh_and_3d_bounds() {
    // Simple 10x10 square made of 2 triangles
    let mesh = NavMesh2D::from_trimesh(
        vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();

    assert!(mesh.point_in_mesh((5.0, 5.0)));
    let path = mesh.find_path((1.0, 1.0), (9.0, 9.0)).unwrap();
    assert!(!path.is_empty());

    let nav3 = NavMesh3D::default();
    assert!(!nav3.is_in_bounds([999_999.0, 0.0, 0.0]));
}
