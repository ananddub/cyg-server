//! Bolero fuzzing & property harnesses for `engine-nav` pathfinding & JSON loaders.

use engine_nav::NavGrid2D;

#[test]
fn fuzz_nav_grid_2d_from_json_never_panics() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Ok(s) = std::str::from_utf8(bytes) {
            let _ = NavGrid2D::from_json(s);
        }
    });
}

#[test]
fn fuzz_nav_grid_2d_astar_valid_paths() {
    bolero::check!()
        .with_type::<(u8, u8, Vec<u8>, (u8, u8), (u8, u8))>()
        .for_each(|(w_raw, h_raw, cells, start, goal)| {
            let w = ((w_raw % 24) + 1) as usize;
            let h = ((h_raw % 24) + 1) as usize;
            let mut solid = vec![0u8; w * h];
            for (i, &b) in cells.iter().take(w * h).enumerate() {
                solid[i] = if b % 4 == 0 { 1 } else { 0 };
            }
            let grid = NavGrid2D::new(w, h, solid);
            let s = ((start.0 as usize % w) as i32, (start.1 as usize % h) as i32);
            let g = ((goal.0 as usize % w) as i32, (goal.1 as usize % h) as i32);

            if let Some(path) = grid.find_path(s, g) {
                assert!(!path.is_empty());
                assert_eq!(path.first().copied(), Some(s));
                assert_eq!(path.last().copied(), Some(g));
                for &(x, y) in &path {
                    assert!(grid.is_walkable(x, y));
                }
            }
            if let Some(path8) = grid.find_path_8dir(s, g) {
                assert_eq!(path8.first().copied(), Some(s));
                assert_eq!(path8.last().copied(), Some(g));
            }
        });
}
