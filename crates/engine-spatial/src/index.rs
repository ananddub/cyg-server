//! Generic 2D/3D KD-Tree spatial index backed by `kiddo` and `FxHashMap`.

use kiddo::MutableKdTree;
use kiddo::dist::SquaredEuclidean;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpatialHit {
    pub entity_id: u32,
    pub distance_sq: f64,
}

impl SpatialHit {
    #[inline]
    pub fn distance(&self) -> f64 {
        self.distance_sq.sqrt()
    }
}

/// Dimension-generic spatial index (`K = 2` for 2D, `K = 3` for 3D).
pub struct SpatialIndex<const K: usize> {
    tree: MutableKdTree<f64, K>,
    positions: FxHashMap<u32, [f64; K]>,
    /// Entities the tree refused: a leaf cannot split more than a bucketful of
    /// points sharing a coordinate. They are searched linearly.
    overflow: FxHashSet<u32>,
}

pub type SpatialIndex2D = SpatialIndex<2>;
pub type SpatialIndex3D = SpatialIndex<3>;

impl<const K: usize> Default for SpatialIndex<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const K: usize> SpatialIndex<K> {
    pub fn new() -> Self {
        Self {
            tree: MutableKdTree::default(),
            positions: FxHashMap::default(),
            overflow: FxHashSet::default(),
        }
    }

    /// Insert or move `entity_id` to `pos`.
    pub fn upsert(&mut self, entity_id: u32, pos: [f64; K]) {
        if !pos.iter().all(|v| v.is_finite()) {
            return;
        }
        if let Some(old) = self.positions.insert(entity_id, pos) {
            if old == pos {
                return;
            }
            self.detach(&old, entity_id);
        }
        if self.tree.add(&pos, entity_id).is_err() {
            self.overflow.insert(entity_id);
        }
    }

    fn detach(&mut self, pos: &[f64; K], entity_id: u32) {
        if !self.overflow.remove(&entity_id) {
            self.tree.remove(pos, entity_id);
        }
    }

    fn overflow_hits(&self, center: [f64; K]) -> impl Iterator<Item = (u32, f64)> + '_ {
        self.overflow.iter().filter_map(move |id| {
            let pos = self.positions.get(id)?;
            let distance_sq = pos.iter().zip(center).map(|(a, b)| (a - b) * (a - b)).sum();
            Some((*id, distance_sq))
        })
    }

    /// Remove `entity_id` from the index using its last tracked position.
    pub fn remove(&mut self, entity_id: u32) -> bool {
        if let Some(old) = self.positions.remove(&entity_id) {
            self.detach(&old, entity_id);
            true
        } else {
            false
        }
    }

    /// Zero-allocation visitor for all entities within `radius` of `center`.
    #[inline]
    pub fn for_each_within(&self, center: [f64; K], radius: f64, mut f: impl FnMut(u32, f64)) {
        if !(radius >= 0.0) || !center.iter().all(|v| v.is_finite()) {
            return;
        }
        if self.tree.size() != 0 {
            self.tree
                .query(&center)
                .within::<SquaredEuclidean<f64>>(radius * radius)
                .unsorted()
                .visit(|hit| f(hit.item, hit.distance));
        }
        for (id, distance_sq) in self.overflow_hits(center) {
            if distance_sq <= radius * radius {
                f(id, distance_sq);
            }
        }
    }

    /// Collect all entities within `radius` of `center` into a reusable buffer (zero-alloc).
    pub fn query_radius_into(&self, center: [f64; K], radius: f64, out: &mut Vec<SpatialHit>) {
        out.clear();
        self.for_each_within(center, radius, |entity_id, distance_sq| {
            out.push(SpatialHit {
                entity_id,
                distance_sq,
            });
        });
    }

    /// Collect all entities within `radius` of `center`.
    pub fn query_radius(&self, center: [f64; K], radius: f64) -> Vec<SpatialHit> {
        let mut out = Vec::new();
        self.query_radius_into(center, radius, &mut out);
        out
    }

    /// Collect the `k` nearest entities to `query_pos` (sorted closest-first) into `out`.
    /// Uses `kiddo`'s `nearest_n` KD-tree query and merges any overflow bucket entries.
    pub fn query_top_k_into(&self, query_pos: [f64; K], k: usize, out: &mut Vec<SpatialHit>) {
        out.clear();
        if k == 0 || !query_pos.iter().all(|v| v.is_finite()) {
            return;
        }
        if self.tree.size() != 0
            && let Some(nz) = std::num::NonZeroUsize::new(k)
        {
            out.reserve(k);
            for hit in self
                .tree
                .query(&query_pos)
                .nearest_n::<SquaredEuclidean<f64>>(nz)
                .execute()
            {
                out.push(SpatialHit {
                    entity_id: hit.item,
                    distance_sq: hit.distance,
                });
            }
        }
        for (entity_id, distance_sq) in self.overflow_hits(query_pos) {
            out.push(SpatialHit {
                entity_id,
                distance_sq,
            });
        }
        if !self.overflow.is_empty() {
            out.sort_by(|a, b| a.distance_sq.total_cmp(&b.distance_sq));
            out.truncate(k);
        }
    }

    /// Collect the `k` nearest entities to `query_pos` (sorted closest-first).
    pub fn query_top_k(&self, query_pos: [f64; K], k: usize) -> Vec<SpatialHit> {
        let mut out = Vec::with_capacity(k);
        self.query_top_k_into(query_pos, k, &mut out);
        out
    }

    /// Find the closest entity to `query_pos`.
    pub fn nearest(&self, query_pos: [f64; K]) -> Option<SpatialHit> {
        if !query_pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let from_tree = (self.tree.size() != 0).then(|| {
            let hit = self
                .tree
                .query(&query_pos)
                .nearest_one::<SquaredEuclidean<f64>>()
                .execute();
            (hit.item, hit.distance)
        });
        from_tree
            .into_iter()
            .chain(self.overflow_hits(query_pos))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(entity_id, distance_sq)| SpatialHit {
                entity_id,
                distance_sq,
            })
    }

    pub fn position(&self, entity_id: u32) -> Option<[f64; K]> {
        self.positions.get(&entity_id).copied()
    }

    pub fn len(&self) -> usize {
        self.positions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    pub fn clear(&mut self) {
        self.tree = MutableKdTree::default();
        self.positions.clear();
        self.overflow.clear();
    }
}
