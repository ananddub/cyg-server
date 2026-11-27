//! Area of interest: each player receives the positioned entities near them, and,
//! under a budget, the nearer ones' unreliable updates more often.

use std::collections::BTreeMap;

use engine_spatial::GridIndex2D;
use rustc_hash::{FxHashMap, FxHashSet};

/// An entity leaves a player's view only this much beyond the radius, so one on
/// the edge does not come and go.
const LEAVE_FACTOR: f32 = 1.15;
/// Largest radius and coordinate accepted from a room.
const MAX_EXTENT: f32 = 1.0e6;
/// Grid cells a radius may span before the grid is made coarser.
const MAX_CELLS_PER_RADIUS: f32 = 4.0;

#[derive(Debug, Clone, Copy)]
pub(super) struct Observer {
    pub position: [f32; 2],
    pub radius: f32,
}

/// What a player knows of a visible entity.
#[derive(Debug, Clone, Copy)]
pub(super) struct Seen {
    /// Grows while an update waits for room in the budget.
    pub priority: f32,
    /// The flush whose values the player last got.
    pub sent_in: u32,
}

pub(super) struct Interest {
    grid: GridIndex2D,
    cell_size: f32,
    default_radius: f32,
    /// Positions of the managed entities.
    pub positions: FxHashMap<i32, [f32; 2]>,
    pub observers: BTreeMap<i32, Observer>,
    /// Player -> the managed entities in their view.
    pub visible: FxHashMap<i32, FxHashMap<i32, Seen>>,
    /// Entity -> the flush its unreliable fields last changed in.
    pub changed: FxHashMap<i32, u32>,
    /// Bytes of unreliable updates each player gets per flush; `0` for all.
    pub budget: usize,
}

impl Default for Interest {
    fn default() -> Self {
        Self::new(32.0, 128.0)
    }
}

impl Interest {
    pub fn new(cell_size: f32, default_radius: f32) -> Self {
        Self {
            grid: GridIndex2D::new(f64::from(cell_size)),
            cell_size,
            default_radius,
            positions: FxHashMap::default(),
            observers: BTreeMap::new(),
            visible: FxHashMap::default(),
            changed: FxHashMap::default(),
            budget: 0,
        }
    }

    pub fn set_position(&mut self, entity: i32, position: [f32; 2]) {
        self.positions.insert(entity, position);
        self.grid
            .upsert(entity as u32, position.map(f64::from));
    }

    /// Where `player` looks from; a radius of `0` or less takes the default.
    pub fn observe(&mut self, player: i32, position: [f32; 2], radius: f32) {
        let radius = if radius > 0.0 {
            radius.min(MAX_EXTENT)
        } else {
            self.default_radius
        };
        if radius > self.cell_size * MAX_CELLS_PER_RADIUS {
            self.regrid(radius / 2.0);
        }
        self.observers
            .insert(player, Observer { position, radius });
    }

    fn regrid(&mut self, cell_size: f32) {
        self.cell_size = cell_size;
        self.grid = GridIndex2D::new(f64::from(cell_size));
        for (&entity, &position) in &self.positions {
            self.grid.upsert(entity as u32, position.map(f64::from));
        }
    }

    /// The entities that should enter and leave `player`'s view.
    pub fn changes(&self, player: i32, scratch: &mut Vec<u32>) -> (Vec<i32>, Vec<i32>) {
        let Some(observer) = self.observers.get(&player) else {
            return (Vec::new(), Vec::new());
        };
        let reach = observer.radius * LEAVE_FACTOR;
        self.grid.query_radius_into(
            observer.position.map(f64::from),
            f64::from(reach),
            scratch,
        );
        let seen = self.visible.get(&player);
        let mut near = FxHashSet::default();
        let mut enter = Vec::new();
        for &id in scratch.iter() {
            let entity = id as i32;
            near.insert(entity);
            let known = seen.is_some_and(|s| s.contains_key(&entity));
            if !known && self.distance(observer, entity) <= observer.radius {
                enter.push(entity);
            }
        }
        let mut leave: Vec<i32> = seen
            .into_iter()
            .flat_map(|s| s.keys())
            .copied()
            .filter(|entity| !near.contains(entity))
            .collect();
        // A stable order keeps frames reproducible.
        enter.sort_unstable();
        leave.sort_unstable();
        (enter, leave)
    }

    fn distance(&self, observer: &Observer, entity: i32) -> f32 {
        self.positions.get(&entity).map_or(f32::MAX, |p| {
            (p[0] - observer.position[0]).hypot(p[1] - observer.position[1])
        })
    }

    /// How much more urgent an update becomes by waiting one flush: the nearest
    /// entity five times as much as one at the edge.
    pub fn weight(&self, player: i32, entity: i32) -> f32 {
        self.observers.get(&player).map_or(0.0, |observer| {
            let part = (self.distance(observer, entity) / observer.radius).min(1.0);
            1.0 / (1.0 + 4.0 * part)
        })
    }

    pub fn forget_player(&mut self, player: i32) {
        self.observers.remove(&player);
        self.visible.remove(&player);
    }

    pub fn forget_entity(&mut self, entity: i32) {
        if self.positions.remove(&entity).is_none() {
            return;
        }
        self.grid.remove(entity as u32);
        self.changed.remove(&entity);
        for seen in self.visible.values_mut() {
            seen.remove(&entity);
        }
    }
}

/// Whether a position or radius from a room is usable.
pub(super) fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= MAX_EXTENT)
}
