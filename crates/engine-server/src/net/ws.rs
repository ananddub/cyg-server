use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, InputMsg, PeerId, SimCommand, Via};
use engine_manager::RoomRegistry;
use engine_net::WsPeer;
use engine_webrtc_protocol::{Opcode, decode_frame};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::info;

use super::pump::WsPeers;

static WS_CONN_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct WsUpgradeState {
    bus: Arc<Bus>,
    rooms: Arc<RoomRegistry>,
    ws_peers: WsPeers,
    cancel: CancellationToken,
}

#[derive(Deserialize)]
pub struct WsQuery {
    #[serde(rename = "seatToken")]
    pub seat_token: Option<String>,
}

#[inline]
fn forward_ws_bytes(bus: &Bus, player_id: i64, raw: &[u8]) {
    if raw.is_empty() {
        return;
    }
    if let Ok((hdr, body)) = decode_frame(raw)
        && matches!(hdr.opcode(), Ok(Opcode::Input))
    {
        let mut payload = [0u8; 20];
        let copy_len = body.len().min(20);
        payload[..copy_len].copy_from_slice(&body[..copy_len]);
        bus.inputs.push(InputMsg {
            player_id,
            seq: hdr.seq,
            payload,
            arrival_ns: mono_ns(),
            via: Via::Browser,
        });
        return;
    }
    // Direct binary / Colyseus-style 0x02 message input without FrameHeader
    let mut payload = [0u8; 20];
    let copy_len = raw.len().min(20);
    payload[..copy_len].copy_from_slice(&raw[..copy_len]);
    bus.inputs.push(InputMsg {
        player_id,
        seq: 0,
        payload,
        arrival_ns: mono_ns(),
        via: Via::Browser,
    });
}

async fn handle_ws_upgrade(
    ws: WebSocketUpgrade,
    Path(room): Path<String>,
    Query(query): Query<WsQuery>,
    State(st): State<WsUpgradeState>,
) -> impl IntoResponse {
    let now_ms = mono_ns() / 1_000_000;
    if let Some(ref token) = query.seat_token {
        match st.rooms.consume_seat_ticket(token, now_ms) {
            Ok(ticket_room) if ticket_room.as_str() == room => {}
            _ => return (StatusCode::UNAUTHORIZED, "invalid or expired seatToken").into_response(),
        }
    }
    ws.on_upgrade(move |socket| handle_axum_ws(socket, room, st))
        .into_response()
}

async fn handle_axum_ws(mut socket: WebSocket, room: String, st: WsUpgradeState) {
    let conn_id = WS_CONN_SEQ.fetch_add(1, Ordering::Relaxed);
    let peer_id = PeerId::from(format!("ws_{conn_id}"));
    let (reply_tx, reply_rx) = oneshot::channel();
    if st
        .bus
        .commands
        .tx
        .try_send(SimCommand::BindPeer {
            peer_id: peer_id.clone(),
            room: room.clone().into(),
            reply: reply_tx,
        })
        .is_err()
    {
        return;
    }
    let Ok(pid) = reply_rx.await else {
        return;
    };
    if pid < 0 {
        return;
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel(128);
    let _ = st.ws_peers.upsert_async(peer_id.clone(), tx).await;
    info!(%peer_id, %room, pid, "WebSocket (/ws/{room}) client connected");

    loop {
        tokio::select! {
            _ = st.cancel.cancelled() => break,
            outbound = rx.recv() => {
                let Some(bytes) = outbound else { break; };
                if socket.send(WsMessage::Binary(bytes)).await.is_err() {
                    break;
                }
            }
            inbound = socket.recv() => {
                match inbound {
                    Some(Ok(WsMessage::Binary(bytes))) => forward_ws_bytes(&st.bus, pid, &bytes),
                    Some(Ok(WsMessage::Text(text))) => forward_ws_bytes(&st.bus, pid, text.as_bytes()),
                    Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
                    _ => break,
                }
            }
        }
    }

    info!(%peer_id, %room, pid, "WebSocket (/ws/{room}) client disconnected");
    let _ = st.ws_peers.remove_async(&peer_id).await;
    let _ = st.bus.commands.tx.try_send(SimCommand::DropPeer { peer_id });
}

/// Unified HTTP-port WebSocket route: `GET /ws/{room}?seatToken=...`.
pub(crate) fn ws_upgrade_router(
    bus: Arc<Bus>,
    rooms: Arc<RoomRegistry>,
    ws_peers: WsPeers,
    cancel: CancellationToken,
) -> Router {
    Router::new()
        .route("/ws/{room}", get(handle_ws_upgrade))
        .with_state(WsUpgradeState {
            bus,
            rooms,
            ws_peers,
            cancel,
        })
}

/// Spawn the dedicated WebSocket game transport accept loop (`port + 1`) with graceful shutdown.
pub(crate) fn spawn_ws_bridge(
    listener: TcpListener,
    bus: Arc<Bus>,
    ws_peers: WsPeers,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = cancel.cancelled() => break,
                res = listener.accept() => res,
            };
            let Ok((stream, remote)) = accepted else {
                break;
            };
            let bus = bus.clone();
            let peers = ws_peers.clone();
            let peer_cancel = cancel.clone();
            let conn_id = WS_CONN_SEQ.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(async move {
                let Ok(mut ws) = WsPeer::accept(stream).await else {
                    return;
                };
                let peer_id = PeerId::from(format!("ws_{conn_id}"));
                let (reply_tx, reply_rx) = oneshot::channel();
                if bus
                    .commands
                    .tx
                    .try_send(SimCommand::BindPeer {
                        peer_id: peer_id.clone(),
                        room: "default".into(),
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                let Ok(pid) = reply_rx.await else {
                    return;
                };
                let (tx, mut rx) = tokio::sync::mpsc::channel(128);
                let _ = peers.upsert_async(peer_id.clone(), tx).await;
                info!(%peer_id, %remote, pid, "WebSocket game client connected");
                loop {
                    tokio::select! {
                        _ = peer_cancel.cancelled() => break,
                        outbound = rx.recv() => {
                            let Some(bytes) = outbound else { break; };
                            if ws.send_binary(bytes).await.is_err() {
                                break;
                            }
                        }
                        inbound = ws.recv_binary() => {
                            match inbound {
                                Some(Ok(bytes)) => forward_ws_bytes(&bus, pid, &bytes),
                                _ => break,
                            }
                        }
                    }
                }
                info!(%peer_id, pid, "WebSocket game client disconnected");
                let _ = peers.remove_async(&peer_id).await;
                let _ = bus.commands.tx.try_send(SimCommand::DropPeer { peer_id });
            });
        }
    });
}
