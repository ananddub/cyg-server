//! Shared `wasmtime::Engine`, pooling allocator, epoch watchdog, and Core WASM `Module` cache.

use std::collections::HashMap;
use std::path::Path;

use engine_config::{FeaturesConfig, GameConfig};
use parking_lot::RwLock;
use wasmtime::{
    Config, Engine, InstanceAllocationStrategy, InstancePre, Linker, Module, OptLevel,
    PoolingAllocationConfig,
};

use crate::error::WasmError;
use crate::host::register_core_host;
use crate::state::HostState;

/// How far lag compensation goes back, in milliseconds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RewindLimits {
    /// View delay of players whose own is unknown.
    pub interpolation_ms: f32,
    pub max_rewind_ms: f32,
    /// Largest view delay believed from a client.
    pub max_view_delay_ms: f32,
}

/// Declarative matchmaking metadata exported by `#[game_room(filter_by = [...], sort_by = [...])]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WasmRoomMeta {
    pub filter_by: Vec<String>,
    pub sort_by: Vec<String>,
    pub max_clients: Option<u32>,
}

pub struct WasmRuntime {
    pub engine: Engine,
    pub linker: Linker<HostState>,
    max_memory_bytes: usize,
    features: FeaturesConfig,
    rewind_history_ticks: usize,
    rewind_limits: RewindLimits,
    /// `(cell size, view radius)` of interest management.
    interest_defaults: (f32, f32),
    webhooks_enabled: bool,
    backend_enabled: bool,
    modules: RwLock<HashMap<String, Module>>,
    pre_instances: RwLock<HashMap<String, InstancePre<HostState>>>,
    room_metas: RwLock<HashMap<String, WasmRoomMeta>>,
}

impl WasmRuntime {
    pub fn new(cfg: &GameConfig) -> Result<Self, WasmError> {
        let mut wasmtime_cfg = Config::new();
        wasmtime_cfg.epoch_interruption(true);
        wasmtime_cfg.cranelift_opt_level(OptLevel::Speed);
        wasmtime_cfg.wasm_simd(true);
        wasmtime_cfg.wasm_gc(true);
        wasmtime_cfg.wasm_component_model(false);
        wasmtime_cfg.wasm_threads(false);
        wasmtime_cfg.wasm_memory64(false);
        wasmtime_cfg.memory_init_cow(true);
        wasmtime_cfg.parallel_compilation(true);
        wasmtime_cfg.signals_based_traps(true);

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
        let mut linker = Linker::new(&engine);
        register_core_host(&mut linker)?;

        Ok(Self {
            engine,
            linker,
            max_memory_bytes: max_bytes,
            features: cfg.features,
            rewind_history_ticks: cfg.netcode.rollback.history_ticks as usize,
            interest_defaults: (cfg.netcode.aoi.cell_size, cfg.netcode.aoi.view_radius),
            rewind_limits: RewindLimits {
                interpolation_ms: cfg.netcode.rollback.interpolation_ms as f32,
                max_rewind_ms: cfg.netcode.rollback.max_rewind_ms as f32,
                max_view_delay_ms: cfg.netcode.rollback.max_view_delay_ms as f32,
            },
            webhooks_enabled: !cfg.webhook.url.is_empty(),
            backend_enabled: cfg.backend_ws.enabled(),
            modules: RwLock::new(HashMap::default()),
            pre_instances: RwLock::new(HashMap::default()),
            room_metas: RwLock::new(HashMap::default()),
        })
    }

    #[inline]
    pub fn webhooks_enabled(&self) -> bool {
        self.webhooks_enabled
    }

    #[inline]
    pub fn backend_enabled(&self) -> bool {
        self.backend_enabled
    }

    #[inline]
    pub fn max_memory_bytes(&self) -> usize {
        self.max_memory_bytes
    }

    #[inline]
    pub fn features(&self) -> FeaturesConfig {
        self.features
    }

    #[inline]
    pub fn rewind_history_ticks(&self) -> usize {
        self.rewind_history_ticks
    }

    pub(crate) fn interest_defaults(&self) -> (f32, f32) {
        self.interest_defaults
    }

    pub(crate) fn rewind_limits(&self) -> RewindLimits {
        self.rewind_limits
    }

    fn extract_room_meta(&self, pre: &InstancePre<HostState>) -> Option<WasmRoomMeta> {
        let mut store = wasmtime::Store::new(&self.engine, HostState::new("_meta", 0));
        store.set_epoch_deadline(10);
        let instance = pre.instantiate(&mut store).ok()?;
        let ptr_fn = instance
            .get_typed_func::<(), i32>(&mut store, "cyg_room_meta_ptr")
            .ok()?;
        let len_fn = instance
            .get_typed_func::<(), i32>(&mut store, "cyg_room_meta_len")
            .ok()?;
        let mem = instance.get_memory(&mut store, "memory")?;
        let ptr = usize::try_from(ptr_fn.call(&mut store, ()).ok()?).ok()?;
        let len = usize::try_from(len_fn.call(&mut store, ()).ok()?).ok()?;
        let bytes = mem.data(&store).get(ptr..ptr.checked_add(len)?)?;
        let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let str_list = |k: &str| -> Vec<String> {
            v.get(k)
                .and_then(|a| a.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        Some(WasmRoomMeta {
            filter_by: str_list("filter_by"),
            sort_by: str_list("sort_by"),
            max_clients: v
                .get("max_clients")
                .and_then(|n| n.as_u64())
                .and_then(|n| u32::try_from(n).ok()),
        })
    }

    fn cache_module(&self, key: &str, module: Module) -> Result<Module, WasmError> {
        let pre = self.linker.instantiate_pre(&module)?;
        if let Some(meta) = self.extract_room_meta(&pre) {
            self.room_metas.write().insert(key.to_string(), meta);
        }
        self.modules.write().insert(key.to_string(), module.clone());
        self.pre_instances.write().insert(key.to_string(), pre);
        Ok(module)
    }

    pub fn room_meta(&self, key: &str) -> Option<WasmRoomMeta> {
        self.room_metas.read().get(key).cloned()
    }

    pub fn all_room_metas(&self) -> Vec<(String, WasmRoomMeta)> {
        self.room_metas
            .read()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Compile a Core WASM binary/WAT once and cache `InstancePre` for microsecond room spawn.
    pub fn compile_and_cache(&self, key: &str, wasm_bytes: &[u8]) -> Result<Module, WasmError> {
        let module = Module::new(&self.engine, wasm_bytes)?;
        self.cache_module(key, module)
    }

    pub fn get_module(&self, key: &str) -> Option<Module> {
        self.modules.read().get(key).cloned()
    }

    pub fn get_pre_instance(&self, key: &str) -> Option<InstancePre<HostState>> {
        self.pre_instances.read().get(key).cloned()
    }

    /// Export a cached compiled `Module` as `.cwasm` bytes for instant 0ms boot on restart.
    pub fn serialize_module(&self, key: &str) -> Result<Option<Vec<u8>>, WasmError> {
        let guard = self.modules.read();
        let Some(module) = guard.get(key) else {
            return Ok(None);
        };
        Ok(Some(module.serialize()?))
    }

    /// Load trusted `.cwasm` bytes previously produced by [`Self::serialize_module`].
    ///
    /// # Safety
    /// `cwasm_bytes` must come from a trusted `Module::serialize` call on this Wasmtime version.
    pub unsafe fn load_precompiled(
        &self,
        key: &str,
        cwasm_bytes: &[u8],
    ) -> Result<Module, WasmError> {
        let module = unsafe { Module::deserialize(&self.engine, cwasm_bytes)? };
        self.cache_module(key, module)
    }

    /// Load pre-compiled `.cwasm` keyed by `blake3(wasm_bytes)`, or compile and persist it.
    ///
    /// # Safety
    /// Any pre-existing `.cwasm` file must be a trusted artifact from this Wasmtime version.
    pub unsafe fn compile_or_load_cached(
        &self,
        key: &str,
        wasm_bytes: &[u8],
        cache_path: &Path,
    ) -> Result<Module, WasmError> {
        let hash = blake3::hash(wasm_bytes).to_hex();
        let hashed_path = cache_path.with_extension(format!("{}.cwasm", &hash[..16]));
        if hashed_path.exists()
            && let Ok(module) = unsafe { Module::deserialize_file(&self.engine, &hashed_path) }
        {
            return self.cache_module(key, module);
        }
        let module = self.compile_and_cache(key, wasm_bytes)?;
        if let Ok(serialized) = module.serialize() {
            if let Some(parent) = hashed_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&hashed_path, serialized);
        }
        Ok(module)
    }

    /// Advance the global epoch counter (called periodically by watchdog thread).
    #[inline]
    pub fn tick_epoch(&self) {
        self.engine.increment_epoch();
    }
}
