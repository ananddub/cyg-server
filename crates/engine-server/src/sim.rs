//! Pinned fixed-timestep simulation loop bridging `engine-bus`, `engine-core`, `engine-wasm`, and `engine-manager`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytes::Bytes;
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, OutFrame, PeerId, RoomSnapshot, SimCommand};
use engine_config::SharedConfig;
use engine_core::{FixedClock, MessageRateLimits, RateDecision};
use engine_manager::{RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry};
use engine_wasm::{WasmRoom, WasmRuntime};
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

#[inline]
fn remove_room_peer(room_peers: &mut FxHashMap<SmolStr, Vec<PeerId>>, room: &SmolStr, peer_id: &PeerId) {
    if let Some(list) = room_peers.get_mut(room)
        && let Some(pos) = list.iter().position(|p| p == peer_id)
    {
        list.swap_remove(pos);
    }
}

#[inline]
fn dispatch_wasm_deltas(
    bus: &Bus,
    deltas: Vec<engine_wasm::OutboundDelta>,
    peers: Option<&Vec<PeerId>>,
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

pub fn run_sim_loop(ctx: SimLoopCtx, shutdown: Arc<AtomicBool>) {
    let cfg = ctx.config.load();
    let mut clock = FixedClock::new(cfg.tick_rate);
    let mut rate_limits = MessageRateLimits::new(cfg.max_messages_per_second, 10);

    let mut wasm_rooms: FxHashMap<SmolStr, WasmRoom> = FxHashMap::default();
    let mut builtin_rooms: FxHashMap<SmolStr, BuiltinRoom> = FxHashMap::default();
    let mut peer_bindings: FxHashMap<PeerId, PeerBinding> = FxHashMap::default();
    let mut player_to_peer: FxHashMap<i64, PeerId> = FxHashMap::default();
    let mut room_peers: FxHashMap<SmolStr, Vec<PeerId>> = FxHashMap::default();
    let mut held_seats: FxHashMap<PeerId, (SmolStr, i64, u64)> = FxHashMap::default();
    let mut next_player_id: i64 = 1;

    let epoch_deadline = cfg.watchdog.epoch_deadline_ticks;
    let default_max_clients = cfg.max_clients;
    let default_pre = ctx
        .default_module_key
        .as_deref()
        .and_then(|key| ctx.wasm.get_pre_instance(key));

    info!(tick_rate = cfg.tick_rate, "Simulation loop started");

    while !shutdown.load(Ordering::Relaxed) && !ctx.bus.is_draining() {
        let tick_start = quanta::Instant::now();
        let step = clock.advance();
        let now_ms = mono_ns() / 1_000_000;

        // 1. Drain control commands (BindPeer / DropPeer / Event)
        while let Ok(cmd) = ctx.bus.commands.rx.try_recv() {
            match cmd {
                SimCommand::BindPeer {
                    peer_id,
                    room,
                    reply,
                } => {
                    if !ctx.rooms.contains(room.as_str()) {
                        let _ = ctx.rooms.create_room(
                            room.clone(),
                            "default",
                            default_max_clients,
                            false,
                            now_ms,
                        );
                    }
                    if !builtin_rooms.contains_key(&room) && !wasm_rooms.contains_key(&room) {
                        if let Some(br) = BuiltinRoom::from_name(room.as_str()) {
                            builtin_rooms.insert(room.clone(), br);
                        } else if let Some(ref pre) = default_pre {
                            if let Ok(mut wr) = WasmRoom::instantiate_pre(
                                &ctx.wasm,
                                pre,
                                room.as_str(),
                                step.tick.max(1),
                                epoch_deadline,
                            ) {
                                let _ = wr.call_on_create();
                                debug!(room = %room, "WASM room component instantiated");
                                wasm_rooms.insert(room.clone(), wr);
                            }
                        }
                    }

                    if let Some((held_room, held_pid, expires_ms)) = held_seats.remove(&peer_id)
                        && held_room == room
                        && now_ms <= expires_ms
                    {
                        peer_bindings.insert(
                            peer_id.clone(),
                            PeerBinding {
                                player_id: held_pid,
                                room: room.clone(),
                            },
                        );
                        player_to_peer.insert(held_pid, peer_id.clone());
                        room_peers.entry(room.clone()).or_default().push(peer_id.clone());
                        if let Some(wr) = wasm_rooms.get_mut(&room) {
                            let _ = wr.call_on_reconnect(held_pid as i32);
                        }
                        let _ = reply.send(held_pid);
                    } else if ctx.rooms.join_peer(room.as_str(), now_ms).is_ok() {
                        let pid = next_player_id;
                        next_player_id += 1;
                        peer_bindings.insert(
                            peer_id.clone(),
                            PeerBinding {
                                player_id: pid,
                                room: room.clone(),
                            },
                        );
                        player_to_peer.insert(pid, peer_id.clone());
                        room_peers.entry(room.clone()).or_default().push(peer_id.clone());
                        if let Some(br) = builtin_rooms.get_mut(&room) {
                            br.on_join(&ctx.bus, &ctx.rooms, &peer_id, step.tick);
                        } else if let Some(wr) = wasm_rooms.get_mut(&room) {
                            if let Some(desc) = wr.schema_descriptor() {
                                let mut frame = Vec::with_capacity(1 + desc.len());
                                frame.push(0x04); // TAG_SCHEMA_DESCRIPTOR
                                frame.extend_from_slice(desc);
                                let _ = ctx.bus.deltas.tx.try_send(OutFrame {
                                    peer_id: peer_id.clone(),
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
                    if let Some(binding) = peer_bindings.remove(&peer_id) {
                        player_to_peer.remove(&binding.player_id);
                        remove_room_peer(&mut room_peers, &binding.room, &peer_id);
                        if let Some(br) = builtin_rooms.get_mut(&binding.room) {
                            ctx.rooms.leave_peer(binding.room.as_str(), now_ms);
                            br.on_leave(&peer_id);
                        } else if let Some(wr) = wasm_rooms.get_mut(&binding.room) {
                            let _ = wr.call_on_drop(binding.player_id as i32);
                            if let Some(secs) = wr.take_reconnect_window(binding.player_id as i32) {
                                let expires_ms = now_ms.saturating_add((secs as u64) * 1000);
                                held_seats.insert(
                                    peer_id,
                                    (binding.room, binding.player_id, expires_ms),
                                );
                            } else {
                                ctx.rooms.leave_peer(binding.room.as_str(), now_ms);
                                let _ = wr.call_on_leave(binding.player_id as i32);
                            }
                        } else {
                            ctx.rooms.leave_peer(binding.room.as_str(), now_ms);
                        }
                    }
                }
                SimCommand::Event { .. } => {}
                SimCommand::PeerRtt {
                    peer_id,
                    rtt_ms,
                    jitter_ms,
                } => {
                    if let Some(binding) = peer_bindings.get(&peer_id)
                        && let Some(wr) = wasm_rooms.get_mut(&binding.room)
                    {
                        wr.set_peer_rtt(binding.player_id as i32, rtt_ms, jitter_ms);
                    }
                }
            }
        }

        // 2. Drain player inputs (rate-limited via governor)
        while let Ok(input) = ctx.bus.inputs.rx.try_recv() {
            let Some(peer_id) = player_to_peer.get(&input.player_id) else {
                continue;
            };
            match rate_limits.check(peer_id) {
                RateDecision::Allow => {
                    if let Some(binding) = peer_bindings.get(peer_id) {
                        if let Some(br) = builtin_rooms.get(&binding.room) {
                            if let Some(peers) = room_peers.get(&binding.room) {
                                br.on_input(&ctx.bus, peer_id, peers, &input.payload);
                            }
                        } else if let Some(wr) = wasm_rooms.get_mut(&binding.room) {
                            let _ = wr.call_on_input(input.player_id as i32, &input.payload);
                        }
                    }
                }
                RateDecision::Drop => continue,
                RateDecision::Disconnect => {
                    let _ = ctx.bus.commands.tx.try_send(SimCommand::DropPeer {
                        peer_id: peer_id.clone(),
                    });
                }
            }
        }

        // 3. Step all active built-in & WASM rooms & fan out outbound deltas
        for br in builtin_rooms.values_mut() {
            br.on_tick(&ctx.bus, step.tick);
        }
        for (room_id, wr) in &mut wasm_rooms {
            if let Err(err) = wr.call_on_tick(step.tick as i32, step.dt) {
                warn!(room = %room_id, ?err, "WASM tick error");
                continue;
            }
            let deltas = wr.take_outbound();
            dispatch_wasm_deltas(&ctx.bus, deltas, room_peers.get(room_id), &player_to_peer);
            for kicked_pid in wr.take_kicked() {
                if let Some(peer_id) = player_to_peer.remove(&(kicked_pid as i64)) {
                    peer_bindings.remove(&peer_id);
                    remove_room_peer(&mut room_peers, room_id, &peer_id);
                    let _ = wr.call_on_leave(kicked_pid);
                    ctx.rooms.leave_peer(room_id.as_str(), now_ms);
                    debug!(room = %room_id, pid = kicked_pid, "Peer kicked by WASM room");
                }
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
        }

        // 4. Serve one-shot snapshot fetches
        while let Ok(req) = ctx.bus.fetches.rx.try_recv() {
            let snap = wasm_rooms.get(&req.room).map(|wr| RoomSnapshot {
                room: req.room.clone(),
                backend: "wasm".into(),
                seq: step.tick as i64,
                bytes: wr.snapshot_memory(),
            });
            let _ = req.reply.send(snap);
        }

        // 5. Periodic idle room & expired seat GC (~1s)
        if step.tick % 128 == 0 {
            if !held_seats.is_empty() {
                let expired: SmallVec<[PeerId; 16]> = held_seats
                    .iter()
                    .filter_map(|(pid, (_, _, exp))| (now_ms > *exp).then(|| pid.clone()))
                    .collect();
                for peer_id in expired {
                    if let Some((room_id, pid, _)) = held_seats.remove(&peer_id) {
                        ctx.rooms.leave_peer(room_id.as_str(), now_ms);
                        if let Some(wr) = wasm_rooms.get_mut(&room_id) {
                            let _ = wr.call_on_leave(pid as i32);
                        }
                    }
                }
            }
            let _ = ctx.rooms.reap_expired_seats(now_ms);
            for room_id in ctx.rooms.reap_idle(now_ms, &cfg.lifecycle) {
                room_peers.remove(&room_id);
                builtin_rooms.remove(&room_id);
                if let Some(mut wr) = wasm_rooms.remove(&room_id) {
                    let _ = wr.call_on_dispose();
                }
                debug!(room = %room_id, "Idle room & WASM pooling slot reaped");
            }
        }

        let elapsed_us = tick_start.elapsed().as_micros() as u64;
        ctx.telemetry.record_us(elapsed_us);

        clock.pace();
    }

    for (_, mut wr) in wasm_rooms {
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
