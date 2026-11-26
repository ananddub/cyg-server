//! Sandboxed per-room Core WASM instance (`WasmRoom`).

use wasmtime::{Instance, InstancePre, Memory, Module, Store, TypedFunc};

use crate::error::WasmError;
use crate::runtime::WasmRuntime;
use crate::state::{HostState, OutboundDelta};

pub struct WasmRoom {
    store: Store<HostState>,
    memory: Memory,
    alloc_fn: Option<TypedFunc<i32, i32>>,
    on_create_fn: Option<TypedFunc<(), ()>>,
    on_join_fn: Option<TypedFunc<i32, ()>>,
    on_tick_fn: Option<TypedFunc<(i32, f32), ()>>,
    on_input_fn: Option<TypedFunc<(i32, i32, i32), ()>>,
    on_leave_fn: Option<TypedFunc<i32, ()>>,
    on_drop_fn: Option<TypedFunc<i32, ()>>,
    on_reconnect_fn: Option<TypedFunc<i32, ()>>,
    on_dispose_fn: Option<TypedFunc<(), ()>>,
    collect_fn: Option<TypedFunc<(), ()>>,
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
            HostState::with_features(
                room_id,
                seed,
                runtime.max_memory_bytes(),
                runtime.features(),
                runtime.rewind_history_ticks(),
            ),
        );
        store.limiter(|s| &mut s.limits);
        let deadline = epoch_deadline.max(1);
        store.set_epoch_deadline(deadline);
        (store, deadline)
    }

    fn from_instance(
        mut store: Store<HostState>,
        instance: Instance,
        epoch_deadline: u64,
    ) -> Result<Self, WasmError> {
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or(WasmError::MissingExport("memory"))?;

        let alloc_fn = instance
            .get_typed_func::<i32, i32>(&mut store, "alloc")
            .ok();
        let on_create_fn = instance
            .get_typed_func::<(), ()>(&mut store, "on_create")
            .ok();
        let on_join_fn = instance
            .get_typed_func::<i32, ()>(&mut store, "on_join")
            .ok();
        let on_tick_fn = instance
            .get_typed_func::<(i32, f32), ()>(&mut store, "on_tick")
            .ok();
        let on_input_fn = instance
            .get_typed_func::<(i32, i32, i32), ()>(&mut store, "on_input")
            .ok();
        let on_leave_fn = instance
            .get_typed_func::<i32, ()>(&mut store, "on_leave")
            .ok();
        let on_drop_fn = instance
            .get_typed_func::<i32, ()>(&mut store, "on_drop")
            .ok();
        let on_reconnect_fn = instance
            .get_typed_func::<i32, ()>(&mut store, "on_reconnect")
            .ok();
        let on_dispose_fn = instance
            .get_typed_func::<(), ()>(&mut store, "on_dispose")
            .ok();
        let collect_fn = instance
            .get_typed_func::<(), ()>(&mut store, "__collect")
            .ok();

        Ok(Self {
            store,
            memory,
            alloc_fn,
            on_create_fn,
            on_join_fn,
            on_tick_fn,
            on_input_fn,
            on_leave_fn,
            on_drop_fn,
            on_reconnect_fn,
            on_dispose_fn,
            collect_fn,
            epoch_deadline,
        })
    }

    pub fn instantiate(
        runtime: &WasmRuntime,
        module: &Module,
        room_id: impl Into<String>,
        seed: u64,
        epoch_deadline: u64,
    ) -> Result<Self, WasmError> {
        let (mut store, deadline) = Self::new_store(runtime, room_id, seed, epoch_deadline);
        let instance = runtime.linker.instantiate(&mut store, module)?;
        Self::from_instance(store, instance, deadline)
    }

    /// Fast microsecond instantiation from a cached [`InstancePre<HostState>`].
    pub fn instantiate_pre(
        runtime: &WasmRuntime,
        pre: &InstancePre<HostState>,
        room_id: impl Into<String>,
        seed: u64,
        epoch_deadline: u64,
    ) -> Result<Self, WasmError> {
        let (mut store, deadline) = Self::new_store(runtime, room_id, seed, epoch_deadline);
        let instance = pre.instantiate(&mut store)?;
        Self::from_instance(store, instance, deadline)
    }

    pub fn call_on_create(&mut self) -> Result<(), WasmError> {
        if let Some(ref f) = self.on_create_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, ())?;
        }
        Ok(())
    }

    pub fn call_on_join(&mut self, player_id: i32) -> Result<(), WasmError> {
        if let Some(ref f) = self.on_join_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, player_id)?;
        }
        Ok(())
    }

    pub fn call_on_tick(&mut self, tick: i32, dt: f32) -> Result<(), WasmError> {
        {
            let host = self.store.data_mut();
            host.tick = tick;
            host.clock_ms += (dt as f64) * 1000.0;
        }
        if let Some(ref f) = self.on_tick_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, (tick, dt))?;
        }
        // If guest exports an AssemblyScript / runtime GC collector, trigger it periodically (e.g. every 10 ticks)
        if tick % 10 == 0 && let Some(ref gc) = self.collect_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            let _ = gc.call(&mut self.store, ());
        }
        Ok(())
    }

    pub fn set_peer_rtt(&mut self, player_id: i32, rtt_ms: f32, jitter_ms: f32) {
        let host = self.store.data_mut();
        host.peer_rtt_ms.insert(player_id, rtt_ms);
        host.peer_jitter_ms.insert(player_id, jitter_ms);
    }

    pub fn schema_descriptor(&self) -> Option<&[u8]> {
        self.store.data().schema_descriptor.as_deref()
    }

    pub fn call_on_input(&mut self, player_id: i32, payload: &[u8]) -> Result<(), WasmError> {
        let Some(ref on_input) = self.on_input_fn else {
            return Ok(());
        };
        self.store.set_epoch_deadline(self.epoch_deadline);
        if payload.is_empty() {
            on_input.call(&mut self.store, (player_id, 0, 0))?;
            return Ok(());
        }
        let alloc = self
            .alloc_fn
            .as_ref()
            .ok_or(WasmError::MissingExport("alloc"))?;
        let len = payload.len() as i32;
        let ptr = alloc.call(&mut self.store, len)?;
        if ptr < 0 {
            return Err(WasmError::MemoryOutOfBounds);
        }
        self.memory
            .write(&mut self.store, ptr as usize, payload)
            .map_err(|_| WasmError::MemoryOutOfBounds)?;
        on_input.call(&mut self.store, (player_id, ptr, len))?;
        Ok(())
    }

    pub fn call_on_leave(&mut self, player_id: i32) -> Result<(), WasmError> {
        if let Some(ref f) = self.on_leave_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, player_id)?;
        }
        Ok(())
    }

    pub fn call_on_drop(&mut self, player_id: i32) -> Result<(), WasmError> {
        if let Some(ref f) = self.on_drop_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, player_id)?;
        }
        Ok(())
    }

    pub fn call_on_reconnect(&mut self, player_id: i32) -> Result<(), WasmError> {
        if let Some(ref f) = self.on_reconnect_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, player_id)?;
        }
        Ok(())
    }

    pub fn take_reconnect_window(&mut self, player_id: i32) -> Option<u32> {
        self.store.data_mut().reconnect_windows.remove(&player_id)
    }

    pub fn take_lock_change(&mut self) -> Option<bool> {
        self.store.data_mut().lock_change.take()
    }

    pub fn take_max_clients_change(&mut self) -> Option<u32> {
        self.store.data_mut().max_clients_change.take()
    }

    pub fn call_on_dispose(&mut self) -> Result<(), WasmError> {
        if let Some(ref f) = self.on_dispose_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, ())?;
        }
        if let Some(ref gc) = self.collect_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            let _ = gc.call(&mut self.store, ());
        }
        Ok(())
    }

    /// Trigger guest Garbage Collector if exported (`__collect`).
    pub fn collect_garbage(&mut self) -> Result<(), WasmError> {
        if let Some(ref gc) = self.collect_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            gc.call(&mut self.store, ())?;
        }
        Ok(())
    }

    pub fn take_deltas(&mut self) -> Vec<Vec<u8>> {
        self.take_outbound()
            .into_iter()
            .map(|d| d.data)
            .collect()
    }

    pub fn take_outbound(&mut self) -> Vec<OutboundDelta> {
        self.store.data_mut().outbound_bytes = 0;
        std::mem::take(&mut self.store.data_mut().outbound_deltas)
    }

    pub fn take_kicked(&mut self) -> Vec<i32> {
        std::mem::take(&mut self.store.data_mut().kicked_players)
    }

    pub fn take_winner(&mut self) -> Option<i32> {
        self.store.data_mut().match_winner.take()
    }

    pub fn take_voice_positions(&mut self) -> Vec<(i32, [f32; 3])> {
        std::mem::take(&mut self.store.data_mut().voice_positions)
    }

    pub fn take_voice_mutes(&mut self) -> Vec<(i32, bool)> {
        std::mem::take(&mut self.store.data_mut().voice_mutes)
    }

    pub fn take_voice_deafens(&mut self) -> Vec<(i32, bool)> {
        std::mem::take(&mut self.store.data_mut().voice_deafens)
    }

    pub fn take_voice_peer_mutes(&mut self) -> Vec<(i32, i32, bool)> {
        std::mem::take(&mut self.store.data_mut().voice_peer_mutes)
    }

    pub fn host(&self) -> &HostState {
        self.store.data()
    }

    pub fn host_mut(&mut self) -> &mut HostState {
        self.store.data_mut()
    }

    /// Frames reproducing all synced entity fields, for a (re)joining client.
    pub fn state_snapshot(&self) -> Vec<Vec<u8>> {
        crate::host::encode_state_snapshot(self.store.data())
    }

    /// Drop per-player bookkeeping once a player is gone for good.
    pub fn forget_player(&mut self, player_id: i32) {
        let host = self.store.data_mut();
        host.peer_rtt_ms.remove(&player_id);
        host.peer_jitter_ms.remove(&player_id);
        host.reconnect_windows.remove(&player_id);
    }

    pub fn snapshot_memory(&self) -> Vec<u8> {
        lz4_flex::compress_prepend_size(self.memory.data(&self.store))
    }
}
