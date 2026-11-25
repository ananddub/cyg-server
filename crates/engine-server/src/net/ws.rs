use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use engine_bus::{Bus, PeerId, SimCommand, Via};
use engine_net::WsPeer;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::info;

use super::pump::{WsPeers, push_decoded_input};

/// Spawn the WebSocket game transport accept loop with graceful `CancellationToken` shutdown.
pub(crate) fn spawn_ws_bridge(
    listener: TcpListener,
    bus: Arc<Bus>,
    ws_peers: WsPeers,
    cancel: CancellationToken,
) {
    let ws_seq = Arc::new(AtomicU64::new(1));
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
            let conn_id = ws_seq.fetch_add(1, Ordering::Relaxed);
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
                                Some(Ok(bytes)) => push_decoded_input(&bus, pid, Via::Browser, &bytes),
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
