//! Area of Interest (AOI) Enter / Stay / Leave tracker with boundary hysteresis.

use engine_config::AoiConfig;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::index::SpatialIndex;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AoiDiff {
    /// Entities newly entering the observer's view radius (send full state).
    pub entered: Vec<u32>,
    /// Entities remaining inside the observer's view radius (send delta).
    pub stayed: Vec<u32>,
    /// Entities that left the observer's exit radius (despawn on client).
    pub left: Vec<u32>,
}

impl AoiDiff {
    #[inline]
    pub fn clear(&mut self) {
        self.entered.clear();
        self.stayed.clear();
        self.left.clear();
    }
}

/// Dimension-generic AOI tracker with hysteresis (`exit_radius >= enter_radius`).
pub struct AoiTracker<const K: usize> {
    pub enter_radius: f64,
    pub exit_radius: f64,
    visible: FxHashMap<u32, FxHashSet<u32>>,
    scratch_exit: FxHashSet<u32>,
}

pub type AoiTracker2D = AoiTracker<2>;
pub type AoiTracker3D = AoiTracker<3>;

impl<const K: usize> AoiTracker<K> {
    pub fn new(enter_radius: f64, exit_radius: f64) -> Self {
        let enter = enter_radius.max(1.0);
        let exit = exit_radius.max(enter);
        Self {
            enter_radius: enter,
            exit_radius: exit,
            visible: FxHashMap::default(),
            scratch_exit: FxHashSet::default(),
        }
    }

    /// Build from [`AoiConfig`] with a 15% hysteresis buffer to prevent boundary flicker.
    pub fn from_config(cfg: &AoiConfig) -> Self {
        let enter = cfg.view_radius as f64;
        Self::new(enter, enter * 1.15)
    }

    /// Recompute AOI visibility into a reusable [`AoiDiff`] buffer (zero heap allocations).
    pub fn update_observer_into(
        &mut self,
        index: &SpatialIndex<K>,
        observer_id: u32,
        observer_pos: [f64; K],
        out: &mut AoiDiff,
    ) {
        out.clear();
        if !observer_pos.iter().all(|v| v.is_finite()) {
            // Unknown position: keep previous visibility untouched.
            return;
        }
        self.scratch_exit.clear();

        let prev = self.visible.entry(observer_id).or_default();

        // 1. Collect all candidates inside exit_radius
        let exit_sq = self.exit_radius * self.exit_radius;
        let enter_sq = self.enter_radius * self.enter_radius;

        index.for_each_within(observer_pos, self.exit_radius, |id, dist_sq| {
            if id == observer_id {
                return;
            }
            if prev.contains(&id) {
                if dist_sq <= exit_sq {
                    self.scratch_exit.insert(id);
                    out.stayed.push(id);
                }
            } else if dist_sq <= enter_sq {
                self.scratch_exit.insert(id);
                out.entered.push(id);
            }
        });

        // 2. Anything in `prev` not in `scratch_exit` has left
        for &old_id in prev.iter() {
            if !self.scratch_exit.contains(&old_id) {
                out.left.push(old_id);
            }
        }
        out.entered.sort_unstable();
        out.stayed.sort_unstable();
        out.left.sort_unstable();

        std::mem::swap(prev, &mut self.scratch_exit);
    }

    /// Recompute AOI visibility for `observer_id` at `observer_pos` (excluding self).
    pub fn update_observer(
        &mut self,
        index: &SpatialIndex<K>,
        observer_id: u32,
        observer_pos: [f64; K],
    ) -> AoiDiff {
        let mut diff = AoiDiff::default();
        self.update_observer_into(index, observer_id, observer_pos, &mut diff);
        diff
    }

    pub fn remove_observer(&mut self, observer_id: u32) {
        self.visible.remove(&observer_id);
    }

    pub fn visible_for(&self, observer_id: u32) -> Option<&FxHashSet<u32>> {
        self.visible.get(&observer_id)
    }
}
