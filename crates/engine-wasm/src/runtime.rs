//! Shared `wasmtime::Engine`, pooling allocator, epoch watchdog, and compiled module cache.

use engine_config::GameConfig;
use parking_lot::RwLock;
use rustc_hash::FxHashMap;
use wasmtime::{Config, Engine, InstanceAllocationStrategy, Linker, Module, PoolingAllocationConfig};

use crate::error::WasmError;
use crate::host_api::{HostState, register_host_functions};

pub struct WasmRuntime {
    pub engine: Engine,
    pub linker: Linker<HostState>,
    modules: RwLock<FxHashMap<String, Module>>,
}

impl WasmRuntime {
    pub fn new(cfg: &GameConfig) -> Result<Self, WasmError> {
        let mut wasmtime_cfg = Config::new();
        wasmtime_cfg.epoch_interruption(true);

        if cfg.wasm_pooling {
            let mut pool = PoolingAllocationConfig::default();
            let max_bytes = (cfg.wasm_max_memory_mb.max(1) as usize) * 1024 * 1024;
            pool.max_memory_size(max_bytes);
            wasmtime_cfg.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
        }

        let engine = Engine::new(&wasmtime_cfg)?;
        let mut linker = Linker::new(&engine);
        register_host_functions(&mut linker)?;

        Ok(Self {
            engine,
            linker,
            modules: RwLock::new(FxHashMap::default()),
        })
    }

    /// Compile WASM/WAT bytes once and cache the `Module` for instant multi-room reuse.
    pub fn compile_and_cache(&self, key: &str, wasm_bytes: &[u8]) -> Result<Module, WasmError> {
        let module = Module::new(&self.engine, wasm_bytes)?;
        self.modules.write().insert(key.to_string(), module.clone());
        Ok(module)
    }

    pub fn get_module(&self, key: &str) -> Option<Module> {
        self.modules.read().get(key).cloned()
    }

    /// Export a cached compiled `Module` as pre-compiled `.cwasm` bytes for instant boot on restart.
    pub fn serialize_module(&self, key: &str) -> Result<Option<Vec<u8>>, WasmError> {
        let guard = self.modules.read();
        let Some(module) = guard.get(key) else {
            return Ok(None);
        };
        Ok(Some(module.serialize()?))
    }

    /// Load trusted `.cwasm` bytes previously produced by [`Self::serialize_module`] (0ms compile).
    ///
    /// # Safety
    /// `cwasm_bytes` must come from a trusted `Module::serialize` call on the same Wasmtime version.
    pub unsafe fn load_precompiled(
        &self,
        key: &str,
        cwasm_bytes: &[u8],
    ) -> Result<Module, WasmError> {
        let module = unsafe { Module::deserialize(&self.engine, cwasm_bytes)? };
        self.modules.write().insert(key.to_string(), module.clone());
        Ok(module)
    }

    /// Advance the global epoch counter (called periodically by watchdog thread).
    #[inline]
    pub fn tick_epoch(&self) {
        self.engine.increment_epoch();
    }
}
