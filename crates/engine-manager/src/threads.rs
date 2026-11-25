//! Managed simulation/IO thread supervisor with graceful shutdown.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use dashmap::DashMap;
use engine_bus::Bus;
use parking_lot::Mutex;
use tracing::info;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadState {
    Starting,
    Running,
    Stopping,
    Stopped,
}

pub struct ThreadSupervisor {
    states: DashMap<String, ThreadState>,
    handles: Mutex<Vec<(String, JoinHandle<()>)>>,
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
            states: DashMap::new(),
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

    pub fn spawn<F>(&self, name: impl Into<String>, f: F)
    where
        F: FnOnce(Arc<AtomicBool>) + Send + 'static,
    {
        let name = name.into();
        self.states.insert(name.clone(), ThreadState::Starting);
        let flag = self.shutdown.clone();
        let handle = thread::spawn(move || f(flag));
        self.handles.lock().push((name, handle));
    }

    pub fn mark_thread(&self, name: &str, state: ThreadState) {
        self.states.insert(name.to_string(), state);
    }

    pub fn state_of(&self, name: &str) -> Option<ThreadState> {
        self.states.get(name).map(|s| *s)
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
            self.states.insert(name.clone(), ThreadState::Stopped);
            info!(thread = %name, "managed thread joined cleanly");
        }
    }
}
