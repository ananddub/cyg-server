//! High-throughput non-blocking UDP socket configured via `socket2` + `tokio::net::UdpSocket`.

use std::net::SocketAddr;

use bytes::{Bytes, BytesMut};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

use crate::error::NetError;

pub struct UdpTransport {
    socket: UdpSocket,
    local_addr: SocketAddr,
}

impl UdpTransport {
    /// Bind a non-blocking UDP socket with OS recv/send buffer sizing.
    pub fn bind(addr: SocketAddr, recv_buf_bytes: usize, send_buf_bytes: usize) -> Result<Self, NetError> {
        let domain = if addr.is_ipv4() {
            Domain::IPV4
        } else {
            Domain::IPV6
        };
        let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        sock.set_nonblocking(true)?;
        if recv_buf_bytes > 0 {
            let _ = sock.set_recv_buffer_size(recv_buf_bytes);
        }
        if send_buf_bytes > 0 {
            let _ = sock.set_send_buffer_size(send_buf_bytes);
        }
        sock.bind(&addr.into())?;

        let std_sock: std::net::UdpSocket = sock.into();
        let local_addr = std_sock.local_addr()?;
        let socket = UdpSocket::from_std(std_sock)?;

        Ok(Self { socket, local_addr })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub async fn send_to(&self, target: SocketAddr, bytes: &[u8]) -> Result<usize, NetError> {
        Ok(self.socket.send_to(bytes, target).await?)
    }

    pub async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr), NetError> {
        Ok(self.socket.recv_from(buf).await?)
    }

    /// Receive directly into a `BytesMut` scratch buffer and freeze as zero-copy `Bytes`.
    pub async fn recv_bytes(&self, scratch: &mut BytesMut, max_len: usize) -> Result<(Bytes, SocketAddr), NetError> {
        scratch.clear();
        scratch.resize(max_len, 0);
        let (n, addr) = self.socket.recv_from(&mut scratch[..]).await?;
        scratch.truncate(n);
        Ok((scratch.split().freeze(), addr))
    }

    /// Best-effort non-blocking batch send; returns count of packets successfully queued.
    pub fn try_send_batch(&self, packets: &[(SocketAddr, &[u8])]) -> usize {
        let mut sent = 0;
        for &(addr, data) in packets {
            if self.socket.try_send_to(data, addr).is_ok() {
                sent += 1;
            }
        }
        sent
    }
}
