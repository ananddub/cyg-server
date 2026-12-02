//! Sandboxed per-room Core WASM instance (`WasmRoom`).

use wasmtime::{Instance, InstancePre, Memory, Module, Store, TypedFunc};

use crate::error::WasmError;
use crate::runtime::WasmRuntime;
use crate::state::{HostState, OutboundDelta};
use crate::sync::stamp_state;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRefusal {
    pub code: i32,
    pub message: String,
}

pub struct WasmRoom {
    store: Store<HostState>,
    memory: Memory,
    alloc_fn: Option<TypedFunc<i32, i32>>,
    on_create_fn: Option<TypedFunc<(), ()>>,
    on_auth_fn: Option<TypedFunc<i32, i32>>,
    on_webhook_fn: Option<TypedFunc<(i32, i32, i32, i32), ()>>,
    on_backend_fn: Option<TypedFunc<(i32, i32, i32, i32), ()>>,
    on_join_fn: Option<TypedFunc<i32, ()>>,
    on_tick_fn: Option<TypedFunc<(i32, f32), ()>>,
    on_input_fn: Option<TypedFunc<(i32, i32, i32), ()>>,
    on_command_fn: Option<TypedFunc<(i32, i32, i32, i32), ()>>,
    on_leave_fn: Option<TypedFunc<(i32, i32), ()>>,
    on_leave_legacy_fn: Option<TypedFunc<i32, ()>>,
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
        store.data_mut().webhooks_enabled = runtime.webhooks_enabled();
        store.data_mut().backend_enabled = runtime.backend_enabled();
        let limits = runtime.rewind_limits();
        store.data_mut().default_view_delay_ms = limits.interpolation_ms;
        store.data_mut().max_rewind_ms = limits.max_rewind_ms;
        store.data_mut().max_view_delay_ms = limits.max_view_delay_ms;
        let (cell_size, view_radius) = runtime.interest_defaults();
        store
            .data_mut()
            .sync
            .configure_interest(cell_size, view_radius);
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
        let on_auth_fn = instance
            .get_typed_func::<i32, i32>(&mut store, "on_auth")
            .ok();
        let on_webhook_fn = instance
            .get_typed_func::<(i32, i32, i32, i32), ()>(&mut store, "on_webhook")
            .ok();
        let on_backend_fn = instance
            .get_typed_func::<(i32, i32, i32, i32), ()>(&mut store, "on_backend")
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
        let on_command_fn = instance
            .get_typed_func::<(i32, i32, i32, i32), ()>(&mut store, "on_command")
            .ok();
        let on_leave_fn = instance
            .get_typed_func::<(i32, i32), ()>(&mut store, "on_leave")
            .ok();
        let on_leave_legacy_fn = if on_leave_fn.is_none() {
            instance
                .get_typed_func::<i32, ()>(&mut store, "on_leave")
                .ok()
        } else {
            None
        };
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
            on_auth_fn,
            on_webhook_fn,
            on_backend_fn,
            on_join_fn,
            on_tick_fn,
            on_input_fn,
            on_command_fn,
            on_leave_fn,
            on_leave_legacy_fn,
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

    /// Tell the guest its room type and creation options; call before `on_create`.
    pub fn set_room_info(&mut self, room_type: &str, options_json: Option<&str>) {
        let host = self.store.data_mut();
        host.room_type = room_type.to_string();
        host.room_options = options_json
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
    }

    /// Store `{"options": ..., "auth": ...}` for a player before `on_auth`.
    pub fn set_join_data(&mut self, player_id: i32, json: &str) {
        if let Ok(value) = serde_json::from_str(json) {
            self.store.data_mut().join_data.insert(player_id, value);
        }
    }

    /// Ask the room whether the player may join, returning any structured
    /// `AuthError` reported by the guest if refused. Rooms without `on_auth` accept.
    pub fn call_on_auth_with_reason(
        &mut self,
        player_id: i32,
    ) -> Result<Result<(), Option<AuthRefusal>>, WasmError> {
        let Some(ref f) = self.on_auth_fn else {
            return Ok(Ok(()));
        };
        self.store.data_mut().auth_errors.remove(&player_id);
        self.store.set_epoch_deadline(self.epoch_deadline);
        let accepted = f.call(&mut self.store, player_id)? != 0;
        if accepted {
            self.store.data_mut().auth_errors.remove(&player_id);
            Ok(Ok(()))
        } else {
            let err = self
                .store
                .data_mut()
                .auth_errors
                .remove(&player_id)
                .map(|(code, message)| AuthRefusal { code, message });
            Ok(Err(err))
        }
    }

    /// Ask the room whether the player may join. Rooms without `on_auth` accept.
    pub fn call_on_auth(&mut self, player_id: i32) -> Result<bool, WasmError> {
        Ok(self.call_on_auth_with_reason(player_id)?.is_ok())
    }

    /// Matchmaking visibility changes requested since the last call.
    pub fn take_listing_change(&mut self) -> Option<crate::state::ListingRequest> {
        let host = self.store.data_mut();
        std::mem::take(&mut host.listing_changed).then(|| host.listing.clone())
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
            if dt > 0.0 {
                host.tick_seconds = dt;
            }
            if !host.clock_server {
                host.clock_ms += (dt as f64) * 1000.0;
            }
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

    /// The server tick and monotonic time that state sent from now on is from.
    pub fn set_server_time(&mut self, tick: i32, server_ms: u64) {
        let host = self.store.data_mut();
        host.tick = tick;
        // Clients follow the wrap-around of the lower 32 bits.
        host.server_ms = server_ms as u32;
        // The room clock is the server's own (full width): a guest reading it (trains, round timers, input
        // stamps) agrees with the `serverTime` clients estimate, however long the server ran before this room.
        host.clock_ms = server_ms as f64;
        host.clock_server = true;
    }

    /// How far behind the server the player's client says it draws.
    pub fn set_reported_view_delay(&mut self, player_id: i32, delay_ms: f32) {
        let host = self.store.data_mut();
        host.reported_view_delay_ms.insert(player_id, delay_ms);
    }

    pub fn set_peer_rtt(&mut self, player_id: i32, rtt_ms: f32, jitter_ms: f32) {
        let host = self.store.data_mut();
        host.peer_rtt_ms.insert(player_id, rtt_ms);
        host.peer_jitter_ms.insert(player_id, jitter_ms);
    }

    pub fn schema_descriptor(&self) -> Option<&[u8]> {
        self.store.data().schema_descriptor.as_deref()
    }

    /// Take the latest schema descriptor if updated since the last call (for in-band sync).
    pub fn take_schema_update(&mut self) -> Option<Vec<u8>> {
        let data = self.store.data_mut();
        if data.schema_dirty {
            data.schema_dirty = false;
            data.schema_descriptor.clone()
        } else {
            None
        }
    }

    pub fn call_on_input(&mut self, player_id: i32, payload: &[u8]) -> Result<(), WasmError> {
        let Some(on_input) = self.on_input_fn.clone() else {
            return Ok(());
        };
        self.store.set_epoch_deadline(self.epoch_deadline);
        let (ptr, len) = self.write_payload(payload)?;
        on_input.call(&mut self.store, (player_id, ptr, len))?;
        Ok(())
    }

    /// Run a numbered player command through `on_command`, or through `on_input`
    /// if the room has no such export. While it runs, lag compensation goes back
    /// `waited_ms` further: the time the command waited to be run.
    pub fn call_on_command(
        &mut self,
        player_id: i32,
        number: u32,
        payload: &[u8],
        waited_ms: f32,
    ) -> Result<(), WasmError> {
        self.store.data_mut().command_wait_ms = waited_ms;
        let result = self.run_command(player_id, number, payload);
        self.store.data_mut().command_wait_ms = 0.0;
        result
    }

    fn run_command(&mut self, player_id: i32, number: u32, payload: &[u8]) -> Result<(), WasmError> {
        let Some(on_command) = self.on_command_fn.clone() else {
            return self.call_on_input(player_id, payload);
        };
        self.store.set_epoch_deadline(self.epoch_deadline);
        let (ptr, len) = self.write_payload(payload)?;
        on_command.call(&mut self.store, (player_id, number as i32, ptr, len))?;
        Ok(())
    }

    /// Copy `payload` into a buffer the guest allocates; `(0, 0)` if empty.
    fn write_payload(&mut self, payload: &[u8]) -> Result<(i32, i32), WasmError> {
        if payload.is_empty() {
            return Ok((0, 0));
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
        Ok((ptr, len))
    }

    /// Backend requests queued since the last call.
    pub fn take_webhooks(&mut self) -> Vec<(i32, String, String)> {
        std::mem::take(&mut self.store.data_mut().webhook_requests)
    }

    /// Outbound backend WS events queued since the last call.
    pub fn take_backend_out(&mut self) -> Vec<(String, Vec<u8>)> {
        std::mem::take(&mut self.store.data_mut().backend_out)
    }

    /// Like [`Self::take_backend_out`], but swaps into a caller-owned buffer so
    /// both sides keep their capacity (no per-tick allocation). `out` is cleared first.
    pub fn take_backend_out_into(&mut self, out: &mut Vec<(String, Vec<u8>)>) {
        out.clear();
        std::mem::swap(out, &mut self.store.data_mut().backend_out);
    }

    /// Update the cached backend WS connection flag visible to `ctx.backend().connected()`.
    pub fn set_backend_connected(&mut self, connected: bool) {
        self.store.data_mut().backend_connected = connected;
    }

    /// Deliver an inbound backend WS event to `on_backend(ev_ptr, ev_len, ptr, len)`.
    /// Returns `Ok(false)` when the guest does not export `on_backend`.
    pub fn call_on_backend(&mut self, event: &str, data: &[u8]) -> Result<bool, WasmError> {
        let Some(ref on_backend) = self.on_backend_fn else {
            return Ok(false);
        };
        let on_backend = on_backend.clone();
        self.store.set_epoch_deadline(self.epoch_deadline);
        let (ep, el) = self.write_payload(event.as_bytes())?;
        let (dp, dl) = self.write_payload(data)?;
        on_backend.call(&mut self.store, (ep, el, dp, dl))?;
        Ok(true)
    }

    /// Hand a reply to `on_webhook(request_id, status, ptr, len)`.
    pub fn call_on_webhook(
        &mut self,
        request_id: i32,
        status: u16,
        body: &[u8],
    ) -> Result<(), WasmError> {
        let host = self.store.data_mut();
        host.webhooks_pending = host.webhooks_pending.saturating_sub(1);
        let Some(ref on_webhook) = self.on_webhook_fn else {
            return Ok(());
        };
        self.store.set_epoch_deadline(self.epoch_deadline);
        let mut ptr = 0;
        if !body.is_empty() {
            let alloc = self
                .alloc_fn
                .as_ref()
                .ok_or(WasmError::MissingExport("alloc"))?;
            ptr = alloc.call(&mut self.store, body.len() as i32)?;
            if ptr < 0 {
                return Err(WasmError::MemoryOutOfBounds);
            }
            self.memory
                .write(&mut self.store, ptr as usize, body)
                .map_err(|_| WasmError::MemoryOutOfBounds)?;
        }
        on_webhook.call(
            &mut self.store,
            (request_id, i32::from(status), ptr, body.len() as i32),
        )?;
        Ok(())
    }

    pub fn call_on_leave(&mut self, player_id: i32, consented: bool) -> Result<(), WasmError> {
        if let Some(ref f) = self.on_leave_fn {
            self.store.set_epoch_deadline(self.epoch_deadline);
            f.call(&mut self.store, (player_id, i32::from(consented)))?;
        } else if let Some(ref f) = self.on_leave_legacy_fn {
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
        let mut out = Vec::new();
        self.take_deltas_into(&mut out);
        out
    }

    /// Payloads of the queued deltas moved (not copied) into `out`, which is cleared first.
    pub fn take_deltas_into(&mut self, out: &mut Vec<Vec<u8>>) {
        out.clear();
        let host = self.store.data_mut();
        host.outbound_bytes = 0;
        out.extend(host.outbound_deltas.drain(..).map(|d| d.data));
    }

    pub fn take_outbound(&mut self) -> Vec<OutboundDelta> {
        self.store.data_mut().outbound_bytes = 0;
        std::mem::take(&mut self.store.data_mut().outbound_deltas)
    }

    /// Like [`Self::take_outbound`], but swaps into a caller-owned buffer so the
    /// per-tick queue keeps its capacity on both sides. `out` is cleared first.
    pub fn take_outbound_into(&mut self, out: &mut Vec<OutboundDelta>) {
        out.clear();
        let host = self.store.data_mut();
        host.outbound_bytes = 0;
        std::mem::swap(out, &mut host.outbound_deltas);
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

    /// Frames reproducing the state a (re)joining player may see, closed by a
    /// [`crate::TAG_SYNC_END`] frame. Empty for rooms without synced state.
    pub fn state_snapshot(&mut self, player_id: i32) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        self.state_snapshot_into(player_id, &mut out);
        out
    }

    /// [`Self::state_snapshot`] into a caller-owned buffer (cleared first), so
    /// the outer frame list is reused across joins.
    pub fn state_snapshot_into(&mut self, player_id: i32, out: &mut Vec<Vec<u8>>) {
        out.clear();
        // What is near the player belongs in it.
        self.store.data_mut().sync.update_interest(player_id);
        let host = self.store.data();
        if host.sync.is_empty() && host.schema_descriptor.is_none() {
            return;
        }
        *out = host.sync.snapshot(player_id);
        for frame in out.iter_mut() {
            stamp_state(frame, host.tick, host.server_ms);
        }
        out.push(vec![engine_webrtc_protocol::state::tag::SYNC_END]);
    }

    /// Drop per-player bookkeeping once a player is gone for good.
    pub fn forget_player(&mut self, player_id: i32) {
        let host = self.store.data_mut();
        host.peer_rtt_ms.remove(&player_id);
        host.view_delay_ms.remove(&player_id);
        host.reported_view_delay_ms.remove(&player_id);
        host.peer_jitter_ms.remove(&player_id);
        host.join_data.remove(&player_id);
        host.auth_errors.remove(&player_id);
        host.sync.forget_player(player_id);
        host.reconnect_windows.remove(&player_id);
    }

    pub fn snapshot_memory(&self) -> Vec<u8> {
        lz4_flex::compress_prepend_size(self.memory.data(&self.store))
    }
}
