use super::*;

// ─── ADVERSARIAL: out-of-bounds A* must never panic or wrap coordinates ──────
#[test]
fn adversarial_out_of_bounds_path_queries_are_rejected() {
    let grid = NavGrid2D::new(3, 3, vec![0; 9]);
    assert!(grid.find_path((-5, -5), (0, 0)).is_none());
    assert!(grid.find_path((0, 0), (100, 100)).is_none());
    assert!(grid.find_path((i32::MIN, 0), (0, i32::MAX)).is_none());
    assert!(!grid.is_walkable(-1, 0));
    assert!(!grid.is_walkable(i32::MAX, i32::MIN));

    // Malformed JSON with wrong solid length must be an error, not a panic.
    let bad = r#"{"width":4,"height":4,"solid":[0,0,0]}"#;
    assert!(NavGrid2D::from_json(bad).is_err());
}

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

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_nav_grid_path_never_walks_through_solid_walls(
            w in 2usize..20,
            h in 2usize..20,
            bits in prop::collection::vec(0u8..=1u8, 400),
            sx in 0usize..20,
            sy in 0usize..20,
            gx in 0usize..20,
            gy in 0usize..20,
        ) {
            let sx = sx % w;
            let sy = sy % h;
            let gx = gx % w;
            let gy = gy % h;
            let solid: Vec<u8> = bits.into_iter().take(w * h).collect();
            let grid = NavGrid2D::new(w, h, solid.clone());

            if let Some(path) = grid.find_path_8dir((sx as i32, sy as i32), (gx as i32, gy as i32)) {
                prop_assert_eq!(path.first().copied(), Some((sx as i32, sy as i32)));
                prop_assert_eq!(path.last().copied(), Some((gx as i32, gy as i32)));
                for &(x, y) in &path {
                    prop_assert!(x >= 0 && (x as usize) < w);
                    prop_assert!(y >= 0 && (y as usize) < h);
                    prop_assert_eq!(solid[y as usize * w + x as usize], 0, "path stepped on solid cell ({}, {})", x, y);
                }
                for win in path.windows(2) {
                    let dx = (win[0].0 - win[1].0).abs();
                    let dy = (win[0].1 - win[1].1).abs();
                    prop_assert!(dx <= 1 && dy <= 1, "non-adjacent step: {:?} -> {:?}", win[0], win[1]);
                }
            }
        }

        #[test]
        fn proptest_nav_grid_out_of_bounds_never_panics(
            sx in any::<i32>(),
            sy in any::<i32>(),
            gx in any::<i32>(),
            gy in any::<i32>(),
        ) {
            let grid = NavGrid2D::new(8, 8, vec![0u8; 64]);
            let _ = grid.find_path_8dir((sx, sy), (gx, gy));
        }

        #[test]
        fn proptest_nav_grid_from_json_arbitrary_str_never_panics(s in ".*") {
            let _ = NavGrid2D::from_json(&s);
        }
    }
}
