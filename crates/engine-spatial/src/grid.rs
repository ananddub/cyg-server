//! O(1) Uniform Spatial Hash Grid for high-density 2D rooms (5,000+ entities) using `SmallVec`.

use engine_config::AoiConfig;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

/// O(1) 2D uniform spatial hash grid with stack-allocated cell buckets (`SmallVec<[u32; 8]>`).
pub struct GridIndex2D {
    cell_size: f64,
    inv_cell_size: f64,
    cells: FxHashMap<(i32, i32), SmallVec<[u32; 8]>>,
    entity_cells: FxHashMap<u32, (i32, i32)>,
    positions: FxHashMap<u32, [f64; 2]>,
}

impl GridIndex2D {
    pub fn new(cell_size: f64) -> Self {
        let cs = cell_size.max(1.0);
        Self {
            cell_size: cs,
            inv_cell_size: 1.0 / cs,
            cells: FxHashMap::default(),
            entity_cells: FxHashMap::default(),
            positions: FxHashMap::default(),
        }
    }

    pub fn from_config(cfg: &AoiConfig) -> Self {
        Self::new(cfg.cell_size as f64)
    }

    #[inline]
    fn cell_of(&self, pos: [f64; 2]) -> (i32, i32) {
        (
            (pos[0] * self.inv_cell_size).floor() as i32,
            (pos[1] * self.inv_cell_size).floor() as i32,
        )
    }

    /// Insert or move `entity_id`. Only mutates cell buckets when crossing a cell boundary.
    pub fn upsert(&mut self, entity_id: u32, pos: [f64; 2]) {
        self.positions.insert(entity_id, pos);
        let new_cell = self.cell_of(pos);

        if let Some(&old_cell) = self.entity_cells.get(&entity_id) {
            if old_cell == new_cell {
                return;
            }
            if let Some(bucket) = self.cells.get_mut(&old_cell)
                && let Some(idx) = bucket.iter().position(|&id| id == entity_id)
            {
                bucket.swap_remove(idx);
                if bucket.is_empty() {
                    self.cells.remove(&old_cell);
                }
            }
        }

        self.entity_cells.insert(entity_id, new_cell);
        self.cells.entry(new_cell).or_default().push(entity_id);
    }

    pub fn remove(&mut self, entity_id: u32) -> bool {
        self.positions.remove(&entity_id);
        let Some(old_cell) = self.entity_cells.remove(&entity_id) else {
            return false;
        };
        if let Some(bucket) = self.cells.get_mut(&old_cell)
            && let Some(idx) = bucket.iter().position(|&id| id == entity_id)
        {
            bucket.swap_remove(idx);
            if bucket.is_empty() {
                self.cells.remove(&old_cell);
            }
        }
        true
    }

    /// Query all entities within `radius` of `center` into a reusable `Vec<u32>`.
    pub fn query_radius_into(&self, center: [f64; 2], radius: f64, out: &mut Vec<u32>) {
        out.clear();
        if radius < 0.0 || self.positions.is_empty() {
            return;
        }
        let r_sq = radius * radius;
        let min_cell = self.cell_of([center[0] - radius, center[1] - radius]);
        let max_cell = self.cell_of([center[0] + radius, center[1] + radius]);

        for cx in min_cell.0..=max_cell.0 {
            for cy in min_cell.1..=max_cell.1 {
                if let Some(bucket) = self.cells.get(&(cx, cy)) {
                    for &id in bucket {
                        if let Some(&pos) = self.positions.get(&id) {
                            let dx = pos[0] - center[0];
                            let dy = pos[1] - center[1];
                            if dx * dx + dy * dy <= r_sq {
                                out.push(id);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Query all entities inside an axis-aligned bounding box `[min, max]`.
    pub fn query_aabb_into(&self, min: [f64; 2], max: [f64; 2], out: &mut Vec<u32>) {
        out.clear();
        if self.positions.is_empty() {
            return;
        }
        let min_cell = self.cell_of(min);
        let max_cell = self.cell_of(max);

        for cx in min_cell.0..=max_cell.0 {
            for cy in min_cell.1..=max_cell.1 {
                if let Some(bucket) = self.cells.get(&(cx, cy)) {
                    for &id in bucket {
                        if let Some(&pos) = self.positions.get(&id)
                            && pos[0] >= min[0]
                            && pos[0] <= max[0]
                            && pos[1] >= min[1]
                            && pos[1] <= max[1]
                        {
                            out.push(id);
                        }
                    }
                }
            }
        }
    }

    pub fn cell_size(&self) -> f64 {
        self.cell_size
    }

    pub fn len(&self) -> usize {
        self.positions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
        self.entity_cells.clear();
        self.positions.clear();
    }
}
