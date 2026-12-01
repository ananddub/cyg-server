//! The room's window on the host: clock, randomness, messages to clients, reconnection holds and
//! the lag-compensation rewind. `WasmHost` forwards to the SDK (the real thing); `MockHost`
//! records and scripts them, so the whole room runs natively in tests.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use engine_sdk::{Client, RoomContext, Vec3};

use crate::room::msg::ServerMsg;

pub trait Host {
    /// Room time in ms (the clock the round, trains and lids run on).
    fn clock_ms(&self) -> f64;
    fn rand_u32(&self) -> u32;
    fn send(&self, to: i32, msg: &ServerMsg);
    fn broadcast(&self, msg: &ServerMsg);
    /// Hold a dropped player's seat for `seconds`.
    fn allow_reconnection(&self, pid: i32, seconds: i32);
    /// Round-trip time of a player (ms).
    fn rtt(&self, pid: i32) -> f32;
    /// Where `entity` was on `viewer`'s screen (their RTT plus view delay ago), `None` if never recorded.
    fn rewind_at(&self, entity: i32, viewer: i32) -> Option<Vec3>;
    /// The yaw `entity` was facing there (as recorded by `rewind_record`); `None` where `rewind_at` is.
    fn rewind_yaw_at(&self, entity: i32, viewer: i32) -> Option<f32>;
    /// Record this tick's pose of `entity` (yaw about +Y).
    fn rewind_record(&self, entity: i32, pos: Vec3, yaw: f32);
    fn rewind_remove(&self, entity: i32);
}

/// The real host: every call goes through the SDK.
#[derive(Debug, Clone, Copy, Default)]
pub struct WasmHost;

impl Host for WasmHost {
    fn clock_ms(&self) -> f64 {
        RoomContext.clock_ms()
    }
    fn rand_u32(&self) -> u32 {
        RoomContext.rand()
    }
    fn send(&self, to: i32, msg: &ServerMsg) {
        Client::new(to).send(msg);
    }
    fn broadcast(&self, msg: &ServerMsg) {
        RoomContext.net().broadcast_bin(msg);
    }
    fn allow_reconnection(&self, pid: i32, seconds: i32) {
        RoomContext.allow_reconnection(pid, seconds);
    }
    fn rtt(&self, pid: i32) -> f32 {
        RoomContext.rtt(pid)
    }
    fn rewind_at(&self, entity: i32, viewer: i32) -> Option<Vec3> {
        RoomContext.rewind_at_rtt(entity, viewer, crate::sim::consts::TICK_RATE as f32)
    }
    fn rewind_yaw_at(&self, entity: i32, viewer: i32) -> Option<f32> {
        RoomContext.rewind_pose_at_rtt(entity, viewer, crate::sim::consts::TICK_RATE as f32).map(|(_, yaw)| yaw)
    }
    fn rewind_record(&self, entity: i32, pos: Vec3, yaw: f32) {
        RoomContext.rewind_record_pose(entity, pos, engine_sdk::Quat::from_rotation_y(yaw));
    }
    fn rewind_remove(&self, entity: i32) {
        RoomContext.rewind_remove(entity);
    }
}

/// The host the room holds: a closed enum rather than `Box<dyn Host>`, so the host-calling
/// `WasmHost` methods are only ever reached by direct calls and never land in the wasm function
/// table, which keeps the browser prediction half provably free of host imports (`cyg build`).
#[derive(Debug, Clone)]
pub enum AnyHost {
    Wasm(WasmHost),
    Mock(MockHost),
}

impl From<WasmHost> for AnyHost {
    fn from(h: WasmHost) -> Self {
        AnyHost::Wasm(h)
    }
}

impl From<MockHost> for AnyHost {
    fn from(h: MockHost) -> Self {
        AnyHost::Mock(h)
    }
}

macro_rules! forward {
    ($self:ident.$m:ident($($a:expr),*)) => {
        match $self {
            AnyHost::Wasm(h) => h.$m($($a),*),
            AnyHost::Mock(h) => h.$m($($a),*),
        }
    };
}

impl Host for AnyHost {
    fn clock_ms(&self) -> f64 {
        forward!(self.clock_ms())
    }
    fn rand_u32(&self) -> u32 {
        forward!(self.rand_u32())
    }
    fn send(&self, to: i32, msg: &ServerMsg) {
        forward!(self.send(to, msg))
    }
    fn broadcast(&self, msg: &ServerMsg) {
        forward!(self.broadcast(msg))
    }
    fn allow_reconnection(&self, pid: i32, seconds: i32) {
        forward!(self.allow_reconnection(pid, seconds))
    }
    fn rtt(&self, pid: i32) -> f32 {
        forward!(self.rtt(pid))
    }
    fn rewind_at(&self, entity: i32, viewer: i32) -> Option<Vec3> {
        forward!(self.rewind_at(entity, viewer))
    }
    fn rewind_yaw_at(&self, entity: i32, viewer: i32) -> Option<f32> {
        forward!(self.rewind_yaw_at(entity, viewer))
    }
    fn rewind_record(&self, entity: i32, pos: Vec3, yaw: f32) {
        forward!(self.rewind_record(entity, pos, yaw))
    }
    fn rewind_remove(&self, entity: i32) {
        forward!(self.rewind_remove(entity))
    }
}

/// What a `MockHost` saw and what it answers.
#[derive(Debug, Default)]
pub struct MockState {
    pub clock_ms: f64,
    pub rand: u32,
    /// `(to, msg)`; `to == None` is a broadcast.
    pub sent: Vec<(Option<i32>, ServerMsg)>,
    pub reconnections: Vec<(i32, i32)>,
    pub rtt: HashMap<i32, f32>,
    /// Poses recorded this far: `entity -> (pos, yaw)` (latest), and how many records were made.
    pub poses: HashMap<i32, (Vec3, f32)>,
    pub records: usize,
    pub removed: Vec<i32>,
    /// Scripted `rewind_at` answers `(entity, viewer)`; unscripted ones answer the latest pose.
    pub rewound: HashMap<(i32, i32), Vec3>,
    pub rewind_queries: Vec<(i32, i32)>,
    /// Make `rewind_at` always answer `None` (a host without lag compensation).
    pub no_rewind: bool,
}

/// A recording, scriptable host. Clones share state, so a test keeps one and hands one to the room.
#[derive(Debug, Clone, Default)]
pub struct MockHost(pub Rc<RefCell<MockState>>);

impl MockHost {
    pub fn new() -> Self {
        let m = MockHost::default();
        m.0.borrow_mut().rand = 0x1234_5678;
        m
    }
    pub fn set_clock(&self, ms: f64) {
        self.0.borrow_mut().clock_ms = ms;
    }
    pub fn advance(&self, ms: f64) {
        self.0.borrow_mut().clock_ms += ms;
    }
    pub fn set_rtt(&self, pid: i32, ms: f32) {
        self.0.borrow_mut().rtt.insert(pid, ms);
    }
    /// Everything sent so far (and forget it).
    pub fn take(&self) -> Vec<(Option<i32>, ServerMsg)> {
        std::mem::take(&mut self.0.borrow_mut().sent)
    }
    pub fn clear(&self) {
        self.0.borrow_mut().sent.clear();
    }
    /// All messages `pid` received so far, broadcasts included (not drained).
    pub fn received(&self, pid: i32) -> Vec<ServerMsg> {
        self.0.borrow().sent.iter().filter(|(to, _)| to.is_none_or(|t| t == pid)).map(|(_, m)| m.clone()).collect()
    }
    pub fn count(&self, f: impl Fn(&ServerMsg) -> bool) -> usize {
        self.0.borrow().sent.iter().filter(|(_, m)| f(m)).count()
    }
    pub fn script_rewind(&self, entity: i32, viewer: i32, pos: Vec3) {
        self.0.borrow_mut().rewound.insert((entity, viewer), pos);
    }
}

impl Host for MockHost {
    fn clock_ms(&self) -> f64 {
        self.0.borrow().clock_ms
    }
    fn rand_u32(&self) -> u32 {
        let mut s = self.0.borrow_mut();
        // xorshift: a different answer every call, the same sequence every run
        let mut x = s.rand | 1;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        s.rand = x;
        x
    }
    fn send(&self, to: i32, msg: &ServerMsg) {
        self.0.borrow_mut().sent.push((Some(to), msg.clone()));
    }
    fn broadcast(&self, msg: &ServerMsg) {
        self.0.borrow_mut().sent.push((None, msg.clone()));
    }
    fn allow_reconnection(&self, pid: i32, seconds: i32) {
        self.0.borrow_mut().reconnections.push((pid, seconds));
    }
    fn rtt(&self, pid: i32) -> f32 {
        self.0.borrow().rtt.get(&pid).copied().unwrap_or(0.0)
    }
    fn rewind_at(&self, entity: i32, viewer: i32) -> Option<Vec3> {
        let mut s = self.0.borrow_mut();
        s.rewind_queries.push((entity, viewer));
        if s.no_rewind {
            return None;
        }
        if let Some(p) = s.rewound.get(&(entity, viewer)) {
            return Some(*p);
        }
        s.poses.get(&entity).map(|(p, _)| *p)
    }
    fn rewind_yaw_at(&self, entity: i32, viewer: i32) -> Option<f32> {
        let s = self.0.borrow();
        if s.no_rewind || s.rewound.contains_key(&(entity, viewer)) {
            return None;
        }
        s.poses.get(&entity).map(|(_, yaw)| *yaw)
    }
    fn rewind_record(&self, entity: i32, pos: Vec3, yaw: f32) {
        let mut s = self.0.borrow_mut();
        s.poses.insert(entity, (pos, yaw));
        s.records += 1;
    }
    fn rewind_remove(&self, entity: i32) {
        let mut s = self.0.borrow_mut();
        s.poses.remove(&entity);
        s.removed.push(entity);
    }
}
