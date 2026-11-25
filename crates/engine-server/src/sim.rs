//! Pinned fixed-timestep simulation loop bridging `engine-bus`, `engine-core`, `engine-wasm`, and `engine-manager`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytes::Bytes;
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, OutFrame, PeerId, RoomSnapshot, SimCommand, VoiceCommand};
use engine_config::{LifecycleConfig, SharedConfig};
use engine_core::{FixedClock, MessageRateLimits, RateDecision};
use engine_manager::{RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry};
use engine_wasm::{WasmPreInstance, WasmRoom, WasmRuntime};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use smol_str::SmolStr;
use tracing::{debug, info, warn};

use crate::rooms::BuiltinRoom;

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
}

struct SimState {
    wasm_rooms: FxHashMap<SmolStr, WasmRoom>,
    builtin_rooms: FxHashMap<SmolStr, BuiltinRoom>,
    peer_bindings: FxHashMap<PeerId, PeerBinding>,
    player_to_peer: FxHashMap<i64, PeerId>,
    room_peers: FxHashMap<SmolStr, SmallVec<[PeerId; 16]>>,
    held_seats: FxHashMap<PeerId, (SmolStr, i64, u64)>,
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
            next_player_id: 1,
            rate_limits: MessageRateLimits::new(max_msgs_per_sec, 10),
            epoch_deadline,
            default_max_clients: max_clients,
            default_pre,
            voice_enabled,
        }
    }

    fn ensure_room_spawned(&mut self, ctx: &SimLoopCtx, room: &SmolStr, tick: u64, now_ms: u64) {
        if !ctx.rooms.contains(room.as_str()) {
            let _ = ctx.rooms.create_room(
                room.clone(),
                "default",
                self.default_max_clients,
                false,
                now_ms,
            );
        }
        if self.builtin_rooms.contains_key(room) || self.wasm_rooms.contains_key(room) {
            return;
        }
        if let Some(br) = BuiltinRoom::from_name(room.as_str()) {
            self.builtin_rooms.insert(room.clone(), br);
        } else if let Some(ref pre) = self.default_pre
            && let Ok(mut wr) = WasmRoom::instantiate_pre(
                &ctx.wasm,
                pre,
                room.as_str(),
                tick.max(1),
                self.epoch_deadline,
            )
        {
            let _ = wr.call_on_create();
            debug!(room = %room, "WASM room component instantiated");
            self.wasm_rooms.insert(room.clone(), wr);
        }
    }

    fn bind_peer(&mut self, peer_id: PeerId, player_id: i64, room: SmolStr) {
        self.peer_bindings.insert(
            peer_id.clone(),
            PeerBinding {
                player_id,
                room: room.clone(),
            },
        );
        self.player_to_peer.insert(player_id, peer_id.clone());
        self.room_peers.entry(room).or_default().push(peer_id);
    }

    #[inline]
    fn remove_room_peer(&mut self, room: &SmolStr, peer_id: &PeerId) {
        if let Some(list) = self.room_peers.get_mut(room)
            && let Some(pos) = list.iter().position(|p| p == peer_id)
        {
            list.swap_remove(pos);
        }
    }

    fn handle_command(&mut self, ctx: &SimLoopCtx, cmd: SimCommand, tick: u64, now_ms: u64) {
        match cmd {
            SimCommand::BindPeer {
                peer_id,
                room,
                reply,
            } => {
                self.ensure_room_spawned(ctx, &room, tick, now_ms);
                if let Some((held_room, held_pid, expires_ms)) = self.held_seats.remove(&peer_id)
                    && held_room == room
                    && now_ms <= expires_ms
                {
                    self.bind_peer(peer_id, held_pid, room.clone());
                    if let Some(wr) = self.wasm_rooms.get_mut(&room) {
                        let _ = wr.call_on_reconnect(held_pid as i32);
                    }
                    let _ = reply.send(held_pid);
                } else if ctx.rooms.join_peer(room.as_str(), now_ms).is_ok() {
                    let pid = self.next_player_id;
                    self.next_player_id += 1;
                    self.bind_peer(peer_id.clone(), pid, room.clone());
                    if self.voice_enabled {
                        let _ = ctx.bus.voice_cmds.tx.try_send(VoiceCommand::JoinRoom {
                            peer_id: peer_id.clone(),
                            room: room.clone(),
                        });
                    }
                    if let Some(br) = self.builtin_rooms.get_mut(&room) {
                        br.on_join(&ctx.bus, &ctx.rooms, &peer_id, tick);
                    } else if let Some(wr) = self.wasm_rooms.get_mut(&room) {
                        if let Some(desc) = wr.schema_descriptor() {
                            let mut frame = Vec::with_capacity(1 + desc.len());
                            frame.push(0x04); // TAG_SCHEMA_DESCRIPTOR
                            frame.extend_from_slice(desc);
                            let _ = ctx.bus.deltas.tx.try_send(OutFrame {
                                peer_id,
                                kind: FrameKind::Reliable,
                                bytes: Bytes::from(frame),
                            });
                        }
                        let _ = wr.call_on_join(pid as i32);
                    }
                    let _ = reply.send(pid);
                } else {
                    let _ = reply.send(-1);
                }
            }
            SimCommand::DropPeer { peer_id } => {
                let Some(binding) = self.peer_bindings.remove(&peer_id) else {
                    return;
                };
                self.player_to_peer.remove(&binding.player_id);
                self.remove_room_peer(&binding.room, &peer_id);
                if self.voice_enabled {
                    let _ = ctx.bus.voice_cmds.tx.try_send(VoiceCommand::LeaveRoom {
                        peer_id: peer_id.clone(),
                        room: binding.room.clone(),
                    });
                }
                if let Some(br) = self.builtin_rooms.get_mut(&binding.room) {
                    ctx.rooms.leave_peer(binding.room.as_str(), now_ms);
                    br.on_leave(&peer_id);
                } else if let Some(wr) = self.wasm_rooms.get_mut(&binding.room) {
                    let _ = wr.call_on_drop(binding.player_id as i32);
                    if let Some(secs) = wr.take_reconnect_window(binding.player_id as i32) {
                        let expires_ms = now_ms.saturating_add((secs as u64) * 1000);
                        self.held_seats
                            .insert(peer_id, (binding.room, binding.player_id, expires_ms));
                    } else {
                        ctx.rooms.leave_peer(binding.room.as_str(), now_ms);
                        let _ = wr.call_on_leave(binding.player_id as i32);
                    }
                } else {
                    ctx.rooms.leave_peer(binding.room.as_str(), now_ms);
                }
            }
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

    fn drain_inputs(&mut self, bus: &Bus) {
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
                        } else if let Some(wr) = self.wasm_rooms.get_mut(&binding.room) {
                            let _ = wr.call_on_input(input.player_id as i32, &input.payload);
                        }
                    }
                }
                RateDecision::Drop => continue,
                RateDecision::Disconnect => {
                    let _ = bus.commands.tx.try_send(SimCommand::DropPeer {
                        peer_id: peer_id.clone(),
                    });
                }
            }
        }
    }

    fn step_rooms(&mut self, ctx: &SimLoopCtx, tick: u64, dt: f32, now_ms: u64) {
        for br in self.builtin_rooms.values_mut() {
            br.on_tick(&ctx.bus, tick);
        }
        let mut kicked_all: SmallVec<[(SmolStr, i32); 4]> = SmallVec::new();
        for (room_id, wr) in &mut self.wasm_rooms {
            if let Err(err) = wr.call_on_tick(tick as i32, dt) {
                warn!(room = %room_id, ?err, "WASM tick error");
                continue;
            }
            let deltas = wr.take_outbound();
            dispatch_wasm_deltas(
                &ctx.bus,
                deltas,
                self.room_peers.get(room_id),
                &self.player_to_peer,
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
                emit_wasm_voice_commands(wr, &ctx.bus, &self.player_to_peer);
            }
        }
        for (room_id, kicked_pid) in kicked_all {
            if let Some(peer_id) = self.player_to_peer.remove(&(kicked_pid as i64)) {
                self.peer_bindings.remove(&peer_id);
                self.remove_room_peer(&room_id, &peer_id);
                if self.voice_enabled {
                    let _ = ctx.bus.voice_cmds.tx.try_send(VoiceCommand::LeaveRoom {
                        peer_id: peer_id.clone(),
                        room: room_id.clone(),
                    });
                }
                if let Some(wr) = self.wasm_rooms.get_mut(&room_id) {
                    let _ = wr.call_on_leave(kicked_pid);
                }
                ctx.rooms.leave_peer(room_id.as_str(), now_ms);
                debug!(room = %room_id, pid = kicked_pid, "Peer kicked by WASM room");
            }
        }
    }

    fn gc_periodic(&mut self, ctx: &SimLoopCtx, now_ms: u64, lifecycle: &LifecycleConfig) {
        if !self.held_seats.is_empty() {
            let expired: SmallVec<[PeerId; 16]> = self
                .held_seats
                .iter()
                .filter_map(|(pid, (_, _, exp))| (now_ms > *exp).then(|| pid.clone()))
                .collect();
            for peer_id in expired {
                if let Some((room_id, pid, _)) = self.held_seats.remove(&peer_id) {
                    ctx.rooms.leave_peer(room_id.as_str(), now_ms);
                    if let Some(wr) = self.wasm_rooms.get_mut(&room_id) {
                        let _ = wr.call_on_leave(pid as i32);
                    }
                }
            }
        }
        let _ = ctx.rooms.reap_expired_seats(now_ms);
        for room_id in ctx.rooms.reap_idle(now_ms, lifecycle) {
            self.room_peers.remove(&room_id);
            self.builtin_rooms.remove(&room_id);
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

#[inline]
fn dispatch_wasm_deltas(
    bus: &Bus,
    deltas: Vec<engine_wasm::OutboundDelta>,
    peers: Option<&SmallVec<[PeerId; 16]>>,
    player_to_peer: &FxHashMap<i64, PeerId>,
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
            if let Some(peer_id) = player_to_peer.get(&(target_pid as i64)) {
                let _ = bus.deltas.tx.try_send(OutFrame {
                    peer_id: peer_id.clone(),
                    kind,
                    bytes: shared,
                });
            }
        } else {
            for peer_id in peers {
                let _ = bus.deltas.tx.try_send(OutFrame {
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
    bus: &Bus,
    player_to_peer: &FxHashMap<i64, PeerId>,
) {
    for (pid, pos) in wr.take_voice_positions() {
        if let Some(peer_id) = player_to_peer.get(&(pid as i64)) {
            let _ = bus.voice_cmds.tx.try_send(VoiceCommand::SetPosition {
                peer_id: peer_id.clone(),
                pos,
            });
        }
    }
    for (pid, muted) in wr.take_voice_mutes() {
        if let Some(peer_id) = player_to_peer.get(&(pid as i64)) {
            let _ = bus.voice_cmds.tx.try_send(VoiceCommand::SetGlobalMute {
                peer_id: peer_id.clone(),
                muted,
            });
        }
    }
    for (pid, deafened) in wr.take_voice_deafens() {
        if let Some(peer_id) = player_to_peer.get(&(pid as i64)) {
            let _ = bus.voice_cmds.tx.try_send(VoiceCommand::SetDeafened {
                peer_id: peer_id.clone(),
                deafened,
            });
        }
    }
    for (listener_pid, speaker_pid, muted) in wr.take_voice_peer_mutes() {
        if let (Some(listener), Some(speaker)) = (
            player_to_peer.get(&(listener_pid as i64)),
            player_to_peer.get(&(speaker_pid as i64)),
        ) {
            let _ = bus.voice_cmds.tx.try_send(VoiceCommand::SetPeerMute {
                listener: listener.clone(),
                speaker: speaker.clone(),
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

        state.drain_inputs(&ctx.bus);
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
