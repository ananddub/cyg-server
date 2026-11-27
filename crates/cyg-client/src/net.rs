//! Non-blocking native UDP transport (`std::net::UdpSocket`) for Godot/Unity/Unreal/C++.
//!
//! Reliability, acknowledgements and fragmentation use the same
//! `engine-webrtc-protocol` code as the server.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Instant;

use bytes::BytesMut;
use engine_webrtc_protocol::{
    FrameFlags, MAX_FRAME, SEND_WINDOW, decode_ack, decode_close, decode_frame, encode_ack,
    fragment_frames,
};

use crate::core::ClientState;

pub struct UdpTransport {
    socket: UdpSocket,
    remote: SocketAddr,
    start: Instant,
    msg_id: u16,
    scratch: BytesMut,
    recv_buf: [u8; 2048],
    /// Reliable packets that arrived ahead of a missing one.
    held_back: BTreeMap<u16, Vec<u8>>,
    /// Next reliable sequence to deliver.
    expected: u16,
    /// Something arrived since [`Self::take_received`].
    received: bool,
    /// The code of a close notice from the server.
    close_notice: Option<u16>,
}

impl UdpTransport {
    pub fn connect(addr: &str) -> Result<Self, std::io::Error> {
        let remote = addr
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "invalid address"))?;
        let bind_addr = if remote.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let socket = UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(true)?;
        socket.connect(remote)?;
        Ok(Self {
            socket,
            remote,
            start: Instant::now(),
            msg_id: 0,
            scratch: BytesMut::with_capacity(MAX_FRAME),
            recv_buf: [0u8; 2048],
            held_back: BTreeMap::new(),
            expected: 1,
            received: false,
            close_notice: None,
        })
    }

    #[inline]
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// Send an encoded frame, fragmenting it when it exceeds the MTU. Reliable
    /// frames are retransmitted by [`Self::poll`] until acknowledged.
    pub fn send_packet(
        &mut self,
        state: &mut ClientState,
        pkt: &[u8],
    ) -> Result<(), std::io::Error> {
        let (hdr, _) = decode_frame(pkt)
            .map_err(|e| std::io::Error::new(ErrorKind::InvalidInput, e.to_string()))?;
        let reliable = hdr.frame_flags().contains(FrameFlags::RELIABLE);
        let now = self.now_ms();

        if pkt.len() <= MAX_FRAME {
            if reliable
                && !state
                    .link
                    .submit(hdr.seq, bytes::Bytes::copy_from_slice(pkt), now)
            {
                // Queued behind the send window; `poll` releases it.
                return Ok(());
            }
            self.socket.send(pkt)?;
            return Ok(());
        }

        self.msg_id = self.msg_id.wrapping_add(1);
        let frames = fragment_frames(
            self.msg_id,
            reliable,
            pkt,
            || {
                if reliable {
                    state.link.next_tx_seq()
                } else {
                    state.next_seq()
                }
            },
            &mut self.scratch,
        )
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidInput, e.to_string()))?;
        for (seq, frame) in frames {
            if !reliable || state.link.submit(seq, frame.clone(), now) {
                self.socket.send(&frame)?;
            }
        }
        Ok(())
    }

    pub fn poll(&mut self, state: &mut ClientState) -> usize {
        let mut count = 0usize;
        let now = self.now_ms();

        loop {
            match self.socket.recv(&mut self.recv_buf) {
                Ok(n) if n > 0 => {
                    let pkt = &self.recv_buf[..n];
                    self.received = true;
                    if let Some(code) = decode_close(pkt) {
                        self.close_notice = Some(code);
                        continue;
                    }
                    if let Some(ack) = decode_ack(pkt) {
                        state.link.on_ack_at(ack.ack_seq, ack.ack_bitfield, now);
                        continue;
                    }
                    let Ok((hdr, _)) = decode_frame(pkt) else {
                        continue;
                    };
                    if hdr.frame_flags().contains(FrameFlags::RELIABLE) {
                        let (is_new, ack) = state.link.on_receive(hdr.seq);
                        let ack_pkt = encode_ack(&ack, &mut self.scratch);
                        let _ = self.socket.send(&ack_pkt);
                        if !is_new {
                            continue;
                        }
                        // State operations must apply in the order they were sent.
                        let ahead = hdr.seq.wrapping_sub(self.expected);
                        if ahead >= SEND_WINDOW * 2 && ahead < u16::MAX / 2 {
                            // The server started a new sequence space.
                            self.held_back.clear();
                            self.expected = hdr.seq;
                        }
                        self.held_back.insert(hdr.seq, pkt.to_vec());
                        while let Some(next) = self.held_back.remove(&self.expected) {
                            self.expected = self.expected.wrapping_add(1);
                            state.feed_datagram(&next, now);
                            count += 1;
                        }
                        continue;
                    }
                    state.feed_datagram(pkt, now);
                    count += 1;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
                Ok(_) => break,
            }
        }

        for packet in state.link.release(now) {
            let _ = self.socket.send(&packet);
        }
        for packet in state.link.retransmit_due(now) {
            let _ = self.socket.send(&packet);
        }

        count
    }

    /// Whether anything arrived since the previous call.
    pub fn take_received(&mut self) -> bool {
        std::mem::take(&mut self.received)
    }

    /// The close code the server sent, if it dropped this connection.
    pub fn take_close_notice(&mut self) -> Option<u16> {
        self.close_notice.take()
    }

    pub fn remote_addr(&self) -> SocketAddr {
        self.remote
    }
}
