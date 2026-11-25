//! High-throughput non-blocking `mio` UDP transport with `SO_REUSEPORT` per-core sharding.

use std::io::{ErrorKind, IoSliceMut};
use std::net::SocketAddr;
use std::time::Duration;

use mio::net::UdpSocket as MioUdpSocket;
use mio::{Events, Interest, Poll, Token};
pub use quinn_udp::RecvMeta;
use quinn_udp::{Transmit, UdpSockRef, UdpSocketState};
use socket2::{Domain, Protocol, Socket, Type};

use crate::error::NetError;

pub const UDP_TOKEN: Token = Token(0);

pub struct MioUdpTransport {
    socket: MioUdpSocket,
    local_addr: SocketAddr,
    udp_state: UdpSocketState,
}

impl MioUdpTransport {
    /// Bind a non-blocking `mio` UDP socket with `SO_REUSEPORT` (Unix) for per-core sharding.
    pub fn bind(
        addr: SocketAddr,
        recv_buf_bytes: usize,
        send_buf_bytes: usize,
        reuse_port: bool,
    ) -> Result<Self, NetError> {
        let domain = if addr.is_ipv4() {
            Domain::IPV4
        } else {
            Domain::IPV6
        };
        let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        #[cfg(unix)]
        if reuse_port {
            sock.set_reuse_port(true)?;
        }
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
        let udp_state = UdpSocketState::new((&std_sock).into())?;
        let socket = MioUdpSocket::from_std(std_sock);

        Ok(Self {
            socket,
            local_addr,
            udp_state,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn socket_mut(&mut self) -> &mut MioUdpSocket {
        &mut self.socket
    }

    /// Non-blocking receive; returns `Ok(None)` when `WouldBlock`.
    #[inline]
    pub fn try_recv_from(&self, buf: &mut [u8]) -> Result<Option<(usize, SocketAddr)>, NetError> {
        match self.socket.recv_from(buf) {
            Ok((n, addr)) => Ok(Some((n, addr))),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(NetError::Io(e)),
        }
    }

    /// Non-blocking send; returns `Ok(None)` when `WouldBlock`.
    #[inline]
    pub fn try_send_to(&self, target: SocketAddr, bytes: &[u8]) -> Result<Option<usize>, NetError> {
        match self.socket.send_to(bytes, target) {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(NetError::Io(e)),
        }
    }

    /// Non-blocking batch receive via `quinn-udp` (`recvmmsg` + GRO on Unix); returns `Ok(0)` on `WouldBlock`.
    #[inline]
    pub fn try_recv_batch(
        &self,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Result<usize, NetError> {
        match self
            .udp_state
            .recv(UdpSockRef::from(&self.socket), bufs, meta)
        {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(NetError::Io(e)),
        }
    }

    /// Non-blocking send with optional UDP GSO segmentation via `quinn-udp`; returns `Ok(false)` on `WouldBlock`.
    #[inline]
    pub fn try_send_gso(
        &self,
        target: SocketAddr,
        bytes: &[u8],
        segment_size: Option<usize>,
    ) -> Result<bool, NetError> {
        let transmit = Transmit {
            destination: target,
            ecn: None,
            contents: bytes,
            segment_size,
            src_ip: None,
        };
        match self.udp_state.send(UdpSockRef::from(&self.socket), &transmit) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(NetError::Io(e)),
        }
    }

    /// Best-effort non-blocking batch send; returns count of packets sent.
    #[inline]
    pub fn try_send_batch(&self, packets: &[(SocketAddr, &[u8])]) -> usize {
        let mut sent = 0;
        for &(addr, data) in packets {
            if matches!(self.try_send_to(addr, data), Ok(Some(_))) {
                sent += 1;
            }
        }
        sent
    }
}

/// Thin `mio::Poll` wrapper for a single pinned hot-UDP thread.
pub struct MioPoller {
    poll: Poll,
    events: Events,
}

impl MioPoller {
    pub fn new(capacity: usize) -> Result<Self, NetError> {
        Ok(Self {
            poll: Poll::new()?,
            events: Events::with_capacity(capacity.max(16)),
        })
    }

    pub fn register_udp(&mut self, udp: &mut MioUdpTransport) -> Result<(), NetError> {
        self.poll
            .registry()
            .register(udp.socket_mut(), UDP_TOKEN, Interest::READABLE)?;
        Ok(())
    }

    /// Poll for UDP readability up to `timeout`; returns `true` if `UDP_TOKEN` is ready.
    #[inline]
    pub fn poll_readable(&mut self, timeout: Option<Duration>) -> Result<bool, NetError> {
        match self.poll.poll(&mut self.events, timeout) {
            Ok(()) => Ok(self.events.iter().any(|ev| ev.token() == UDP_TOKEN && ev.is_readable())),
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(false),
            Err(e) => Err(NetError::Io(e)),
        }
    }
}
