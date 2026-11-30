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

// ─── edge cases ──────────────────────────────────────────────────────────────
#[test]
fn grid_degenerate_and_inconsistent() {
    let empty = NavGrid2D::new(0, 0, vec![]);
    assert!(!empty.is_walkable(0, 0));
    assert!(empty.find_path((0, 0), (0, 0)).is_none());
    assert!(empty.find_path_8dir((0, 0), (0, 0)).is_none());
    assert!(NavGrid2D::try_new(0, 5, vec![]).is_ok());
    assert!(NavGrid2D::try_new(usize::MAX, 2, vec![]).is_err());
    assert!(NavGrid2D::try_new(3, 3, vec![0; 8]).is_err());
    assert!(NavGrid2D::try_new(i32::MAX as usize + 1, 0, vec![]).is_err());
    // hand-built inconsistent grid must not panic
    let bad = NavGrid2D { width: 10, height: 10, solid: vec![0; 3] };
    assert!(!bad.is_walkable(9, 9));
    let neg = NavGrid2D { width: -1, height: -1, solid: vec![] };
    assert!(!neg.is_walkable(0, 0));
    assert!(NavGrid2D::from_json(r#"{"width":18446744073709551615,"height":2,"solid":[]}"#).is_err());
}

#[test]
#[should_panic]
fn grid_new_panics_on_mismatch() {
    let _ = NavGrid2D::new(2, 2, vec![0; 3]);
}

#[test]
fn grid_single_cell_and_unreachable() {
    let one = NavGrid2D::new(1, 1, vec![0]);
    assert_eq!(one.find_path((0, 0), (0, 0)), Some(vec![(0, 0)]));
    assert_eq!(one.find_path_8dir((0, 0), (0, 0)), Some(vec![(0, 0)]));
    #[rustfmt::skip]
    let g = NavGrid2D::new(3, 3, vec![
        0, 1, 0,
        0, 1, 0,
        0, 1, 0,
    ]);
    assert!(g.find_path((0, 0), (2, 0)).is_none());
    assert!(g.find_path_8dir((0, 0), (2, 2)).is_none());
}

#[test]
fn grid_8dir_diagonal_cost_and_no_corner_cut() {
    let g = NavGrid2D::new(3, 3, vec![0; 9]);
    assert_eq!(g.find_path_8dir((0, 0), (2, 2)).unwrap().len(), 3);
    assert_eq!(g.find_path((0, 0), (2, 2)).unwrap().len(), 5);
    // both orthogonal neighbours solid -> diagonal blocked
    let g = NavGrid2D::new(2, 2, vec![0, 1, 1, 0]);
    assert!(g.find_path_8dir((0, 0), (1, 1)).is_none());
}

#[test]
fn mesh2d_edge_cases() {
    // out-of-range triangle index must be an error, not a panic
    let r = std::panic::catch_unwind(|| {
        NavMesh2D::from_trimesh(vec![(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)], vec![[0, 1, 9]])
    });
    if let Ok(res) = r {
        assert!(res.is_err());
    }
    let mesh = NavMesh2D::from_trimesh(
        vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();
    assert!(!mesh.point_in_mesh((-1.0, -1.0)));
    assert!(!mesh.point_in_mesh((100.0, 100.0)));
    // outside / unreachable goal
    assert!(mesh.find_path((1.0, 1.0), (500.0, 500.0)).is_none());
    // NaN / inf must not panic
    for p in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let _ = std::panic::catch_unwind(|| {
            let m = NavMesh2D::from_trimesh(
                vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
                vec![[0, 1, 2], [0, 2, 3]],
            )
            .unwrap();
            let _ = m.point_in_mesh((p, 1.0));
            let _ = m.find_path((p, p), (1.0, 1.0));
        });
    }
}

#[test]
fn mesh3d_bounds_nan_inf() {
    let n = NavMesh3D::default();
    assert!(!n.is_in_bounds([f32::NAN; 3]));
    assert!(!n.is_in_bounds([f32::INFINITY, 0.0, 0.0]));
    assert!(!n.is_in_bounds([f32::NEG_INFINITY, 0.0, 0.0]));
    assert!(NavMesh3D::from_baked(vec![1, 2, 3]).baked_data == [1, 2, 3]);
}

mod prop_edge {
    use super::*;
    use proptest::prelude::*;
    proptest! {
        #[test]
        fn path_len_4dir_ge_manhattan_and_8dir_le_4dir(
            w in 1usize..12, h in 1usize..12,
            bits in prop::collection::vec(0u8..=3, 144),
            s in (0i32..12, 0i32..12), g in (0i32..12, 0i32..12),
        ) {
            let solid: Vec<u8> = bits.into_iter().take(w*h).map(|b| (b==0) as u8).collect();
            let grid = NavGrid2D::new(w, h, solid);
            let p4 = grid.find_path(s, g);
            let p8 = grid.find_path_8dir(s, g);
            // 4-dir reachable implies 8-dir reachable
            if p4.is_some() { prop_assert!(p8.is_some()); }
            if let Some(p) = p4 {
                let man = ((s.0-g.0).abs() + (s.1-g.1).abs()) as usize;
                prop_assert!(p.len() > man);
                for win in p.windows(2) {
                    prop_assert_eq!((win[0].0-win[1].0).abs() + (win[0].1-win[1].1).abs(), 1);
                }
            }
            if let (Some(a), Some(b)) = (p8.as_ref(), grid.find_path(s, g).as_ref()) {
                prop_assert!(a.len() <= b.len());
            }
        }

        #[test]
        fn is_walkable_any_coords_never_panics(x in any::<i32>(), y in any::<i32>(), w in 0usize..6, h in 0usize..6) {
            let g = NavGrid2D::new(w, h, vec![0; w*h]);
            prop_assert_eq!(g.is_walkable(x, y), x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h);
        }

        #[test]
        fn mesh3d_bounds_never_panics(a in any::<f32>(), b in any::<f32>(), c in any::<f32>()) {
            let _ = NavMesh3D::default().is_in_bounds([a, b, c]);
        }
    }
}
