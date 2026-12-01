//! The lamp posts cars knock over, on the server's side (port of `Poles.ts`). All there is to it is the
//! `down` map: a fallen post's index and which way it fell (decided by the shared step, so the driver's
//! client predicted the very same byte). Everyone draws it falling that way.

use std::collections::BTreeMap;

use smallvec::SmallVec;
use crate::sim::step::PoleWorld;
use crate::sim::town::Town;

use crate::room::game::TownRoom;
use crate::state::ids::pole_eid;

#[derive(Debug, Clone, Default)]
pub struct PolesRt {
    /// Fallen posts: index into `city.poles` → which way (256ths of a turn).
    pub down: BTreeMap<u32, i32>,
}

/// What the sim's free-car physics sees of the posts.
pub struct PoleView<'a> {
    pub town: &'a Town,
    pub down: &'a mut BTreeMap<u32, i32>,
}

impl PoleWorld for PoleView<'_> {
    fn poles(&self, x: f64, z: f64, r: f64, out: &mut SmallVec<[i64; 8]>) {
        let mut near: Vec<u32> = Vec::new();
        self.town.poles_near(x, z, r, &mut near);
        // (most of the time every post is standing)
        out.extend(near.into_iter().filter(|i| !self.down.contains_key(i)).map(i64::from));
    }

    fn knock(&mut self, i: u32, fall: i32) {
        self.down.entry(i).or_insert(fall);
    }
}

impl TownRoom {
    pub fn pole_down(&self, i: u32) -> bool {
        self.poles.down.contains_key(&i)
    }

    pub fn poles_knock(&mut self, i: u32, fall: i32) {
        self.poles.down.entry(i).or_insert(fall);
    }

    /// A new round: every post stands again.
    pub fn poles_reset(&mut self) {
        let keys: Vec<u32> = self.poles.down.keys().copied().collect();
        for k in keys {
            self.poles_st.remove(pole_eid(k as i32));
        }
        self.poles.down.clear();
    }
}
