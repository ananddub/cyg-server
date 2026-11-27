# `engine-nav`

2D/3D navigation mesh pathfinding (`polyanya` / `rerecast`) and zero-allocation A* tile-grid pathfinding.

---

## Architecture & Purpose

`engine-nav` powers server-authoritative AI/NPC movement and path validation inside rooms, supporting both continuous navmeshes and fast discrete 2D grids.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting `NavGrid2D`, `NavError`, `NavMesh2D`, `NavMesh3D`. |
| [`src/grid2d.rs`](src/grid2d.rs) | `NavGrid2D` — zero-allocation 2D tile-grid A* pathfinder with obstacle masking. |
| [`src/nav2d.rs`](src/nav2d.rs) | `NavMesh2D` — 2D polygonal navigation mesh pathfinding via `polyanya`. |
| [`src/nav3d.rs`](src/nav3d.rs) | `NavMesh3D` — 3D navigation mesh generation and path queries. |

---

## Testing

```bash
cargo test -p engine-nav
```
