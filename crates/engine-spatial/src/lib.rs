//! Generic 2D/3D KD-Tree spatial indexing, O(1) uniform grid, and hysteresis AOI filtering.

pub mod aoi;
pub mod grid;
pub mod index;

pub use aoi::{AoiDiff, AoiTracker, AoiTracker2D, AoiTracker3D};
pub use grid::GridIndex2D;
pub use index::{SpatialHit, SpatialIndex, SpatialIndex2D, SpatialIndex3D};

#[cfg(test)]
mod edge_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
