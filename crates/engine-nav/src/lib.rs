//! 2D/3D navigation mesh (`polyanya` / `rerecast`) and zero-alloc A* tile-grid pathfinding.

pub mod grid2d;
pub mod nav2d;
pub mod nav3d;

pub use grid2d::{NavError, NavGrid2D};
pub use nav2d::NavMesh2D;
pub use nav3d::NavMesh3D;

#[cfg(test)]
mod tests;
