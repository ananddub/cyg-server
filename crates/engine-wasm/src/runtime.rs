//! Shared `wasmtime::Engine`, pooling allocator, epoch watchdog, and WIT Component cache.

use std::path::Path;

use engine_config::GameConfig;
use parking_lot::RwLock;
use rustc_hash::FxHashMap;
use wasmtime::component::{Component, Linker as ComponentLinker};
use wasmtime::{Config, Engine, InstanceAllocationStrategy, OptLevel, PoolingAllocationConfig};

use crate::error::WasmError;
use crate::state::HostState;
use crate::wit_host::{GameWorldPre, register_component_host};

pub struct WasmRuntime {
    pub engine: Engine,
    pub linker: ComponentLinker<HostState>,
    max_memory_bytes: usize,
    components: RwLock<FxHashMap<String, Component>>,
    pre_worlds: RwLock<FxHashMap<String, GameWorldPre<HostState>>>,
}

impl WasmRuntime {
    pub fn new(cfg: &GameConfig) -> Result<Self, WasmError> {
        let mut wasmtime_cfg = Config::new();
        wasmtime_cfg.epoch_interruption(true);
        wasmtime_cfg.cranelift_opt_level(OptLevel::Speed);
        wasmtime_cfg.wasm_simd(true);
        wasmtime_cfg.wasm_component_model(true);

        let max_bytes = (cfg.wasm_max_memory_mb.max(1) as usize) * 1024 * 1024;
        if cfg.wasm_pooling {
            let mut pool = PoolingAllocationConfig::default();
            let max_rooms = cfg.max_rooms.max(1) as u32;
            pool.total_core_instances(max_rooms);
            pool.total_memories(max_rooms);
            pool.total_tables(max_rooms);
            pool.max_memory_size(max_bytes);
            wasmtime_cfg.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
        }

        let engine = Engine::new(&wasmtime_cfg)?;
        let mut linker = ComponentLinker::new(&engine);
        register_component_host(&mut linker)?;

        Ok(Self {
            engine,
            linker,
            max_memory_bytes: max_bytes,
            components: RwLock::new(FxHashMap::default()),
            pre_worlds: RwLock::new(FxHashMap::default()),
        })
    }

    #[inline]
    pub fn max_memory_bytes(&self) -> usize {
        self.max_memory_bytes
    }

    fn cache_component(&self, key: &str, component: Component) -> Result<Component, WasmError> {
        let pre = self.linker.instantiate_pre(&component)?;
        let world_pre = GameWorldPre::new(pre)?;
        self.components
            .write()
            .insert(key.to_string(), component.clone());
        self.pre_worlds.write().insert(key.to_string(), world_pre);
        Ok(component)
    }

    /// Compile a WIT Component binary/WAT once and cache `GameWorldPre` for microsecond room spawn.
    pub fn compile_and_cache(
        &self,
        key: &str,
        component_bytes: &[u8],
    ) -> Result<Component, WasmError> {
        let component = Component::new(&self.engine, component_bytes)?;
        self.cache_component(key, component)
    }

    pub fn get_component(&self, key: &str) -> Option<Component> {
        self.components.read().get(key).cloned()
    }

    pub fn get_pre_instance(&self, key: &str) -> Option<GameWorldPre<HostState>> {
        self.pre_worlds.read().get(key).cloned()
    }

    /// Export a cached compiled `Component` as `.cwasm` bytes for instant 0ms boot on restart.
    pub fn serialize_component(&self, key: &str) -> Result<Option<Vec<u8>>, WasmError> {
        let guard = self.components.read();
        let Some(component) = guard.get(key) else {
            return Ok(None);
        };
        Ok(Some(component.serialize()?))
    }

    /// Load trusted `.cwasm` bytes previously produced by [`Self::serialize_component`].
    ///
    /// # Safety
    /// `cwasm_bytes` must come from a trusted `Component::serialize` call on this Wasmtime version.
    pub unsafe fn load_precompiled(
        &self,
        key: &str,
        cwasm_bytes: &[u8],
    ) -> Result<Component, WasmError> {
        let component = unsafe { Component::deserialize(&self.engine, cwasm_bytes)? };
        self.cache_component(key, component)
    }

    /// Load pre-compiled `.cwasm` keyed by `blake3(component_bytes)`, or compile and persist it.
    ///
    /// # Safety
    /// Any pre-existing `.cwasm` file must be a trusted artifact from this Wasmtime version.
    pub unsafe fn compile_or_load_cached(
        &self,
        key: &str,
        component_bytes: &[u8],
        cache_path: &Path,
    ) -> Result<Component, WasmError> {
        let hash = blake3::hash(component_bytes).to_hex();
        let hashed_path = cache_path.with_extension(format!("{}.cwasm", &hash[..16]));
        if hashed_path.exists()
            && let Ok(component) =
                unsafe { Component::deserialize_file(&self.engine, &hashed_path) }
        {
            return self.cache_component(key, component);
        }
        let component = self.compile_and_cache(key, component_bytes)?;
        if let Ok(serialized) = component.serialize() {
            if let Some(parent) = hashed_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&hashed_path, serialized);
        }
        Ok(component)
    }

    /// Advance the global epoch counter (called periodically by watchdog thread).
    #[inline]
    pub fn tick_epoch(&self) {
        self.engine.increment_epoch();
    }
}
