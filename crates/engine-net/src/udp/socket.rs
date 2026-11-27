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

pub const UDP_TOKEN: Token = Token(engine_constants::net::UDP_TOKEN_ID);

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

    /// Best-effort non-blocking batch send (`sendmmsg` single syscall on Linux); returns count of packets sent.
    #[inline]
    pub fn try_send_batch(&self, packets: &[(SocketAddr, &[u8])]) -> usize {
        if packets.is_empty() {
            return 0;
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            const MAX_BATCH: usize = 64;
            let mut total = 0usize;
            let fd = self.socket.as_raw_fd();
            for chunk in packets.chunks(MAX_BATCH) {
                let mut addrs: [libc::sockaddr_storage; MAX_BATCH] =
                    unsafe { std::mem::zeroed() };
                let mut iovs: [libc::iovec; MAX_BATCH] = unsafe { std::mem::zeroed() };
                let mut msgs: [libc::mmsghdr; MAX_BATCH] = unsafe { std::mem::zeroed() };
                for (i, &(addr, data)) in chunk.iter().enumerate() {
                    let addr_len = match addr {
                        SocketAddr::V4(v4) => {
                            let sin = libc::sockaddr_in {
                                sin_family: libc::AF_INET as libc::sa_family_t,
                                sin_port: v4.port().to_be(),
                                sin_addr: libc::in_addr {
                                    s_addr: u32::from_ne_bytes(v4.ip().octets()),
                                },
                                sin_zero: [0; 8],
                            };
                            unsafe {
                                std::ptr::write(
                                    &mut addrs[i] as *mut _ as *mut libc::sockaddr_in,
                                    sin,
                                );
                            }
                            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t
                        }
                        SocketAddr::V6(v6) => {
                            let sin6 = libc::sockaddr_in6 {
                                sin6_family: libc::AF_INET6 as libc::sa_family_t,
                                sin6_port: v6.port().to_be(),
                                sin6_flowinfo: v6.flowinfo(),
                                sin6_addr: libc::in6_addr {
                                    s6_addr: v6.ip().octets(),
                                },
                                sin6_scope_id: v6.scope_id(),
                            };
                            unsafe {
                                std::ptr::write(
                                    &mut addrs[i] as *mut _ as *mut libc::sockaddr_in6,
                                    sin6,
                                );
                            }
                            std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t
                        }
                    };
                    iovs[i] = libc::iovec {
                        iov_base: data.as_ptr() as *mut libc::c_void,
                        iov_len: data.len(),
                    };
                    msgs[i].msg_hdr.msg_name = &mut addrs[i] as *mut _ as *mut libc::c_void;
                    msgs[i].msg_hdr.msg_namelen = addr_len;
                    msgs[i].msg_hdr.msg_iov = &mut iovs[i];
                    msgs[i].msg_hdr.msg_iovlen = 1;
                }
                let ret = unsafe {
                    libc::sendmmsg(fd, msgs.as_mut_ptr(), chunk.len() as libc::c_uint, 0)
                };
                if ret > 0 {
                    total += ret as usize;
                } else {
                    break;
                }
            }
            total
        }
        #[cfg(not(target_os = "linux"))]
        {
            let mut sent = 0;
            for &(addr, data) in packets {
                if matches!(self.try_send_to(addr, data), Ok(Some(_))) {
                    sent += 1;
                }
            }
            sent
        }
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

    pub fn register_readable<S: mio::event::Source + ?Sized>(
        &mut self,
        source: &mut S,
        token: usize,
    ) -> Result<(), NetError> {
        self.poll
            .registry()
            .register(source, Token(token), Interest::READABLE)?;
        Ok(())
    }

    pub fn deregister_source<S: mio::event::Source + ?Sized>(
        &mut self,
        source: &mut S,
    ) -> Result<(), NetError> {
        self.poll.registry().deregister(source)?;
        Ok(())
    }

    /// Poll for events up to `timeout` and invoke `on_event` for each ready token.
    #[inline]
    pub fn poll_tokens<F>(&mut self, timeout: Option<Duration>, mut on_event: F) -> Result<(), NetError>
    where
        F: FnMut(Token, bool, bool),
    {
        match self.poll.poll(&mut self.events, timeout) {
            Ok(()) => {
                for ev in self.events.iter() {
                    on_event(ev.token(), ev.is_readable(), ev.is_writable());
                }
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(()),
            Err(e) => Err(NetError::Io(e)),
        }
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
