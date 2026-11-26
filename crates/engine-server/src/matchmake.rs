//! Colyseus-style HTTP `/matchmake` router (`joinOrCreate`, `create`, `join`, `rooms`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use engine_bus::clock::mono_ns;
use engine_manager::{RoomEvent, RoomRegistry, TickTelemetry, is_valid_room_name};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

const DEFAULT_SEAT_TTL_MS: u64 = 15_000;
/// Lobby events replayable through `?since=`.
const LOBBY_HISTORY: usize = 1024;
const DEFAULT_CREATE_RPS: u32 = 100;
const DEFAULT_CREATE_BURST: u32 = 200;

#[derive(Default)]
struct LobbyLog {
    last_seq: u64,
    events: VecDeque<(u64, RoomEvent)>,
}

/// Token bucket limiting unauthenticated room creation.
struct CreateLimiter {
    tokens: f64,
    rate: f64,
    burst: f64,
    refilled: Instant,
}

impl CreateLimiter {
    fn new(rps: u32, burst: u32) -> Self {
        Self {
            tokens: f64::from(burst),
            rate: f64::from(rps),
            burst: f64::from(burst),
            refilled: Instant::now(),
        }
    }

    fn try_take(&mut self) -> bool {
        let now = Instant::now();
        let gained = now.duration_since(self.refilled).as_secs_f64() * self.rate;
        self.tokens = (self.tokens + gained).min(self.burst);
        self.refilled = now;
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

#[derive(Clone)]
pub struct MatchmakeState {
    pub rooms: Arc<RoomRegistry>,
    pub default_max_clients: u32,
    pub ws_port: u16,
    lobby_tx: broadcast::Sender<(u64, RoomEvent)>,
    lobby_log: Arc<Mutex<LobbyLog>>,
    create_limit: Arc<Mutex<CreateLimiter>>,
    telemetry: Option<Arc<TickTelemetry>>,
}

impl MatchmakeState {
    pub fn new(rooms: Arc<RoomRegistry>, default_max_clients: u32, ws_port: u16) -> Self {
        let (lobby_tx, _) = broadcast::channel(256);
        let lobby_log = Arc::new(Mutex::new(LobbyLog::default()));
        let tx = lobby_tx.clone();
        let log = Arc::clone(&lobby_log);
        rooms.on_event(Arc::new(move |ev| {
            let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
            log.last_seq += 1;
            let seq = log.last_seq;
            if log.events.len() >= LOBBY_HISTORY {
                log.events.pop_front();
            }
            log.events.push_back((seq, ev.clone()));
            let _ = tx.send((seq, ev));
        }));
        Self {
            rooms,
            default_max_clients,
            ws_port,
            lobby_tx,
            lobby_log,
            create_limit: Arc::new(Mutex::new(CreateLimiter::new(
                DEFAULT_CREATE_RPS,
                DEFAULT_CREATE_BURST,
            ))),
            telemetry: None,
        }
    }

    /// Limit room creation to `rps` per second with bursts of `burst`.
    pub fn with_create_limit(mut self, rps: u32, burst: u32) -> Self {
        self.create_limit = Arc::new(Mutex::new(CreateLimiter::new(rps, burst)));
        self
    }

    /// Export simulation tick latency through `/metrics`.
    pub fn with_telemetry(mut self, telemetry: Arc<TickTelemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    fn may_create(&self) -> bool {
        self.create_limit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_take()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeatReservation {
    room: String,
    ws_port: u16,
    ws_path: String,
    reserved: bool,
    seat_token: String,
    expires_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConsumeResponse {
    room: String,
    ws_port: u16,
    ok: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LobbyEventPayload {
    seq: u64,
    kind: &'static str,
    room: Option<RoomListing>,
    room_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RoomListing {
    id: String,
    variant: String,
    clients: u32,
    max_clients: u32,
    locked: bool,
}

fn reserve_seat_response(
    st: &MatchmakeState,
    room_name: String,
    now_ms: u64,
    err_status: StatusCode,
) -> axum::response::Response {
    match st
        .rooms
        .reserve_seat_ticket(&room_name, now_ms, DEFAULT_SEAT_TTL_MS)
    {
        Ok(ticket) => (
            StatusCode::OK,
            Json(SeatReservation {
                ws_path: format!("/ws/{room_name}"),
                room: room_name,
                ws_port: st.ws_port,
                reserved: true,
                seat_token: ticket.token.to_string(),
                expires_ms: ticket.expires_ms,
            }),
        )
            .into_response(),
        Err(err) => (err_status, err.to_string()).into_response(),
    }
}

async fn handle_matchmake(
    State(st): State<MatchmakeState>,
    Path((method, room_name)): Path<(String, String)>,
) -> impl IntoResponse {
    let now_ms = mono_ns() / 1_000_000;
    if !is_valid_room_name(&room_name) {
        return (StatusCode::BAD_REQUEST, "invalid room name").into_response();
    }
    let creates = match method.as_str() {
        "create" => true,
        "joinOrCreate" => !st.rooms.contains(&room_name),
        _ => false,
    };
    if creates && !st.may_create() {
        return (StatusCode::TOO_MANY_REQUESTS, "room creation rate exceeded").into_response();
    }
    match method.as_str() {
        "joinOrCreate" => {
            if creates {
                let _ = st.rooms.create_room(
                    room_name.clone(),
                    "default",
                    st.default_max_clients,
                    false,
                    now_ms,
                );
            }
            reserve_seat_response(&st, room_name, now_ms, StatusCode::CONFLICT)
        }
        "create" => {
            if let Err(err) = st.rooms.create_room(
                room_name.clone(),
                "default",
                st.default_max_clients,
                false,
                now_ms,
            ) {
                return (StatusCode::CONFLICT, err.to_string()).into_response();
            }
            reserve_seat_response(&st, room_name, now_ms, StatusCode::CONFLICT)
        }
        "join" => reserve_seat_response(&st, room_name, now_ms, StatusCode::NOT_FOUND),
        _ => (StatusCode::BAD_REQUEST, "unknown matchmake method").into_response(),
    }
}

async fn consume_seat(
    State(st): State<MatchmakeState>,
    Path(token): Path<String>,
) -> impl IntoResponse {
    let now_ms = mono_ns() / 1_000_000;
    match st.rooms.consume_seat_ticket(&token, now_ms) {
        Ok(room_id) => (
            StatusCode::OK,
            Json(ConsumeResponse {
                room: room_id.to_string(),
                ws_port: st.ws_port,
                ok: true,
            }),
        )
            .into_response(),
        Err(err) => (StatusCode::NOT_FOUND, err.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct LobbyQuery {
    /// Sequence number of the last event the caller saw.
    since: Option<u64>,
}

async fn lobby_poll_event(
    State(st): State<MatchmakeState>,
    Query(query): Query<LobbyQuery>,
) -> impl IntoResponse {
    // Subscribe before reading the history so nothing falls in between.
    let mut rx = st.lobby_tx.subscribe();
    if let Some(since) = query.since {
        let missed = st
            .lobby_log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .events
            .iter()
            .find(|(seq, _)| *seq > since)
            .cloned();
        if let Some((seq, ev)) = missed {
            return lobby_response(seq, ev);
        }
    }
    let next = async {
        loop {
            let (seq, ev) = rx.recv().await.ok()?;
            if query.since.is_none_or(|since| seq > since) {
                return Some((seq, ev));
            }
        }
    };
    match tokio::time::timeout(Duration::from_secs(25), next).await {
        Ok(Some((seq, ev))) => lobby_response(seq, ev),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

fn lobby_response(seq: u64, ev: RoomEvent) -> axum::response::Response {
    let (kind, room_id, summary) = match ev {
        RoomEvent::Created(s) => ("created", s.id.to_string(), Some(s)),
        RoomEvent::Updated(s) => ("updated", s.id.to_string(), Some(s)),
        RoomEvent::Removed(id) => ("removed", id.to_string(), None),
    };
    let payload = LobbyEventPayload {
        seq,
        kind,
        room_id,
        room: summary.map(|s| RoomListing {
            id: s.id.to_string(),
            variant: s.variant.to_string(),
            clients: s.connected,
            max_clients: s.max_clients,
            locked: s.locked,
        }),
    };
    (StatusCode::OK, Json(payload)).into_response()
}

async fn list_rooms(State(st): State<MatchmakeState>) -> Json<Vec<RoomListing>> {
    let items = st
        .rooms
        .list_rooms()
        .into_iter()
        .map(|m| RoomListing {
            id: m.id.to_string(),
            variant: m.variant.to_string(),
            clients: m.connected,
            max_clients: m.max_clients,
            locked: m.locked,
        })
        .collect();
    Json(items)
}

async fn readyz() -> &'static str {
    "ok"
}

async fn metrics(State(state): State<MatchmakeState>) -> String {
    let rooms = state.rooms.list_rooms();
    let total_rooms = rooms.len();
    let total_clients: u32 = rooms.iter().map(|r| r.connected).sum();
    let mut out = format!(
        "# TYPE cyg_rooms_active gauge\ncyg_rooms_active {total_rooms}\n# TYPE cyg_clients_connected gauge\ncyg_clients_connected {total_clients}\n"
    );
    if let Some(telemetry) = &state.telemetry {
        let t = telemetry.summary();
        out.push_str(&format!(
            "# TYPE cyg_ticks_total counter\ncyg_ticks_total {}\n# TYPE cyg_tick_duration_microseconds gauge\ncyg_tick_duration_microseconds{{quantile=\"0.5\"}} {}\ncyg_tick_duration_microseconds{{quantile=\"0.99\"}} {}\ncyg_tick_duration_microseconds{{quantile=\"1\"}} {}\n",
            t.count, t.p50_us, t.p99_us, t.max_us
        ));
    }
    out
}

pub fn matchmake_router(state: MatchmakeState) -> Router {
    Router::new()
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .route("/matchmake/{method}/{room}", post(handle_matchmake))
        .route("/matchmake/consume/{token}", post(consume_seat))
        .route("/matchmake/rooms", get(list_rooms))
        .route("/matchmake/lobby/events", get(lobby_poll_event))
        .with_state(state)
}
