//! O(1) Uniform Spatial Hash Grid for high-density 2D rooms (5,000+ entities) using `SmallVec`.

use engine_config::AoiConfig;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

type Cell = (i32, i32);
type Bucket = SmallVec<[(u32, [f64; 2]); 4]>;

/// O(1) 2D uniform spatial hash grid. Buckets store `(id, pos)` inline so queries
/// never need a second hash lookup per candidate.
pub struct GridIndex2D {
    cell_size: f64,
    inv_cell_size: f64,
    cells: FxHashMap<Cell, Bucket>,
    entities: FxHashMap<u32, Cell>,
}

impl GridIndex2D {
    pub fn new(cell_size: f64) -> Self {
        // `max` also maps NaN to 1.0.
        let cs = cell_size.max(1.0);
        Self {
            cell_size: cs,
            inv_cell_size: 1.0 / cs,
            cells: FxHashMap::default(),
            entities: FxHashMap::default(),
        }
    }

    pub fn from_config(cfg: &AoiConfig) -> Self {
        Self::new(cfg.cell_size as f64)
    }

    /// Saturating cell coordinate (`as` clamps to the `i32` range).
    #[inline]
    fn cell_of(&self, pos: [f64; 2]) -> Cell {
        (
            (pos[0] * self.inv_cell_size).floor() as i32,
            (pos[1] * self.inv_cell_size).floor() as i32,
        )
    }

    fn unlink(&mut self, entity_id: u32, cell: Cell) {
        if let Some(bucket) = self.cells.get_mut(&cell) {
            if let Some(idx) = bucket.iter().position(|e| e.0 == entity_id) {
                bucket.swap_remove(idx);
            }
            if bucket.is_empty() {
                self.cells.remove(&cell);
            }
        }
    }

    /// Insert or move `entity_id`. Non-finite positions are ignored.
    pub fn upsert(&mut self, entity_id: u32, pos: [f64; 2]) {
        if !(pos[0].is_finite() && pos[1].is_finite()) {
            return;
        }
        let new_cell = self.cell_of(pos);
        match self.entities.insert(entity_id, new_cell) {
            Some(old) if old == new_cell => {
                if let Some(e) = self
                    .cells
                    .get_mut(&old)
                    .and_then(|b| b.iter_mut().find(|e| e.0 == entity_id))
                {
                    e.1 = pos;
                }
                return;
            }
            Some(old) => self.unlink(entity_id, old),
            None => {}
        }
        self.cells.entry(new_cell).or_default().push((entity_id, pos));
    }

    pub fn remove(&mut self, entity_id: u32) -> bool {
        let Some(cell) = self.entities.remove(&entity_id) else {
            return false;
        };
        self.unlink(entity_id, cell);
        true
    }

    /// Visit every entry whose cell lies in the inclusive cell rectangle. If the
    /// rectangle holds more cells than exist, scan the occupied cells instead so
    /// huge/infinite query extents cost O(occupied cells), not O(area).
    fn for_each_in_cells(&self, min: Cell, max: Cell, mut f: impl FnMut(u32, [f64; 2])) {
        let span_x = (max.0 as i64 - min.0 as i64 + 1) as u64;
        let span_y = (max.1 as i64 - min.1 as i64 + 1) as u64;
        if span_x.saturating_mul(span_y) > self.cells.len() as u64 {
            for (&(cx, cy), bucket) in &self.cells {
                if cx >= min.0 && cx <= max.0 && cy >= min.1 && cy <= max.1 {
                    for &(id, pos) in bucket {
                        f(id, pos);
                    }
                }
            }
            return;
        }
        for cx in min.0..=max.0 {
            for cy in min.1..=max.1 {
                if let Some(bucket) = self.cells.get(&(cx, cy)) {
                    for &(id, pos) in bucket {
                        f(id, pos);
                    }
                }
            }
        }
    }

    /// Query all entities within `radius` of `center` into a reusable `Vec<u32>`.
    /// Negative/NaN radius or non-finite center yields nothing.
    pub fn query_radius_into(&self, center: [f64; 2], radius: f64, out: &mut Vec<u32>) {
        out.clear();
        if !(radius >= 0.0) || !center[0].is_finite() || !center[1].is_finite() {
            return;
        }
        if self.entities.is_empty() {
            return;
        }
        let r_sq = radius * radius;
        let min = self.cell_of([center[0] - radius, center[1] - radius]);
        let max = self.cell_of([center[0] + radius, center[1] + radius]);
        self.for_each_in_cells(min, max, |id, pos| {
            let dx = pos[0] - center[0];
            let dy = pos[1] - center[1];
            if dx * dx + dy * dy <= r_sq {
                out.push(id);
            }
        });
    }

    /// Query all entities inside an axis-aligned bounding box `[min, max]` (inclusive).
    /// NaN bounds yield nothing.
    pub fn query_aabb_into(&self, min: [f64; 2], max: [f64; 2], out: &mut Vec<u32>) {
        out.clear();
        if self.entities.is_empty() || min.iter().chain(&max).any(|v| v.is_nan()) {
            return;
        }
        self.for_each_in_cells(self.cell_of(min), self.cell_of(max), |id, pos| {
            if pos[0] >= min[0] && pos[0] <= max[0] && pos[1] >= min[1] && pos[1] <= max[1] {
                out.push(id);
            }
        });
    }

    pub fn position(&self, entity_id: u32) -> Option<[f64; 2]> {
        let cell = self.entities.get(&entity_id)?;
        self.cells
            .get(cell)?
            .iter()
            .find(|e| e.0 == entity_id)
            .map(|e| e.1)
    }

    pub fn cell_size(&self) -> f64 {
        self.cell_size
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
        self.entities.clear();
    }
}
