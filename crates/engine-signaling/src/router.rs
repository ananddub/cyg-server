//! Axum HTTP health & WebSocket signaling router.

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, Path, Query, State, WebSocketUpgrade};
use axum::http::{Extensions, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tracing::{debug, warn};

use crate::hub::SignalHub;
use crate::types::{ClientAddr, MAX_SIGNAL_BYTES, PeerId, RoomId, SignalMsg};

pub fn signaling_router(hub: Arc<SignalHub>) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/ws/{room}/{peer_id}", get(ws_handler))
        .with_state(hub)
}

async fn health_handler(State(hub): State<Arc<SignalHub>>) -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "peers": hub.peer_count(),
    }))
}

#[derive(Deserialize)]
struct Credentials {
    /// A seat token or an identity token; browsers cannot send headers here.
    token: Option<String>,
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    Path((room, peer_id)): Path<(RoomId, PeerId)>,
    State(hub): State<Arc<SignalHub>>,
    Query(credentials): Query<Credentials>,
    extensions: Extensions,
) -> Response {
    if !hub.admits(&room, credentials.token.as_deref()) {
        return (StatusCode::UNAUTHORIZED, "a valid token is required").into_response();
    }
    let address = extensions
        .get::<ConnectInfo<ClientAddr>>()
        .map(|ConnectInfo(ClientAddr(addr))| addr.ip());
    ws.max_message_size(MAX_SIGNAL_BYTES)
        .max_frame_size(MAX_SIGNAL_BYTES)
        .on_upgrade(move |socket| handle_socket(socket, room, peer_id, hub, address))
        .into_response()
}

async fn handle_socket(
    mut socket: WebSocket,
    room: RoomId,
    peer_id: PeerId,
    hub: Arc<SignalHub>,
    address: Option<IpAddr>,
) {
    let registered = hub
        .register_from(peer_id.clone(), room.clone(), 64, address)
        .await;
    let mut rx = match registered {
        Ok(rx) => rx,
        Err(err) => {
            let _ = socket
                .send(Message::Text(
                    serde_json::to_string(&SignalMsg::Error {
                        message: err.to_string(),
                    })
                    .unwrap_or_default()
                    .into(),
                ))
                .await;
            return;
        }
    };

    hub.broadcast_room(
        room.as_str(),
        Some(peer_id.as_str()),
        &SignalMsg::PeerJoined {
            peer_id: peer_id.clone(),
        },
    )
    .await;

    loop {
        tokio::select! {
            outbound = rx.recv() => {
                let Some(msg) = outbound else { break; };
                let Ok(text) = serde_json::to_string(&msg) else { continue; };
                if socket.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            inbound = socket.recv() => {
                match inbound {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<SignalMsg>(&text) {
                            Ok(msg @ (SignalMsg::Offer { .. } | SignalMsg::Answer { .. } | SignalMsg::Ice { .. })) => {
                                let (from, target) = match &msg {
                                    SignalMsg::Offer { from, to, .. }
                                    | SignalMsg::Answer { from, to, .. }
                                    | SignalMsg::Ice { from, to, .. } => (from, to.clone()),
                                    _ => unreachable!(),
                                };
                                // A socket speaks only for itself, within its room.
                                if *from != peer_id || !hub.may_signal(&room, &target).await {
                                    warn!("rejected signal with foreign sender or target from {peer_id}");
                                } else if let Err(err) = hub.send_to(target.as_str(), msg).await {
                                    debug!(?err, "signal forward failed");
                                }
                            }
                            Ok(_) => {}
                            Err(err) => warn!(?err, "invalid signal JSON from {peer_id}"),
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
        }
    }

    hub.unregister(peer_id.as_str(), room.as_str()).await;
    hub.broadcast_room(
        room.as_str(),
        None,
        &SignalMsg::PeerLeft { peer_id },
    )
    .await;
}
