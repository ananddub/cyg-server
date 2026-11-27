# `engine-spatial`

Generic 2D/3D KD-Tree spatial indexing (`kiddo`), $O(1)$ uniform grid indexing, and hysteresis Area of Interest (AOI) filtering.

---

## Architecture & Purpose

`engine-spatial` powers fast server-side interest management so clients only receive state updates for nearby entities:
- **KD-Tree Index (`index.rs`):** Dimension-generic `SpatialIndex<K>` (`SpatialIndex2D`, `SpatialIndex3D`) with radius queries and Top-K nearest neighbor queries (`query_top_k_into`) plus overflow bucket handling for coincident points.
- **Uniform Grid (`grid.rs`):** $O(1)$ spatial hash `GridIndex2D` for fast broad-phase lookups.
- **Hysteresis AOI (`aoi.rs`):** `AoiTracker2D` / `AoiTracker3D` with `exit_radius >= enter_radius` (15% buffer from `AoiConfig`) producing zero-allocation `AoiDiff` (`entered`, `stayed`, `left`) to prevent boundary flicker.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting `SpatialIndex`, `GridIndex2D`, `AoiTracker`, `AoiDiff`, `SpatialHit`. |
| [`src/index.rs`](src/index.rs) | `SpatialIndex<K>`, `SpatialIndex2D`, `SpatialIndex3D`, `SpatialHit`. |
| [`src/grid.rs`](src/grid.rs) | `GridIndex2D` uniform grid spatial index. |
| [`src/aoi.rs`](src/aoi.rs) | `AoiTracker<K>`, `AoiTracker2D`, `AoiTracker3D`, `AoiDiff`. |

---

## Testing

```bash
cargo test -p engine-spatial
```
