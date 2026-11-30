//! Fast 2D tile-grid A* pathfinding (4-dir & corner-safe 8-dir) powered by `pathfinding` + `SmallVec`.

use pathfinding::prelude::astar;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum NavError {
    #[error("failed to parse nav grid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid grid dimensions: width={width}, height={height}, solid_len={solid_len}")]
    InvalidDimensions {
        width: usize,
        height: usize,
        solid_len: usize,
    },
}

/// 2D grid for bot/NPC A* pathfinding (`0` = walkable, non-zero = blocked).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NavGrid2D {
    pub width: i32,
    pub height: i32,
    pub solid: Vec<u8>,
}

impl NavGrid2D {
    /// Panicking constructor; prefer [`NavGrid2D::try_new`] for untrusted input.
    pub fn new(width: usize, height: usize, solid: Vec<u8>) -> Self {
        match Self::try_new(width, height, solid) {
            Ok(g) => g,
            Err(e) => panic!("{e}"),
        }
    }

    /// Fallible constructor: validates `solid.len() == width * height` (overflow-safe) and
    /// that both dimensions fit in `i32`.
    pub fn try_new(width: usize, height: usize, solid: Vec<u8>) -> Result<Self, NavError> {
        let err = || NavError::InvalidDimensions {
            width,
            height,
            solid_len: solid.len(),
        };
        if width > i32::MAX as usize
            || height > i32::MAX as usize
            || width.checked_mul(height) != Some(solid.len())
        {
            return Err(err());
        }
        Ok(Self {
            width: width as i32,
            height: height as i32,
            solid,
        })
    }

    pub fn from_json(json: &str) -> Result<Self, NavError> {
        #[derive(Deserialize)]
        struct RawGrid {
            width: usize,
            height: usize,
            solid: Vec<u8>,
        }
        let raw: RawGrid = serde_json::from_str(json)?;
        Self::try_new(raw.width, raw.height, raw.solid)
    }

    #[inline]
    pub fn is_walkable(&self, x: i32, y: i32) -> bool {
        // Unsigned compare rejects negatives; `get` keeps hand-built/deserialized
        // inconsistent grids from panicking; usize math avoids i32 overflow.
        if (x as u32) >= (self.width as u32) || (y as u32) >= (self.height as u32) {
            return false;
        }
        let idx = y as usize * self.width as usize + x as usize;
        self.solid.get(idx) == Some(&0)
    }

    /// 4-directional shortest path (zero-alloc `SmallVec` neighbors, Manhattan heuristic).
    pub fn find_path(&self, start: (i32, i32), goal: (i32, i32)) -> Option<Vec<(i32, i32)>> {
        if !self.is_walkable(start.0, start.1) || !self.is_walkable(goal.0, goal.1) {
            return None;
        }
        let result = astar(
            &start,
            |&(x, y)| {
                let mut next = SmallVec::<[((i32, i32), u32); 4]>::new();
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if self.is_walkable(nx, ny) {
                        next.push(((nx, ny), 1));
                    }
                }
                next
            },
            |&(x, y)| (goal.0 - x).unsigned_abs() + (goal.1 - y).unsigned_abs(),
            |&p| p == goal,
        );
        result.map(|(path, _)| path)
    }

    /// 8-directional corner-safe shortest path (straight cost 10, diagonal cost 14, octile heuristic).
    pub fn find_path_8dir(&self, start: (i32, i32), goal: (i32, i32)) -> Option<Vec<(i32, i32)>> {
        if !self.is_walkable(start.0, start.1) || !self.is_walkable(goal.0, goal.1) {
            return None;
        }
        let result = astar(
            &start,
            |&(x, y)| {
                let mut next = SmallVec::<[((i32, i32), u32); 8]>::new();
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x + dx;
                        let ny = y + dy;
                        if !self.is_walkable(nx, ny) {
                            continue;
                        }
                        let is_diag = dx != 0 && dy != 0;
                        // Prevent diagonal corner-cutting through adjacent solid walls
                        if is_diag && (!self.is_walkable(x + dx, y) || !self.is_walkable(x, y + dy))
                        {
                            continue;
                        }
                        next.push(((nx, ny), if is_diag { 14 } else { 10 }));
                    }
                }
                next
            },
            |&(x, y)| {
                let dx = (goal.0 - x).unsigned_abs();
                let dy = (goal.1 - y).unsigned_abs();
                10 * (dx + dy) - 6 * dx.min(dy)
            },
            |&p| p == goal,
        );
        result.map(|(path, _)| path)
    }
}
