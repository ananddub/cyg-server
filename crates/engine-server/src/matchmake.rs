//! Colyseus-style HTTP `/matchmake` router (`joinOrCreate`, `create`, `join`, `rooms`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use engine_bus::clock::mono_ns;
use engine_manager::{RoomEvent, RoomRegistry};
use serde::Serialize;
use tokio::sync::broadcast;

const DEFAULT_SEAT_TTL_MS: u64 = 15_000;

#[derive(Clone)]
pub struct MatchmakeState {
    pub rooms: Arc<RoomRegistry>,
    pub default_max_clients: u32,
    pub ws_port: u16,
    lobby_tx: broadcast::Sender<RoomEvent>,
}

impl MatchmakeState {
    pub fn new(rooms: Arc<RoomRegistry>, default_max_clients: u32, ws_port: u16) -> Self {
        let (lobby_tx, _) = broadcast::channel(256);
        let tx = lobby_tx.clone();
        rooms.on_event(Arc::new(move |ev| {
            let _ = tx.send(ev);
        }));
        Self {
            rooms,
            default_max_clients,
            ws_port,
            lobby_tx,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeatReservation {
    room: String,
    ws_port: u16,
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

async fn handle_matchmake(
    State(st): State<MatchmakeState>,
    Path((method, room_name)): Path<(String, String)>,
) -> impl IntoResponse {
    let now_ms = mono_ns() / 1_000_000;
    match method.as_str() {
        "joinOrCreate" => {
            if !st.rooms.contains(&room_name) {
                let _ = st.rooms.create_room(
                    room_name.clone(),
                    "default",
                    st.default_max_clients,
                    false,
                    now_ms,
                );
            }
            match st
                .rooms
                .reserve_seat_ticket(&room_name, now_ms, DEFAULT_SEAT_TTL_MS)
            {
                Ok(ticket) => (
                    StatusCode::OK,
                    Json(SeatReservation {
                        room: room_name,
                        ws_port: st.ws_port,
                        reserved: true,
                        seat_token: ticket.token.to_string(),
                        expires_ms: ticket.expires_ms,
                    }),
                )
                    .into_response(),
                Err(err) => (StatusCode::CONFLICT, err.to_string()).into_response(),
            }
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
            match st
                .rooms
                .reserve_seat_ticket(&room_name, now_ms, DEFAULT_SEAT_TTL_MS)
            {
                Ok(ticket) => (
                    StatusCode::OK,
                    Json(SeatReservation {
                        room: room_name,
                        ws_port: st.ws_port,
                        reserved: true,
                        seat_token: ticket.token.to_string(),
                        expires_ms: ticket.expires_ms,
                    }),
                )
                    .into_response(),
                Err(err) => (StatusCode::CONFLICT, err.to_string()).into_response(),
            }
        }
        "join" => match st
            .rooms
            .reserve_seat_ticket(&room_name, now_ms, DEFAULT_SEAT_TTL_MS)
        {
            Ok(ticket) => (
                StatusCode::OK,
                Json(SeatReservation {
                    room: room_name,
                    ws_port: st.ws_port,
                    reserved: true,
                    seat_token: ticket.token.to_string(),
                    expires_ms: ticket.expires_ms,
                }),
            )
                .into_response(),
            Err(err) => (StatusCode::NOT_FOUND, err.to_string()).into_response(),
        },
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

async fn lobby_poll_event(State(st): State<MatchmakeState>) -> impl IntoResponse {
    let mut rx = st.lobby_tx.subscribe();
    match tokio::time::timeout(Duration::from_secs(25), rx.recv()).await {
        Ok(Ok(ev)) => {
            let payload = match ev {
                RoomEvent::Created(s) => LobbyEventPayload {
                    kind: "created",
                    room_id: s.id.to_string(),
                    room: Some(RoomListing {
                        id: s.id.to_string(),
                        variant: s.variant.to_string(),
                        clients: s.connected,
                        max_clients: s.max_clients,
                        locked: s.locked,
                    }),
                },
                RoomEvent::Updated(s) => LobbyEventPayload {
                    kind: "updated",
                    room_id: s.id.to_string(),
                    room: Some(RoomListing {
                        id: s.id.to_string(),
                        variant: s.variant.to_string(),
                        clients: s.connected,
                        max_clients: s.max_clients,
                        locked: s.locked,
                    }),
                },
                RoomEvent::Removed(id) => LobbyEventPayload {
                    kind: "removed",
                    room_id: id.to_string(),
                    room: None,
                },
            };
            (StatusCode::OK, Json(payload)).into_response()
        }
        _ => StatusCode::NO_CONTENT.into_response(),
    }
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

pub fn matchmake_router(state: MatchmakeState) -> Router {
    Router::new()
        .route("/matchmake/{method}/{room}", post(handle_matchmake))
        .route("/matchmake/consume/{token}", post(consume_seat))
        .route("/matchmake/rooms", get(list_rooms))
        .route("/matchmake/lobby/events", get(lobby_poll_event))
        .with_state(state)
}
