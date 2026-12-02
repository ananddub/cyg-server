//! Pinned fixed-timestep simulation loop bridging `engine-bus`, `engine-core`, `engine-wasm`, and `engine-manager`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use parking_lot::Mutex;
use std::sync::Arc;

use bytes::{BufMut, Bytes};
use engine_bus::clock::mono_ns;
use engine_bus::{
    AuthRejection, BackendIn, BackendLink, BackendOut, BindResult, Bus, FrameKind, InputMsg,
    OutFrame, PeerId, RoomSnapshot, SeatClaim, SimCommand, VoiceCommand, WebhookReply,
    WebhookRequest,
};
use engine_config::{LifecycleConfig, SharedConfig};
use engine_core::{FixedClock, MessageRateLimits, RateDecision};
use engine_manager::{
    RoomEvent, RoomListingMeta, RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry,
};
use engine_wasm::{WasmPreInstance, WasmRoom, WasmRuntime};
use engine_webrtc_protocol::secure::UdpSecret;
use engine_webrtc_protocol::decode_commands;
use engine_webrtc_protocol::state::tag;
use rustc_hash::FxHashMap;
use smallvec::{SmallVec, smallvec};
use smol_str::SmolStr;
use tracing::{debug, info, warn};

use crate::commands::CommandQueue;
use crate::matchmake::{RoomListing, public_event};
use crate::rooms::{self, BuiltinRoom};

use engine_constants::server::MAX_CONSECUTIVE_TRAPS;

pub struct SimLoopCtx {
    pub config: SharedConfig,
    pub bus: Arc<Bus>,
    pub rooms: Arc<RoomRegistry>,
    pub wasm: Arc<WasmRuntime>,
    pub telemetry: Arc<TickTelemetry>,
    pub default_module_key: Option<String>,
    /// For the credentials of seats the simulation hands out itself.
    pub udp_secret: Option<UdpSecret>,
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

type Bindings = HashMap<PeerId, PeerBinding>;
type RoomPeers = SmallVec<[PeerId; 16]>;

struct SimState {
    wasm_rooms: HashMap<SmolStr, WasmRoom>,
    builtin_rooms: HashMap<SmolStr, BuiltinRoom>,
    peer_bindings: Bindings,
    player_to_peer: FxHashMap<i64, PeerId>,
    room_peers: HashMap<SmolStr, RoomPeers>,
    /// Keyed by seat token, or by peer id for peers that joined without one.
    held_seats: HashMap<SmolStr, HeldSeat>,
    trap_counts: HashMap<SmolStr, u32>,
    /// Instance number and type of each running WASM room, for webhooks & backend WS.
    room_instances: HashMap<SmolStr, (u64, SmolStr)>,
    next_instance: u64,
    /// Multi-tick broadcast fan-out state for inbound backend WS events.
    pending_broadcast: VecDeque<(BackendIn, Vec<SmolStr>, usize)>,
    /// Registry events forwarded to `lobby` rooms.
    room_events: std::sync::mpsc::Receiver<RoomEvent>,
    listed_rooms: Mutex<HashSet<String>>,
    next_player_id: i64,
    rate_limits: MessageRateLimits,
    /// Each seated player's numbered commands.
    commands: FxHashMap<i64, CommandQueue>,
    /// Command frames read per player and second.
    command_frames_per_sec: u32,
    epoch_deadline: u64,
    default_max_clients: u32,
    default_pre: Option<WasmPreInstance>,
    voice_enabled: bool,
    /// Reused every tick so the outbound queue keeps its capacity.
    delta_scratch: Vec<engine_wasm::OutboundDelta>,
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
        let (events_tx, room_events) = std::sync::mpsc::channel();
        ctx.rooms.on_event(Arc::new(move |event| {
            let _ = events_tx.send(event);
        }));
        Self {
            room_instances: HashMap::default(),
            next_instance: 0,
            pending_broadcast: VecDeque::new(),
            room_events,
            listed_rooms: Mutex::default(),
            wasm_rooms: HashMap::default(),
            builtin_rooms: HashMap::default(),
            peer_bindings: HashMap::default(),
            player_to_peer: FxHashMap::default(),
            room_peers: HashMap::default(),
            held_seats: HashMap::default(),
            trap_counts: HashMap::default(),
            next_player_id: 1,
            rate_limits: MessageRateLimits::new(max_msgs_per_sec, 10),
            commands: FxHashMap::default(),
            // One a tick, with room for bursts and repeats.
            command_frames_per_sec: ctx.config.load().tick_rate * 2 + 60,
            epoch_deadline,
            default_max_clients: max_clients,
            default_pre,
            voice_enabled,
            delta_scratch: Vec::new(),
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
        let Some(meta) = ctx.rooms.get(room.as_str()) else {
            return false;
        };
        if self.builtin_rooms.contains_key(room) || self.wasm_rooms.contains_key(room) {
            return true;
        }
        let config = ctx.config.load();
        if let Some(br) = BuiltinRoom::create(meta.kind(), config.rooms.get(meta.kind())) {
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
        .and_then(|mut wr| {
            wr.set_room_info(meta.kind(), meta.options.as_deref());
            // (the room clock is the server's from its first line: `on_create` may stamp timers with it)
            wr.set_server_time(tick as i32, now_ms);
            wr.call_on_create().map(|()| wr)
        });
        match spawned {
            Ok(mut wr) => {
                debug!(room = %room, "WASM room component instantiated");
                apply_room_settings(&ctx.rooms, room, &mut wr);
                self.next_instance += 1;
                let kind: SmolStr = meta.kind().into();
                self.room_instances
                    .insert(room.clone(), (self.next_instance, kind.clone()));
                self.wasm_rooms.insert(room.clone(), wr);
                let _ = ctx.bus.backend_out.tx.try_send(BackendOut {
                    room: room.clone(),
                    room_type: kind,
                    room_instance: self.next_instance,
                    event: "room.created".into(),
                    data: crate::EMPTY_JSON.to_vec(),
                });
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
        // A new connection numbers its commands afresh as far as we know.
        self.commands.insert(player_id, CommandQueue::new());
        self.room_peers.entry(room).or_default().push(peer_id);
    }

    /// Remove every index entry of a bound peer.
    fn unbind(&mut self, ctx: &SimLoopCtx, peer_id: &PeerId) -> Option<PeerBinding> {
        let binding = self.peer_bindings.remove(peer_id)?;
        self.player_to_peer.remove(&binding.player_id);
        self.commands.remove(&binding.player_id);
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
    fn release_player(
        &mut self,
        ctx: &SimLoopCtx,
        room: &SmolStr,
        player_id: i64,
        now_ms: u64,
        consented: bool,
    ) {
        ctx.rooms.leave_peer(room.as_str(), now_ms);
        if let Some(wr) = self.wasm_rooms.get_mut(room) {
            let _ = wr.call_on_leave(player_id as i32, consented);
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
        self.release_player(ctx, &held.room, held.player_id, now_ms, false);
    }

    /// The client left on purpose: free the seat at once.
    fn leave(&mut self, ctx: &SimLoopCtx, peer_id: &PeerId, now_ms: u64) {
        let Some(binding) = self.unbind(ctx, peer_id) else {
            return;
        };
        if let Some(br) = self.builtin_rooms.get_mut(&binding.room) {
            br.on_leave(peer_id);
        }
        self.release_player(ctx, &binding.room, binding.player_id, now_ms, true);
    }

    /// Hand a room's queued backend requests to the dispatcher.
    fn send_webhooks(&self, ctx: &SimLoopCtx, room: &SmolStr, wr: &mut WasmRoom) {
        let requests = wr.take_webhooks();
        if requests.is_empty() {
            return;
        }
        let Some((instance, kind)) = self.room_instances.get(room) else {
            return;
        };
        for (request_id, event, data) in requests {
            let request = WebhookRequest {
                room: room.clone(),
                room_type: kind.clone(),
                room_instance: *instance,
                request_id,
                event: event.into(),
                data,
            };
            if ctx.bus.webhooks.tx.try_send(request).is_err() {
                warn!(room = %room, "webhook queue full");
                let _ = ctx.bus.webhook_replies.tx.try_send(WebhookReply {
                    room: room.clone(),
                    room_instance: *instance,
                    request_id,
                    status: 0,
                    body: Vec::new(),
                });
            }
        }
    }

    fn drain_webhooks(&mut self, ctx: &SimLoopCtx) {
        let mut rooms = std::mem::take(&mut self.wasm_rooms);
        for (room, wr) in &mut rooms {
            self.send_webhooks(ctx, room, wr);
        }
        self.wasm_rooms = rooms;
        while let Ok(reply) = ctx.bus.webhook_replies.rx.try_recv() {
            // A newer room under the same id did not ask for this.
            let current = self.room_instances.get(&reply.room);
            if current.is_some_and(|(instance, _)| *instance == reply.room_instance)
                && let Some(wr) = self.wasm_rooms.get_mut(&reply.room)
                && let Err(err) =
                    wr.call_on_webhook(reply.request_id, reply.status, &reply.body)
            {
                warn!(room = %reply.room, ?err, "WASM webhook handler error");
            }
        }
    }

    fn send_backend(&self, ctx: &SimLoopCtx, room: &SmolStr, wr: &mut WasmRoom) {
        // Nothing queued is the common case: do not touch (or reallocate) the queue.
        if wr.host().backend_out.is_empty() {
            return;
        }
        let events = wr.take_backend_out();
        let Some((instance, kind)) = self.room_instances.get(room) else {
            return;
        };
        for (event, data) in events {
            let out = BackendOut {
                room: room.clone(),
                room_type: kind.clone(),
                room_instance: *instance,
                event: event.into(),
                data,
            };
            if ctx.bus.backend_out.tx.try_send(out).is_err() {
                warn!(room = %room, "backend_out queue full");
            }
        }
    }

    fn deliver_backend_target(&mut self, room: &SmolStr, msg: &BackendIn) {
        if let Some(wr) = self.wasm_rooms.get_mut(room) {
            match wr.call_on_backend(&msg.event, &msg.data) {
                Ok(true) => {}
                Ok(false) => {
                    debug!(room = %room, event = %msg.event, "backend event: no handler");
                }
                Err(err) => {
                    warn!(room = %room, ?err, "WASM backend handler error");
                }
            }
        } else {
            debug!(room = %room, event = %msg.event, "backend event: unknown room");
        }
    }

    fn drain_backend(&mut self, ctx: &SimLoopCtx) {
        let mut rooms = std::mem::take(&mut self.wasm_rooms);
        for (room, wr) in &mut rooms {
            self.send_backend(ctx, room, wr);
        }
        self.wasm_rooms = rooms;

        let mut calls_left = 512usize;
        while let Some((msg, targets, mut cursor)) = self.pending_broadcast.pop_front() {
            while cursor < targets.len() && calls_left > 0 {
                let target = targets[cursor].clone();
                self.deliver_backend_target(&target, &msg);
                cursor += 1;
                calls_left -= 1;
            }
            if cursor < targets.len() {
                self.pending_broadcast.push_front((msg, targets, cursor));
                return;
            }
            ctx.bus.backend_in_done.store(msg.seq, Ordering::Release);
        }

        let budget = ctx.config.load().backend_ws.max_inbound_per_tick;
        for _ in 0..budget {
            if calls_left == 0 {
                break;
            }
            let Ok(msg) = ctx.bus.backend_in.rx.try_recv() else {
                break;
            };
            let targets: SmallVec<[SmolStr; 4]> = match (&msg.room, &msg.room_type) {
                (Some(r), _) => smallvec![r.clone()],
                (None, Some(t)) => self
                    .room_instances
                    .iter()
                    .filter(|(_, (_, k))| k == t)
                    .map(|(r, _)| r.clone())
                    .collect(),
                (None, None) => self.wasm_rooms.keys().cloned().collect(),
            };
            if targets.len() > calls_left {
                let mut targets_vec = targets.into_vec();
                let mut cursor = 0usize;
                while cursor < targets_vec.len() && calls_left > 0 {
                    let target = targets_vec[cursor].clone();
                    self.deliver_backend_target(&target, &msg);
                    cursor += 1;
                    calls_left -= 1;
                }
                if cursor < targets_vec.len() {
                    let _ = &mut targets_vec;
                    self.pending_broadcast.push_back((msg, targets_vec, cursor));
                    break;
                }
                ctx.bus.backend_in_done.store(msg.seq, Ordering::Release);
            } else {
                for r in &targets {
                    self.deliver_backend_target(r, &msg);
                    calls_left = calls_left.saturating_sub(1);
                }
                ctx.bus.backend_in_done.store(msg.seq, Ordering::Release);
            }
        }
    }

    /// Run `on_dispose` and send whatever it asked the backend to store.
    fn dispose(&mut self, ctx: &SimLoopCtx, room: &SmolStr, mut wr: WasmRoom) {
        let _ = wr.call_on_dispose();
        self.send_webhooks(ctx, room, &mut wr);
        self.send_backend(ctx, room, &mut wr);
        if let Some((instance, kind)) = self.room_instances.remove(room) {
            let _ = ctx.bus.backend_out.tx.try_send(BackendOut {
                room: room.clone(),
                room_type: kind,
                room_instance: instance,
                event: "room.disposed".into(),
                data: crate::EMPTY_JSON.to_vec(),
            });
        }
    }

    fn publish_lobby_events(&mut self, ctx: &SimLoopCtx) {
        while let Ok(event) = self.room_events.try_recv() {
            let Some(event) = public_event(event, &self.listed_rooms) else {
                continue;
            };
            let frame = match event {
                RoomEvent::Created(s) | RoomEvent::Updated(s) => {
                    serde_json::to_vec(&RoomListing::from_summary(&s))
                        .ok()
                        .map(|json| rooms::message("+", &json))
                }
                RoomEvent::Removed(id) => Some(rooms::message("-", id.as_bytes())),
            };
            let Some(frame) = frame else {
                continue;
            };
            for (room, br) in &self.builtin_rooms {
                if matches!(br, BuiltinRoom::Lobby) {
                    for peer in self.room_peers.get(room).into_iter().flatten() {
                        rooms::send(&ctx.bus, peer, frame.clone());
                    }
                }
            }
        }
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
            self.release_player(ctx, &binding.room, binding.player_id, now_ms, false);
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
        self.release_player(ctx, &binding.room, binding.player_id, now_ms, false);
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
        if let Some(mut wr) = self.wasm_rooms.remove(room) {
            self.send_backend(ctx, room, &mut wr);
        }
        if let Some((instance, kind)) = self.room_instances.remove(room) {
            let _ = ctx.bus.backend_out.tx.try_send(BackendOut {
                room: room.clone(),
                room_type: kind,
                room_instance: instance,
                event: "room.disposed".into(),
                data: crate::EMPTY_JSON.to_vec(),
            });
        }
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
        frame.put_u8(tag::SCHEMA);
        frame.put_slice(desc);
        ctx.bus.send_delta(OutFrame {
            peer_id: peer_id.clone(),
            kind: FrameKind::Reliable,
            bytes: Bytes::from(frame),
        });
    }

    /// Reliably send the current synced state; later ticks only carry changes.
    fn send_snapshot(
        &mut self,
        ctx: &SimLoopCtx,
        room: &SmolStr,
        player_id: i64,
        peer_id: &PeerId,
        (tick, now_ms): (u64, u64),
    ) {
        let Some(wr) = self.wasm_rooms.get_mut(room) else {
            return;
        };
        // A room created for this player has not seen a tick yet.
        wr.set_server_time(tick as i32, now_ms);
        for frame in wr.state_snapshot(player_id as i32) {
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
    ) -> BindResult {
        if let Some(binding) = self.peer_bindings.get(&peer_id) {
            // A repeated request must not occupy a second seat.
            if binding.room == room {
                return BindResult::Bound(binding.player_id);
            }
            self.disconnect(ctx, &peer_id, now_ms);
        }
        if !self.ensure_room_spawned(ctx, &room, tick, now_ms) {
            if matches!(seat, SeatClaim::Reserved(_)) {
                ctx.rooms.release_reservation(room.as_str());
            }
            return BindResult::Refused(None);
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
                self.send_snapshot(ctx, &room, pid, &peer_id, (tick, now_ms));
                return BindResult::Bound(pid);
            }
        }

        let joined = match seat {
            SeatClaim::Reserved(_) => ctx.rooms.join_reserved(room.as_str(), now_ms),
            SeatClaim::Open | SeatClaim::Resume(_) => ctx.rooms.join_peer(room.as_str(), now_ms),
        };
        if joined.is_err() {
            return BindResult::Refused(None);
        }
        let pid = self.next_player_id;
        self.next_player_id += 1;
        let join_data = session
            .as_deref()
            .and_then(|token| ctx.rooms.take_join_data(token));
        if let Some(wr) = self.wasm_rooms.get_mut(&room) {
            if let Some(data) = &join_data {
                wr.set_join_data(pid as i32, data);
            }
            // A trapping `on_auth` refuses too.
            match wr.call_on_auth_with_reason(pid as i32) {
                Ok(Ok(())) => {}
                Ok(Err(refusal)) => {
                    debug!(room = %room, pid, ?refusal, "join refused by the room");
                    wr.forget_player(pid as i32);
                    ctx.rooms.leave_peer(room.as_str(), now_ms);
                    return BindResult::Refused(refusal.map(|r| AuthRejection {
                        code: r.code,
                        message: r.message,
                    }));
                }
                Err(_) => {
                    debug!(room = %room, pid, "join refused (on_auth trapped)");
                    wr.forget_player(pid as i32);
                    ctx.rooms.leave_peer(room.as_str(), now_ms);
                    return BindResult::Refused(None);
                }
            }
        }
        self.bind_peer(ctx, peer_id.clone(), pid, room.clone(), session);
        if let Some(br) = self.builtin_rooms.get_mut(&room) {
            br.on_join(&ctx.bus, &ctx.rooms, &peer_id, tick, join_data);
        } else {
            self.send_schema(ctx, &room, &peer_id);
            if let Some(wr) = self.wasm_rooms.get_mut(&room) {
                let _ = wr.call_on_join(pid as i32);
            }
            self.send_snapshot(ctx, &room, pid, &peer_id, (tick, now_ms));
        }
        BindResult::Bound(pid)
    }

    fn handle_command(&mut self, ctx: &SimLoopCtx, cmd: SimCommand, tick: u64, now_ms: u64) {
        match cmd {
            SimCommand::BindPeer {
                peer_id,
                room,
                seat,
                reply,
            } => {
                let result = self.handle_bind(ctx, peer_id, room, seat, tick, now_ms);
                let _ = reply.send(result);
            }
            SimCommand::DropPeer { peer_id } => self.disconnect(ctx, &peer_id, now_ms),
            SimCommand::LeavePeer { peer_id } => self.leave(ctx, &peer_id, now_ms),
            SimCommand::Event { .. } => {}
            SimCommand::PeerViewDelay { peer_id, delay_ms } => {
                if let Some(binding) = self.peer_bindings.get(&peer_id)
                    && let Some(wr) = self.wasm_rooms.get_mut(&binding.room)
                {
                    wr.set_reported_view_delay(binding.player_id as i32, f32::from(delay_ms));
                }
            }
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
            if input.command {
                queue_commands(
                    &mut self.commands,
                    &input,
                    now_ms,
                    self.command_frames_per_sec,
                );
                continue;
            }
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
            br.on_tick(&ctx.bus, &ctx.rooms, ctx.udp_secret, tick);
        }
        let mut kicked_all: SmallVec<[(SmolStr, i32); 4]> = SmallVec::new();
        let mut crashed: SmallVec<[SmolStr; 2]> = SmallVec::new();
        for (room_id, wr) in &mut self.wasm_rooms {
            // Players' commands act before the tick that shows their effect.
            let acks = run_commands(
                wr,
                self.room_peers.get(room_id),
                &self.peer_bindings,
                &mut self.commands,
                now_ms,
            );
            if let Err(err) = wr.call_on_tick(tick as i32, dt) {
                let traps = self.trap_counts.entry(room_id.clone()).or_default();
                *traps += 1;
                warn!(room = %room_id, ?err, traps = *traps, "WASM tick error");
                // Output of a failed tick is incomplete; discard it.
                wr.take_outbound_into(&mut self.delta_scratch);
                self.delta_scratch.clear();
                if *traps >= MAX_CONSECUTIVE_TRAPS {
                    crashed.push(room_id.clone());
                }
                continue;
            }
            self.trap_counts.remove(room_id);
            if let Some(desc) = wr.take_schema_update()
                && let Some(peers) = self.room_peers.get(room_id)
            {
                let mut frame = Vec::with_capacity(1 + desc.len());
                frame.put_u8(tag::SCHEMA);
                frame.put_slice(&desc);
                let bytes = Bytes::from(frame);
                for peer_id in peers {
                    ctx.bus.send_delta(OutFrame {
                        peer_id: peer_id.clone(),
                        kind: FrameKind::Reliable,
                        bytes: bytes.clone(),
                    });
                }
            }
            wr.take_outbound_into(&mut self.delta_scratch);
            dispatch_wasm_deltas(
                &ctx.bus,
                &mut self.delta_scratch,
                room_id,
                self.room_peers.get(room_id),
                &self.player_to_peer,
                &self.peer_bindings,
            );
            // After the state, so that a client has it when it reads the number.
            send_command_acks(&ctx.bus, acks, tick);
            for kicked_pid in wr.take_kicked() {
                kicked_all.push((room_id.clone(), kicked_pid));
            }
            if let Some(winner) = wr.take_winner() {
                debug!(room = %room_id, winner, "Match finished by WASM room");
            }
            apply_room_settings(&ctx.rooms, room_id, wr);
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
            if let Some(wr) = self.wasm_rooms.remove(&room_id) {
                self.dispose(ctx, &room_id, wr);
            }
            debug!(room = %room_id, "Idle room & WASM pooling slot reaped");
        }
    }
}

/// Publish lock, capacity and listing changes a room asked for.
fn apply_room_settings(rooms: &RoomRegistry, room: &SmolStr, wr: &mut WasmRoom) {
    if let Some(locked) = wr.take_lock_change() {
        rooms.set_locked(room.as_str(), locked);
    }
    if let Some(max_clients) = wr.take_max_clients_change() {
        rooms.set_max_clients(room.as_str(), max_clients);
    }
    if let Some(listing) = wr.take_listing_change() {
        rooms.set_listing(
            room.as_str(),
            RoomListingMeta {
                metadata: listing.metadata.map(Into::into),
                private: listing.private,
                unlisted: listing.unlisted,
            },
        );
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
/// Read a command frame into its player's queue.
fn queue_commands(
    queues: &mut FxHashMap<i64, CommandQueue>,
    input: &InputMsg,
    now_ms: u64,
    frames_per_sec: u32,
) {
    let Some(queue) = queues.get_mut(&input.player_id) else {
        return;
    };
    if !queue.allow_frame(now_ms, frames_per_sec) {
        return;
    }
    let arrived_ms = input.arrival_ns as f64 / 1_000_000.0;
    for (number, data) in decode_commands(&input.payload).unwrap_or_default() {
        queue.push(number, arrived_ms, data);
    }
}

/// Hand a room this tick's commands. Returns who to tell how far it got.
fn run_commands(
    wr: &mut WasmRoom,
    peers: Option<&RoomPeers>,
    bindings: &Bindings,
    queues: &mut FxHashMap<i64, CommandQueue>,
    now_ms: u64,
) -> SmallVec<[(PeerId, u32); 8]> {
    let mut acks = SmallVec::new();
    for peer_id in peers.into_iter().flatten() {
        let Some(binding) = bindings.get(peer_id) else {
            continue;
        };
        let Some(queue) = queues.get_mut(&binding.player_id) else {
            continue;
        };
        let player = binding.player_id as i32;
        let mut processed = None;
        for command in queue.take_tick() {
            // Lag compensation also goes back over the time spent waiting here.
            let waited_ms = (now_ms as f64 - command.client_time_ms).max(0.0) as f32;
            let number = command.seq as u32;
            if let Err(err) = wr.call_on_command(player, number, &command.data, waited_ms) {
                debug!(room = %binding.room, ?err, "WASM command error");
            }
            processed = Some(number);
        }
        if let Some(number) = processed {
            acks.push((peer_id.clone(), number));
        }
    }
    acks
}

fn send_command_acks(bus: &Bus, acks: SmallVec<[(PeerId, u32); 8]>, tick: u64) {
    for (peer_id, number) in acks {
        let mut frame = Vec::with_capacity(9);
        frame.put_u8(tag::COMMAND_ACK);
        frame.put_u32_le(number);
        frame.put_u32_le(tick as u32);
        bus.send_delta(OutFrame {
            peer_id,
            kind: FrameKind::Reliable,
            bytes: Bytes::from(frame),
        });
    }
}

fn dispatch_wasm_deltas(
    bus: &Bus,
    deltas: &mut Vec<engine_wasm::OutboundDelta>,
    room: &SmolStr,
    peers: Option<&RoomPeers>,
    player_to_peer: &FxHashMap<i64, PeerId>,
    bindings: &Bindings,
) {
    if deltas.is_empty() {
        return;
    }
    let Some(peers) = peers else {
        deltas.clear();
        return;
    };
    if peers.is_empty() {
        deltas.clear();
        return;
    }
    for delta in deltas.drain(..) {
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
            let except_peer = delta
                .except_player
                .and_then(|pid| room_member(room, pid, player_to_peer, bindings));
            for peer_id in peers {
                if except_peer == Some(peer_id) {
                    continue;
                }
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
        // State sent during this tick is stamped with it.
        let backend_up = ctx.bus.backend_link.load(Ordering::Relaxed) == BackendLink::Up as u8;
        for room in state.wasm_rooms.values_mut() {
            room.set_server_time(step.tick as i32, now_ms);
            room.set_backend_connected(backend_up);
        }

        while let Ok(cmd) = ctx.bus.commands.rx.try_recv() {
            state.handle_command(&ctx, cmd, step.tick, now_ms);
        }

        state.drain_inputs(&ctx, now_ms);
        state.step_rooms(&ctx, step.tick, step.dt, now_ms);
        state.drain_webhooks(&ctx);
        state.drain_backend(&ctx);
        state.publish_lobby_events(&ctx);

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

    for (room, wr) in std::mem::take(&mut state.wasm_rooms) {
        state.dispose(&ctx, &room, wr);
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
