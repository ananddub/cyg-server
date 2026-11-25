//! Async WebSocket binary transport lane (`tokio-tungstenite`) for Godot/Unity/browser clients.

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

use crate::error::NetError;

pub struct WsPeer<S = TcpStream> {
    stream: WebSocketStream<S>,
}

impl WsPeer<TcpStream> {
    pub async fn accept(tcp: TcpStream) -> Result<Self, NetError> {
        let _ = tcp.set_nodelay(true);
        let stream = accept_async(tcp).await?;
        Ok(Self { stream })
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> WsPeer<S> {
    pub fn from_stream(stream: WebSocketStream<S>) -> Self {
        Self { stream }
    }

    pub async fn send_binary(&mut self, data: Bytes) -> Result<(), NetError> {
        self.stream.send(Message::Binary(data)).await?;
        Ok(())
    }

    pub async fn recv_binary(&mut self) -> Option<Result<Bytes, NetError>> {
        while let Some(msg) = self.stream.next().await {
            match msg {
                Ok(Message::Binary(b)) => return Some(Ok(b)),
                Ok(Message::Close(_)) => return None,
                Ok(_) => continue,
                Err(e) => return Some(Err(NetError::WebSocket(e))),
            }
        }
        None
    }
}
