//! Colyseus-style HTTP `/matchmake` router (`joinOrCreate`, `create`, `join`, `rooms`).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use engine_bus::clock::mono_ns;
use engine_manager::RoomRegistry;
use serde::Serialize;

#[derive(Clone)]
pub struct MatchmakeState {
    pub rooms: Arc<RoomRegistry>,
    pub default_max_clients: u32,
    pub ws_port: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeatReservation {
    room: String,
    ws_port: u16,
    reserved: bool,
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
            if st.rooms.get(&room_name).is_none() {
                let _ = st.rooms.create_room(
                    room_name.clone(),
                    "default",
                    st.default_max_clients,
                    false,
                    now_ms,
                );
            }
            match st.rooms.reserve_seat(&room_name, now_ms) {
                Ok(()) => (
                    StatusCode::OK,
                    Json(SeatReservation {
                        room: room_name,
                        ws_port: st.ws_port,
                        reserved: true,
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
            match st.rooms.reserve_seat(&room_name, now_ms) {
                Ok(()) => (
                    StatusCode::OK,
                    Json(SeatReservation {
                        room: room_name,
                        ws_port: st.ws_port,
                        reserved: true,
                    }),
                )
                    .into_response(),
                Err(err) => (StatusCode::CONFLICT, err.to_string()).into_response(),
            }
        }
        "join" => match st.rooms.reserve_seat(&room_name, now_ms) {
            Ok(()) => (
                StatusCode::OK,
                Json(SeatReservation {
                    room: room_name,
                    ws_port: st.ws_port,
                    reserved: true,
                }),
            )
                .into_response(),
            Err(err) => (StatusCode::NOT_FOUND, err.to_string()).into_response(),
        },
        _ => (StatusCode::BAD_REQUEST, "unknown matchmake method").into_response(),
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
        .route("/matchmake/rooms", get(list_rooms))
        .with_state(state)
}
