//! Pinned fixed-timestep simulation loop bridging `engine-bus`, `engine-core`, `engine-wasm`, and `engine-manager`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytes::Bytes;
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, OutFrame, PeerId, RoomSnapshot, SeatClaim, SimCommand, VoiceCommand};
use engine_config::{LifecycleConfig, SharedConfig};
use engine_core::{FixedClock, MessageRateLimits, RateDecision};
use engine_manager::{RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry};
use engine_wasm::{WasmPreInstance, WasmRoom, WasmRuntime};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use smol_str::SmolStr;
use tracing::{debug, info, warn};

use crate::rooms::BuiltinRoom;

/// A room whose tick traps this many times in a row is destroyed: a trapped
/// guest may have left its own state half-updated.
const MAX_CONSECUTIVE_TRAPS: u32 = 3;

pub struct SimLoopCtx {
    pub config: SharedConfig,
    pub bus: Arc<Bus>,
    pub rooms: Arc<RoomRegistry>,
    pub wasm: Arc<WasmRuntime>,
    pub telemetry: Arc<TickTelemetry>,
    pub default_module_key: Option<String>,
}

struct PeerBinding {
    player_id: i64,
    room: SmolStr,
    /// Seat token this peer joined with; resumes the seat after a disconnect.
    session: Option<SmolStr>,
}

struct HeldSeat {
    room: SmolStr,
    player_id: i64,
    expires_ms: u64,
    session: Option<SmolStr>,
}

type Bindings = FxHashMap<PeerId, PeerBinding>;
type RoomPeers = SmallVec<[PeerId; 16]>;

struct SimState {
    wasm_rooms: FxHashMap<SmolStr, WasmRoom>,
    builtin_rooms: FxHashMap<SmolStr, BuiltinRoom>,
    peer_bindings: Bindings,
    player_to_peer: FxHashMap<i64, PeerId>,
    room_peers: FxHashMap<SmolStr, RoomPeers>,
    /// Keyed by seat token, or by peer id for peers that joined without one.
    held_seats: FxHashMap<SmolStr, HeldSeat>,
    trap_counts: FxHashMap<SmolStr, u32>,
    next_player_id: i64,
    rate_limits: MessageRateLimits,
    epoch_deadline: u64,
    default_max_clients: u32,
    default_pre: Option<WasmPreInstance>,
    voice_enabled: bool,
}

impl SimState {
    fn new(
        ctx: &SimLoopCtx,
        max_msgs_per_sec: u32,
        epoch_deadline: u64,
        max_clients: u32,
        voice_enabled: bool,
    ) -> Self {
        let default_pre = ctx
            .default_module_key
            .as_deref()
            .and_then(|key| ctx.wasm.get_pre_instance(key));
        Self {
            wasm_rooms: FxHashMap::default(),
            builtin_rooms: FxHashMap::default(),
            peer_bindings: FxHashMap::default(),
            player_to_peer: FxHashMap::default(),
            room_peers: FxHashMap::default(),
            held_seats: FxHashMap::default(),
            trap_counts: FxHashMap::default(),
            next_player_id: 1,
            rate_limits: MessageRateLimits::new(max_msgs_per_sec, 10),
            epoch_deadline,
            default_max_clients: max_clients,
            default_pre,
            voice_enabled,
        }
    }

    /// Make sure the room is registered and its logic is running.
    fn ensure_room_spawned(
        &mut self,
        ctx: &SimLoopCtx,
        room: &SmolStr,
        tick: u64,
        now_ms: u64,
    ) -> bool {
        if !ctx.rooms.contains(room.as_str()) {
            let _ = ctx.rooms.create_room(
                room.clone(),
                "default",
                self.default_max_clients,
                false,
                now_ms,
            );
        }
        // Without a registry entry (room limit reached) nothing may be spawned.
        if !ctx.rooms.contains(room.as_str()) {
            return false;
        }
        if self.builtin_rooms.contains_key(room) || self.wasm_rooms.contains_key(room) {
            return true;
        }
        if let Some(br) = BuiltinRoom::from_name(room.as_str()) {
            self.builtin_rooms.insert(room.clone(), br);
            return true;
        }
        let Some(ref pre) = self.default_pre else {
            return true;
        };
        let spawned = WasmRoom::instantiate_pre(
            &ctx.wasm,
            pre,
            room.as_str(),
            tick.max(1),
            self.epoch_deadline,
        )
        .and_then(|mut wr| wr.call_on_create().map(|()| wr));
        match spawned {
            Ok(wr) => {
                debug!(room = %room, "WASM room component instantiated");
                self.wasm_rooms.insert(room.clone(), wr);
                true
            }
            Err(err) => {
                warn!(room = %room, ?err, "WASM room failed to start");
                ctx.rooms.remove_room(room.as_str());
                false
            }
        }
    }

    fn bind_peer(
        &mut self,
        ctx: &SimLoopCtx,
        peer_id: PeerId,
        player_id: i64,
        room: SmolStr,
        session: Option<SmolStr>,
    ) {
        if self.voice_enabled {
            let _ = ctx.bus.voice_cmds.tx.try_send(VoiceCommand::JoinRoom {
                peer_id: peer_id.clone(),
                room: room.clone(),
            });
        }
        self.peer_bindings.insert(
            peer_id.clone(),
            PeerBinding {
                player_id,
                room: room.clone(),
                session,
            },
        );
        self.player_to_peer.insert(player_id, peer_id.clone());
        self.room_peers.entry(room).or_default().push(peer_id);
    }

    /// Remove every index entry of a bound peer.
    fn unbind(&mut self, ctx: &SimLoopCtx, peer_id: &PeerId) -> Option<PeerBinding> {
        let binding = self.peer_bindings.remove(peer_id)?;
        self.player_to_peer.remove(&binding.player_id);
        self.rate_limits.remove(peer_id);
        if let Some(list) = self.room_peers.get_mut(&binding.room)
            && let Some(pos) = list.iter().position(|p| p == peer_id)
        {
            list.swap_remove(pos);
        }
        if self.voice_enabled {
            let _ = ctx.bus.voice_cmds.tx.try_send(VoiceCommand::LeaveRoom {
                peer_id: peer_id.clone(),
                room: binding.room.clone(),
            });
        }
        Some(binding)
    }

    /// Final departure of a player: free the seat and tell the room.
    fn release_player(&mut self, ctx: &SimLoopCtx, room: &SmolStr, player_id: i64, now_ms: u64) {
        ctx.rooms.leave_peer(room.as_str(), now_ms);
        if let Some(wr) = self.wasm_rooms.get_mut(room) {
            let _ = wr.call_on_leave(player_id as i32);
            wr.forget_player(player_id as i32);
        }
    }

    fn expire_held(&mut self, ctx: &SimLoopCtx, key: &str, now_ms: u64) {
        let Some(held) = self.held_seats.remove(key) else {
            return;
        };
        if let Some(session) = &held.session {
            ctx.rooms.drop_held_session(session);
        }
        self.release_player(ctx, &held.room, held.player_id, now_ms);
    }

    /// The network lost this peer; hold the seat if the room asks for it.
    fn disconnect(&mut self, ctx: &SimLoopCtx, peer_id: &PeerId, now_ms: u64) {
        let Some(binding) = self.unbind(ctx, peer_id) else {
            return;
        };
        if let Some(br) = self.builtin_rooms.get_mut(&binding.room) {
            ctx.rooms.leave_peer(binding.room.as_str(), now_ms);
            br.on_leave(peer_id);
            return;
        }
        let window = self.wasm_rooms.get_mut(&binding.room).and_then(|wr| {
            let _ = wr.call_on_drop(binding.player_id as i32);
            wr.take_reconnect_window(binding.player_id as i32)
        });
        let Some(secs) = window else {
            self.release_player(ctx, &binding.room, binding.player_id, now_ms);
            return;
        };
        let expires_ms = now_ms.saturating_add(u64::from(secs) * 1000);
        let key = binding.session.clone().unwrap_or_else(|| peer_id.clone());
        self.expire_held(ctx, &key, now_ms);
        if let Some(session) = &binding.session {
            ctx.rooms
                .hold_session(session.clone(), binding.room.as_str(), expires_ms);
        }
        self.held_seats.insert(
            key,
            HeldSeat {
                room: binding.room,
                player_id: binding.player_id,
                expires_ms,
                session: binding.session,
            },
        );
    }

    /// The server removes a peer: free the seat and disconnect the transport.
    fn evict(&mut self, ctx: &SimLoopCtx, peer_id: &PeerId, now_ms: u64) {
        let Some(binding) = self.unbind(ctx, peer_id) else {
            return;
        };
        if let Some(br) = self.builtin_rooms.get_mut(&binding.room) {
            br.on_leave(peer_id);
        }
        self.release_player(ctx, &binding.room, binding.player_id, now_ms);
        let _ = ctx.bus.kicks.tx.try_send(peer_id.clone());
    }

    /// A room may only remove its own players.
    fn kick_from_room(&mut self, ctx: &SimLoopCtx, room: &SmolStr, player_id: i64, now_ms: u64) {
        if let Some(peer_id) = self.player_to_peer.get(&player_id).cloned() {
            if self
                .peer_bindings
                .get(&peer_id)
                .is_some_and(|b| b.room == *room)
            {
                self.evict(ctx, &peer_id, now_ms);
                debug!(room = %room, pid = player_id, "Peer kicked by WASM room");
            }
            return;
        }
        let held = self
            .held_seats
            .iter()
            .find(|(_, h)| h.player_id == player_id && h.room == *room)
            .map(|(key, _)| key.clone());
        if let Some(key) = held {
            self.expire_held(ctx, &key, now_ms);
        }
    }

    fn destroy_room(&mut self, ctx: &SimLoopCtx, room: &SmolStr) {
        let peers = self.room_peers.remove(room).unwrap_or_default();
        for peer_id in peers {
            self.unbind(ctx, &peer_id);
            let _ = ctx.bus.kicks.tx.try_send(peer_id);
        }
        self.held_seats.retain(|_, held| {
            let keep = held.room != *room;
            if !keep && let Some(session) = &held.session {
                ctx.rooms.drop_held_session(session);
            }
            keep
        });
        self.trap_counts.remove(room);
        self.wasm_rooms.remove(room);
        self.builtin_rooms.remove(room);
        if self.voice_enabled {
            let _ = ctx
                .bus
                .voice_cmds
                .tx
                .try_send(VoiceCommand::DropRoom { room: room.clone() });
        }
        ctx.rooms.remove_room(room.as_str());
    }

    /// Reliably send the schema descriptor to a (re)joining peer.
    fn send_schema(&self, ctx: &SimLoopCtx, room: &SmolStr, peer_id: &PeerId) {
        let Some(desc) = self
            .wasm_rooms
            .get(room)
            .and_then(|wr| wr.schema_descriptor())
        else {
            return;
        };
        let mut frame = Vec::with_capacity(1 + desc.len());
        frame.push(0x04); // TAG_SCHEMA_DESCRIPTOR
        frame.extend_from_slice(desc);
        ctx.bus.send_delta(OutFrame {
            peer_id: peer_id.clone(),
            kind: FrameKind::Reliable,
            bytes: Bytes::from(frame),
        });
    }

    /// Reliably send the current synced state; later ticks only carry changes.
    fn send_snapshot(&self, ctx: &SimLoopCtx, room: &SmolStr, peer_id: &PeerId) {
        let Some(wr) = self.wasm_rooms.get(room) else {
            return;
        };
        for frame in wr.state_snapshot() {
            ctx.bus.send_delta(OutFrame {
                peer_id: peer_id.clone(),
                kind: FrameKind::Reliable,
                bytes: Bytes::from(frame),
            });
        }
    }

    fn handle_bind(
        &mut self,
        ctx: &SimLoopCtx,
        peer_id: PeerId,
        room: SmolStr,
        seat: SeatClaim,
        tick: u64,
        now_ms: u64,
    ) -> Option<i64> {
        if let Some(binding) = self.peer_bindings.get(&peer_id) {
            // A repeated request must not occupy a second seat.
            if binding.room == room {
                return Some(binding.player_id);
            }
            self.disconnect(ctx, &peer_id, now_ms);
        }
        if !self.ensure_room_spawned(ctx, &room, tick, now_ms) {
            if matches!(seat, SeatClaim::Reserved(_)) {
                ctx.rooms.release_reservation(room.as_str());
            }
            return None;
        }

        let session = seat.token().cloned();
        let key = session.clone().unwrap_or_else(|| peer_id.clone());
        if let Some(held) = self.held_seats.get(&key) {
            if now_ms > held.expires_ms {
                self.expire_held(ctx, &key, now_ms);
            } else if held.room == room
                && let Some(held) = self.held_seats.remove(&key)
            {
                if let Some(token) = &held.session {
                    ctx.rooms.drop_held_session(token);
                }
                let pid = held.player_id;
                self.bind_peer(ctx, peer_id.clone(), pid, room.clone(), held.session);
                self.send_schema(ctx, &room, &peer_id);
                if let Some(wr) = self.wasm_rooms.get_mut(&room) {
                    let _ = wr.call_on_reconnect(pid as i32);
                }
                self.send_snapshot(ctx, &room, &peer_id);
                return Some(pid);
            }
        }

        let joined = match seat {
            SeatClaim::Reserved(_) => ctx.rooms.join_reserved(room.as_str(), now_ms),
            SeatClaim::Open | SeatClaim::Resume(_) => ctx.rooms.join_peer(room.as_str(), now_ms),
        };
        if joined.is_err() {
            return None;
        }
        let pid = self.next_player_id;
        self.next_player_id += 1;
        self.bind_peer(ctx, peer_id.clone(), pid, room.clone(), session);
        if let Some(br) = self.builtin_rooms.get_mut(&room) {
            br.on_join(&ctx.bus, &ctx.rooms, &peer_id, tick);
        } else {
            self.send_schema(ctx, &room, &peer_id);
            if let Some(wr) = self.wasm_rooms.get_mut(&room) {
                let _ = wr.call_on_join(pid as i32);
            }
            self.send_snapshot(ctx, &room, &peer_id);
        }
        Some(pid)
    }

    fn handle_command(&mut self, ctx: &SimLoopCtx, cmd: SimCommand, tick: u64, now_ms: u64) {
        match cmd {
            SimCommand::BindPeer {
                peer_id,
                room,
                seat,
                reply,
            } => {
                let pid = self.handle_bind(ctx, peer_id, room, seat, tick, now_ms);
                let _ = reply.send(pid.unwrap_or(-1));
            }
            SimCommand::DropPeer { peer_id } => self.disconnect(ctx, &peer_id, now_ms),
            SimCommand::Event { .. } => {}
            SimCommand::PeerRtt {
                peer_id,
                rtt_ms,
                jitter_ms,
            } => {
                if let Some(binding) = self.peer_bindings.get(&peer_id)
                    && let Some(wr) = self.wasm_rooms.get_mut(&binding.room)
                {
                    wr.set_peer_rtt(binding.player_id as i32, rtt_ms, jitter_ms);
                }
            }
        }
    }

    fn drain_inputs(&mut self, ctx: &SimLoopCtx, now_ms: u64) {
        let bus = &ctx.bus;
        let mut flooding: SmallVec<[PeerId; 4]> = SmallVec::new();
        while let Ok(input) = bus.inputs.rx.try_recv() {
            let Some(peer_id) = self.player_to_peer.get(&input.player_id) else {
                continue;
            };
            match self.rate_limits.check(peer_id) {
                RateDecision::Allow => {
                    if let Some(binding) = self.peer_bindings.get(peer_id) {
                        if let Some(br) = self.builtin_rooms.get(&binding.room) {
                            if let Some(peers) = self.room_peers.get(&binding.room) {
                                br.on_input(bus, peer_id, peers, &input.payload);
                            }
                        } else if let Some(wr) = self.wasm_rooms.get_mut(&binding.room)
                            && let Err(err) =
                                wr.call_on_input(input.player_id as i32, &input.payload)
                        {
                            debug!(room = %binding.room, ?err, "WASM input error");
                        }
                    }
                }
                RateDecision::Drop => continue,
                RateDecision::Disconnect => {
                    if !flooding.contains(peer_id) {
                        flooding.push(peer_id.clone());
                    }
                }
            }
        }
        for peer_id in flooding {
            warn!(%peer_id, "disconnecting flooding peer");
            self.evict(ctx, &peer_id, now_ms);
        }
    }

    fn step_rooms(&mut self, ctx: &SimLoopCtx, tick: u64, dt: f32, now_ms: u64) {
        for br in self.builtin_rooms.values_mut() {
            br.on_tick(&ctx.bus, tick);
        }
        let mut kicked_all: SmallVec<[(SmolStr, i32); 4]> = SmallVec::new();
        let mut crashed: SmallVec<[SmolStr; 2]> = SmallVec::new();
        for (room_id, wr) in &mut self.wasm_rooms {
            if let Err(err) = wr.call_on_tick(tick as i32, dt) {
                let traps = self.trap_counts.entry(room_id.clone()).or_default();
                *traps += 1;
                warn!(room = %room_id, ?err, traps = *traps, "WASM tick error");
                // Output of a failed tick is incomplete; discard it.
                drop(wr.take_outbound());
                if *traps >= MAX_CONSECUTIVE_TRAPS {
                    crashed.push(room_id.clone());
                }
                continue;
            }
            self.trap_counts.remove(room_id);
            let deltas = wr.take_outbound();
            dispatch_wasm_deltas(
                &ctx.bus,
                deltas,
                room_id,
                self.room_peers.get(room_id),
                &self.player_to_peer,
                &self.peer_bindings,
            );
            for kicked_pid in wr.take_kicked() {
                kicked_all.push((room_id.clone(), kicked_pid));
            }
            if let Some(winner) = wr.take_winner() {
                debug!(room = %room_id, winner, "Match finished by WASM room");
            }
            if let Some(locked) = wr.take_lock_change() {
                ctx.rooms.set_locked(room_id.as_str(), locked);
            }
            if let Some(max_clients) = wr.take_max_clients_change() {
                ctx.rooms.set_max_clients(room_id.as_str(), max_clients);
            }
            if self.voice_enabled {
                emit_wasm_voice_commands(
                    wr,
                    room_id,
                    &ctx.bus,
                    &self.player_to_peer,
                    &self.peer_bindings,
                );
            }
        }
        for (room_id, kicked_pid) in kicked_all {
            self.kick_from_room(ctx, &room_id, i64::from(kicked_pid), now_ms);
        }
        for room_id in crashed {
            warn!(room = %room_id, "destroying repeatedly trapping room");
            self.destroy_room(ctx, &room_id);
        }
    }

    fn gc_periodic(&mut self, ctx: &SimLoopCtx, now_ms: u64, lifecycle: &LifecycleConfig) {
        if !self.held_seats.is_empty() {
            let expired: SmallVec<[SmolStr; 16]> = self
                .held_seats
                .iter()
                .filter(|(_, held)| now_ms > held.expires_ms)
                .map(|(key, _)| key.clone())
                .collect();
            for key in expired {
                self.expire_held(ctx, &key, now_ms);
            }
        }
        self.rate_limits.retain_recent();
        let _ = ctx.rooms.reap_expired_seats(now_ms);
        for room_id in ctx.rooms.reap_idle(now_ms, lifecycle) {
            self.room_peers.remove(&room_id);
            self.builtin_rooms.remove(&room_id);
            self.trap_counts.remove(&room_id);
            if self.voice_enabled {
                let _ = ctx.bus.voice_cmds.tx.try_send(VoiceCommand::DropRoom {
                    room: room_id.clone(),
                });
            }
            if let Some(mut wr) = self.wasm_rooms.remove(&room_id) {
                let _ = wr.call_on_dispose();
            }
            debug!(room = %room_id, "Idle room & WASM pooling slot reaped");
        }
    }
}

/// The peer of `player_id`, provided that player is in `room`.
fn room_member<'a>(
    room: &SmolStr,
    player_id: i32,
    player_to_peer: &'a FxHashMap<i64, PeerId>,
    bindings: &Bindings,
) -> Option<&'a PeerId> {
    let peer_id = player_to_peer.get(&i64::from(player_id))?;
    (bindings.get(peer_id)?.room == *room).then_some(peer_id)
}

#[inline]
fn dispatch_wasm_deltas(
    bus: &Bus,
    deltas: Vec<engine_wasm::OutboundDelta>,
    room: &SmolStr,
    peers: Option<&RoomPeers>,
    player_to_peer: &FxHashMap<i64, PeerId>,
    bindings: &Bindings,
) {
    if deltas.is_empty() {
        return;
    }
    let Some(peers) = peers else {
        return;
    };
    if peers.is_empty() {
        return;
    }
    for delta in deltas {
        let kind = if delta.reliable {
            FrameKind::Reliable
        } else {
            FrameKind::Unreliable
        };
        let shared = Bytes::from(delta.data);
        if let Some(target_pid) = delta.target_player {
            if let Some(peer_id) = room_member(room, target_pid, player_to_peer, bindings) {
                bus.send_delta(OutFrame {
                    peer_id: peer_id.clone(),
                    kind,
                    bytes: shared,
                });
            }
        } else {
            for peer_id in peers {
                bus.send_delta(OutFrame {
                    peer_id: peer_id.clone(),
                    kind,
                    bytes: shared.clone(),
                });
            }
        }
    }
}

#[inline]
fn emit_wasm_voice_commands(
    wr: &mut WasmRoom,
    room: &SmolStr,
    bus: &Bus,
    player_to_peer: &FxHashMap<i64, PeerId>,
    bindings: &Bindings,
) {
    let member = |pid: i32| room_member(room, pid, player_to_peer, bindings).cloned();
    for (pid, pos) in wr.take_voice_positions() {
        if let Some(peer_id) = member(pid) {
            let _ = bus
                .voice_cmds
                .tx
                .try_send(VoiceCommand::SetPosition { peer_id, pos });
        }
    }
    for (pid, muted) in wr.take_voice_mutes() {
        if let Some(peer_id) = member(pid) {
            let _ = bus
                .voice_cmds
                .tx
                .try_send(VoiceCommand::SetGlobalMute { peer_id, muted });
        }
    }
    for (pid, deafened) in wr.take_voice_deafens() {
        if let Some(peer_id) = member(pid) {
            let _ = bus
                .voice_cmds
                .tx
                .try_send(VoiceCommand::SetDeafened { peer_id, deafened });
        }
    }
    for (listener_pid, speaker_pid, muted) in wr.take_voice_peer_mutes() {
        if let (Some(listener), Some(speaker)) = (member(listener_pid), member(speaker_pid)) {
            let _ = bus.voice_cmds.tx.try_send(VoiceCommand::SetPeerMute {
                listener,
                speaker,
                muted,
            });
        }
    }
}

pub fn run_sim_loop(ctx: SimLoopCtx, shutdown: Arc<AtomicBool>) {
    let cfg = ctx.config.load();
    let mut clock = FixedClock::new(cfg.tick_rate);
    let mut state = SimState::new(
        &ctx,
        cfg.max_messages_per_second,
        cfg.watchdog.epoch_deadline_ticks,
        cfg.max_clients,
        cfg.features.voice,
    );

    info!(tick_rate = cfg.tick_rate, "Simulation loop started");

    while !shutdown.load(Ordering::Relaxed) && !ctx.bus.is_draining() {
        let tick_start = quanta::Instant::now();
        let step = clock.advance();
        let now_ms = mono_ns() / 1_000_000;

        while let Ok(cmd) = ctx.bus.commands.rx.try_recv() {
            state.handle_command(&ctx, cmd, step.tick, now_ms);
        }

        state.drain_inputs(&ctx, now_ms);
        state.step_rooms(&ctx, step.tick, step.dt, now_ms);

        while let Ok(req) = ctx.bus.fetches.rx.try_recv() {
            let snap = state.wasm_rooms.get(&req.room).map(|wr| RoomSnapshot {
                room: req.room.clone(),
                backend: "wasm".into(),
                seq: step.tick as i64,
                bytes: wr.snapshot_memory(),
            });
            let _ = req.reply.send(snap);
        }

        if step.tick % 128 == 0 {
            state.gc_periodic(&ctx, now_ms, &cfg.lifecycle);
        }

        ctx.telemetry.record_us(tick_start.elapsed().as_micros() as u64);
        clock.pace();
    }

    for (_, mut wr) in state.wasm_rooms {
        let _ = wr.call_on_dispose();
    }
    info!("Simulation loop exited cleanly");
}

pub fn spawn_watchdog(
    supervisor: &ThreadSupervisor,
    wasm: Arc<WasmRuntime>,
    period: std::time::Duration,
) {
    supervisor.spawn("cyg-watchdog", move |shutdown| {
        while !shutdown.load(Ordering::Relaxed) {
            std::thread::sleep(period);
            wasm.tick_epoch();
        }
    });
    supervisor.mark_thread("cyg-watchdog", ThreadState::Running);
}
