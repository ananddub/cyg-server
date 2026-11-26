//! Non-blocking native UDP transport + Reliable ARQ (`std::net::UdpSocket`) for Godot/Unity/Unreal/C++.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Instant;

use bytemuck::{Pod, Zeroable, bytes_of, try_from_bytes};
use smallvec::SmallVec;

use crate::core::{ClientState, FrameHeader, OPCODE_INPUT};

const OPCODE_ACK: u8 = 6;
const MAX_FRAME: usize = 1200;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AckPacket {
    hdr: FrameHeader,
    ack_seq: u16,
    pad: u16,
    ack_bitfield: u32,
}

struct InFlight {
    seq: u16,
    packet: SmallVec<[u8; 256]>,
    last_sent_ms: u64,
    retries: u8,
}

pub struct UdpTransport {
    socket: UdpSocket,
    remote: SocketAddr,
    start: Instant,
    in_flight: VecDeque<InFlight>,
    rto_ms: u64,
    recv_buf: [u8; MAX_FRAME],
}

impl UdpTransport {
    pub fn connect(addr: &str) -> Result<Self, std::io::Error> {
        let remote = addr
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "invalid address"))?;
        let bind_addr = if remote.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
        let socket = UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(true)?;
        socket.connect(remote)?;
        Ok(Self {
            socket,
            remote,
            start: Instant::now(),
            in_flight: VecDeque::with_capacity(32),
            rto_ms: 80,
            recv_buf: [0u8; MAX_FRAME],
        })
    }

    #[inline]
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    pub fn send_packet(&mut self, pkt: &[u8]) -> Result<(), std::io::Error> {
        if let Some(hdr_bytes) = pkt.get(..8)
            && let Ok(hdr) = try_from_bytes::<FrameHeader>(hdr_bytes)
            && (hdr.flags & 1) != 0
            && hdr.opcode == OPCODE_INPUT
        {
            if self.in_flight.len() >= 64 {
                self.in_flight.pop_front();
            }
            self.in_flight.push_back(InFlight {
                seq: u16::from_le(hdr.seq),
                packet: SmallVec::from_slice(pkt),
                last_sent_ms: self.now_ms(),
                retries: 0,
            });
        }
        self.socket.send(pkt)?;
        Ok(())
    }

    pub fn poll(&mut self, state: &mut ClientState) -> usize {
        let mut count = 0usize;
        let now = self.now_ms();

        loop {
            match self.socket.recv(&mut self.recv_buf) {
                Ok(n) if n > 0 => {
                    let pkt = &self.recv_buf[..n];
                    if pkt.len() >= 16
                        && pkt[0] == OPCODE_ACK
                        && let Ok(ack) = try_from_bytes::<AckPacket>(&pkt[..16])
                    {
                        let ack_seq = u16::from_le(ack.ack_seq);
                        let ack_bits = u32::from_le(ack.ack_bitfield);
                        self.in_flight.retain(|f| {
                            let diff = ack_seq.wrapping_sub(f.seq);
                            if diff == 0 {
                                false
                            } else if diff < 32 {
                                (ack_bits & (1u32 << diff)) == 0
                            } else {
                                true
                            }
                        });
                    } else {
                        if let Some(hdr_bytes) = pkt.get(..8)
                            && let Ok(hdr) = try_from_bytes::<FrameHeader>(hdr_bytes)
                            && (hdr.flags & 1) != 0
                        {
                            let ack = AckPacket {
                                hdr: FrameHeader {
                                    opcode: OPCODE_ACK,
                                    flags: 0,
                                    seq: hdr.seq,
                                    tick: 0,
                                },
                                ack_seq: hdr.seq,
                                pad: 0,
                                ack_bitfield: 0,
                            };
                            let _ = self.socket.send(bytes_of(&ack));
                        }
                        state.feed_packet(pkt);
                        count += 1;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
                Ok(_) => break,
            }
        }

        for f in &mut self.in_flight {
            if now.saturating_sub(f.last_sent_ms) >= self.rto_ms && f.retries < 5 {
                let _ = self.socket.send(&f.packet);
                f.last_sent_ms = now;
                f.retries += 1;
            }
        }

        count
    }

    pub fn remote_addr(&self) -> SocketAddr {
        self.remote
    }
}
