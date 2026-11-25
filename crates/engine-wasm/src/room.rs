//! Sandboxed per-room WIT Component Model instance (`GameWorld`).

use wasmtime::Store;
use wasmtime::component::Component;

use crate::error::WasmError;
use crate::state::{HostState, OutboundDelta};
use crate::runtime::WasmRuntime;
use crate::wit_host::{GameWorld, GameWorldPre};

pub struct WasmRoom {
    store: Store<HostState>,
    world: GameWorld,
    epoch_deadline: u64,
}

impl WasmRoom {
    fn new_store(
        runtime: &WasmRuntime,
        room_id: impl Into<String>,
        seed: u64,
        epoch_deadline: u64,
    ) -> (Store<HostState>, u64) {
        let mut store = Store::new(
            &runtime.engine,
            HostState::with_memory_limit(room_id, seed, runtime.max_memory_bytes()),
        );
        store.limiter(|s| &mut s.limits);
        let deadline = epoch_deadline.max(1);
        store.set_epoch_deadline(deadline);
        (store, deadline)
    }

    pub fn instantiate(
        runtime: &WasmRuntime,
        component: &Component,
        room_id: impl Into<String>,
        seed: u64,
        epoch_deadline: u64,
    ) -> Result<Self, WasmError> {
        let (mut store, deadline) = Self::new_store(runtime, room_id, seed, epoch_deadline);
        let world = GameWorld::instantiate(&mut store, component, &runtime.linker)?;
        Ok(Self {
            store,
            world,
            epoch_deadline: deadline,
        })
    }

    /// Fast microsecond instantiation from a cached [`GameWorldPre<HostState>`].
    pub fn instantiate_pre(
        runtime: &WasmRuntime,
        pre: &GameWorldPre<HostState>,
        room_id: impl Into<String>,
        seed: u64,
        epoch_deadline: u64,
    ) -> Result<Self, WasmError> {
        let (mut store, deadline) = Self::new_store(runtime, room_id, seed, epoch_deadline);
        let world = pre.instantiate(&mut store)?;
        Ok(Self {
            store,
            world,
            epoch_deadline: deadline,
        })
    }

    pub fn call_on_create(&mut self) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        self.world.call_on_create(&mut self.store)?;
        Ok(())
    }

    pub fn call_on_join(&mut self, player_id: i32) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        self.world.call_on_join(&mut self.store, player_id)?;
        Ok(())
    }

    pub fn call_on_tick(&mut self, tick: i32, dt: f32) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        self.world.call_on_tick(&mut self.store, tick, dt)?;
        Ok(())
    }

    pub fn call_on_input(&mut self, _player_id: i32, payload: &[u8]) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        self.world
            .call_on_input(&mut self.store, _player_id, payload)?;
        Ok(())
    }

    pub fn call_on_leave(&mut self, player_id: i32) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        self.world.call_on_leave(&mut self.store, player_id)?;
        Ok(())
    }

    pub fn call_on_dispose(&mut self) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        self.world.call_on_dispose(&mut self.store)?;
        Ok(())
    }

    pub fn take_deltas(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.store.data_mut().outbound_deltas)
            .into_iter()
            .map(|d| d.data)
            .collect()
    }

    pub fn take_outbound(&mut self) -> Vec<OutboundDelta> {
        std::mem::take(&mut self.store.data_mut().outbound_deltas)
    }

    pub fn take_kicked(&mut self) -> Vec<i32> {
        std::mem::take(&mut self.store.data_mut().kicked_players)
    }

    pub fn take_winner(&mut self) -> Option<i32> {
        self.store.data_mut().match_winner.take()
    }

    pub fn host(&self) -> &HostState {
        self.store.data()
    }

    pub fn host_mut(&mut self) -> &mut HostState {
        self.store.data_mut()
    }

    pub fn snapshot_memory(&self) -> Vec<u8> {
        lz4_flex::compress_prepend_size(self.store.data().room_id.as_bytes())
    }
}
