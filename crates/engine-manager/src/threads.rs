//! Managed simulation/IO thread supervisor (`scc::HashMap` + `FxBuildHasher` + `core_affinity`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use engine_bus::Bus;
use parking_lot::Mutex;
use rustc_hash::FxBuildHasher;
use smol_str::SmolStr;
use tracing::info;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadState {
    Starting,
    Running,
    Stopping,
    Stopped,
}

pub struct ThreadSupervisor {
    states: scc::HashMap<SmolStr, ThreadState, FxBuildHasher>,
    handles: Mutex<Vec<(SmolStr, JoinHandle<()>)>>,
    shutdown: Arc<AtomicBool>,
}

impl Default for ThreadSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl ThreadSupervisor {
    pub fn new() -> Self {
        Self {
            states: scc::HashMap::with_hasher(FxBuildHasher),
            handles: Mutex::new(Vec::new()),
            shutdown: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn shutdown_flag(&self) -> Arc<AtomicBool> {
        self.shutdown.clone()
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    pub fn spawn<F>(&self, name: impl Into<SmolStr>, f: F)
    where
        F: FnOnce(Arc<AtomicBool>) + Send + 'static,
    {
        let name = name.into();
        let _ = self.states.upsert_sync(name.clone(), ThreadState::Starting);
        let flag = self.shutdown.clone();
        let handle = thread::spawn(move || f(flag));
        self.handles.lock().push((name, handle));
    }

    /// Spawn a thread pinned to a physical CPU core (`core_idx % available_cores`) for L1/L2 cache locality.
    pub fn spawn_pinned<F>(&self, name: impl Into<SmolStr>, core_idx: usize, f: F)
    where
        F: FnOnce(Arc<AtomicBool>) + Send + 'static,
    {
        let name = name.into();
        let _ = self.states.upsert_sync(name.clone(), ThreadState::Starting);
        let flag = self.shutdown.clone();
        let cores = core_affinity::get_core_ids().unwrap_or_default();
        let target_core = (!cores.is_empty()).then(|| cores[core_idx % cores.len()]);

        let handle = thread::spawn(move || {
            if let Some(core) = target_core {
                let _ = core_affinity::set_for_current(core);
            }
            f(flag);
        });
        self.handles.lock().push((name, handle));
    }

    pub fn available_cores() -> usize {
        core_affinity::get_core_ids().map(|c| c.len()).unwrap_or(1)
    }

    pub fn mark_thread(&self, name: &str, state: ThreadState) {
        let _ = self.states.upsert_sync(SmolStr::from(name), state);
    }

    pub fn state_of(&self, name: &str) -> Option<ThreadState> {
        self.states.get_sync(name).map(|s| *s)
    }

    pub fn request_shutdown(&self, bus: Option<&Bus>) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(b) = bus {
            b.request_drain();
        }
    }

    pub fn join_all(&self) {
        let handles = std::mem::take(&mut *self.handles.lock());
        for (name, handle) in handles {
            let _ = handle.join();
            let _ = self.states.upsert_sync(name.clone(), ThreadState::Stopped);
            info!(thread = %name, "managed thread joined cleanly");
        }
    }
}
