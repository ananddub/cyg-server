//! Sandboxed per-room WASM instance with typed lifecycle calls and LZ4 memory snapshots.

use wasmtime::{Memory, Module, Store, TypedFunc};

use crate::error::WasmError;
use crate::host_api::HostState;
use crate::runtime::WasmRuntime;

pub struct WasmRoom {
    store: Store<HostState>,
    memory: Memory,
    epoch_deadline: u64,

    fn_on_create: Option<TypedFunc<(), ()>>,
    fn_on_join: Option<TypedFunc<i32, ()>>,
    fn_on_tick: Option<TypedFunc<(i32, f32), ()>>,
    fn_on_input: Option<TypedFunc<(i32, i32, i32), ()>>,
    fn_on_leave: Option<TypedFunc<i32, ()>>,
    fn_on_dispose: Option<TypedFunc<(), ()>>,
    fn_alloc: Option<TypedFunc<i32, i32>>,
}

impl WasmRoom {
    pub fn instantiate(
        runtime: &WasmRuntime,
        module: &Module,
        room_id: impl Into<String>,
        seed: u64,
        epoch_deadline: u64,
    ) -> Result<Self, WasmError> {
        let mut store = Store::new(&runtime.engine, HostState::new(room_id, seed));
        let deadline = epoch_deadline.max(1);
        store.set_epoch_deadline(deadline);

        let instance = runtime.linker.instantiate(&mut store, module)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or(WasmError::MissingExport("memory"))?;

        let fn_on_create = instance
            .get_typed_func::<(), ()>(&mut store, "on_create")
            .ok();
        let fn_on_join = instance
            .get_typed_func::<i32, ()>(&mut store, "on_join")
            .ok();
        let fn_on_tick = instance
            .get_typed_func::<(i32, f32), ()>(&mut store, "on_tick")
            .ok();
        let fn_on_input = instance
            .get_typed_func::<(i32, i32, i32), ()>(&mut store, "on_input")
            .ok();
        let fn_on_leave = instance
            .get_typed_func::<i32, ()>(&mut store, "on_leave")
            .ok();
        let fn_on_dispose = instance
            .get_typed_func::<(), ()>(&mut store, "on_dispose")
            .ok();
        let fn_alloc = instance
            .get_typed_func::<i32, i32>(&mut store, "alloc")
            .ok();

        Ok(Self {
            store,
            memory,
            epoch_deadline: deadline,
            fn_on_create,
            fn_on_join,
            fn_on_tick,
            fn_on_input,
            fn_on_leave,
            fn_on_dispose,
            fn_alloc,
        })
    }

    pub fn call_on_create(&mut self) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        if let Some(f) = &self.fn_on_create {
            f.call(&mut self.store, ())?;
        }
        Ok(())
    }

    pub fn call_on_join(&mut self, player_id: i32) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        if let Some(f) = &self.fn_on_join {
            f.call(&mut self.store, player_id)?;
        }
        Ok(())
    }

    pub fn call_on_tick(&mut self, tick: i32, dt: f32) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        if let Some(f) = &self.fn_on_tick {
            f.call(&mut self.store, (tick, dt))?;
        }
        Ok(())
    }

    pub fn call_on_input(&mut self, player_id: i32, payload: &[u8]) -> Result<(), WasmError> {
        let (Some(on_input), Some(alloc)) = (&self.fn_on_input, &self.fn_alloc) else {
            return Ok(());
        };
        self.store.set_epoch_deadline(self.epoch_deadline);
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
        self.store.set_epoch_deadline(self.epoch_deadline);
        if let Some(f) = &self.fn_on_leave {
            f.call(&mut self.store, player_id)?;
        }
        Ok(())
    }

    pub fn call_on_dispose(&mut self) -> Result<(), WasmError> {
        self.store.set_epoch_deadline(self.epoch_deadline);
        if let Some(f) = &self.fn_on_dispose {
            f.call(&mut self.store, ())?;
        }
        Ok(())
    }

    pub fn take_deltas(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.store.data_mut().outbound_deltas)
    }

    pub fn logs(&self) -> &[String] {
        &self.store.data().logs
    }

    pub fn host(&self) -> &HostState {
        self.store.data()
    }

    pub fn host_mut(&mut self) -> &mut HostState {
        self.store.data_mut()
    }

    /// Compress the entire WASM linear memory with LZ4 for hibernation or rollback.
    pub fn snapshot_memory(&self) -> Vec<u8> {
        lz4_flex::compress_prepend_size(self.memory.data(&self.store))
    }

    /// Restore WASM linear memory from a previous LZ4 snapshot.
    pub fn restore_memory(&mut self, compressed: &[u8]) -> Result<(), WasmError> {
        let raw = lz4_flex::decompress_size_prepended(compressed)?;
        let mem_len = self.memory.data(&self.store).len();
        if raw.len() > mem_len {
            return Err(WasmError::MemoryOutOfBounds);
        }
        self.memory
            .write(&mut self.store, 0, &raw)
            .map_err(|_| WasmError::MemoryOutOfBounds)?;
        Ok(())
    }
}
