//! Non-blocking native UDP transport (`std::net::UdpSocket`) for Godot/Unity/Unreal/C++.
//!
//! Reliability, acknowledgements and fragmentation use the same
//! `engine-webrtc-protocol` code as the server.

use std::borrow::Cow;
use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use engine_webrtc_protocol::secure::{ClientHandshake, Credential, SECURE_WELCOME, SecureLink};
use engine_webrtc_protocol::{
    FrameFlags, MAX_FRAME, ReorderBuffer, decode_ack, decode_close, decode_frame, encode_ack,
    fragment_frames,
};

use crate::core::ClientState;

/// How often an unanswered encrypted handshake is sent again.
const HELLO_INTERVAL_MS: u64 = 250;
/// Frames kept while the handshake is unanswered.
const MAX_QUEUED: usize = 256;

/// How far an encrypted connection has come.
enum Encryption {
    Greeting {
        handshake: ClientHandshake,
        sent_ms: u64,
        queued: Vec<Vec<u8>>,
    },
    Established(Box<SecureLink>),
}

pub struct UdpTransport {
    socket: UdpSocket,
    remote: SocketAddr,
    start: Instant,
    msg_id: u16,
    scratch: BytesMut,
    recv_buf: Vec<u8>,
    /// State operations must apply in the order they were sent.
    reorder: ReorderBuffer,
    /// Something arrived since [`Self::take_received`].
    received: bool,
    /// The code of a close notice from the server.
    close_notice: Option<u16>,
    /// `None` on a plain connection.
    encryption: Option<Encryption>,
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
            recv_buf: vec![0u8; 2048],
            reorder: ReorderBuffer::default(),
            received: false,
            close_notice: None,
            encryption: None,
        })
    }

    /// [`Self::connect`], encrypted with a matchmaking `udpCredential`. Frames
    /// are held until the server has answered, so call [`Self::poll`] to get
    /// there.
    pub fn connect_secure(addr: &str, credential: &str) -> Result<Self, std::io::Error> {
        let handshake = Credential::parse(credential)
            .and_then(|c| ClientHandshake::new(&c))
            .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "invalid credential"))?;
        let mut transport = Self::connect(addr)?;
        // Not an error: it is sent again until answered.
        let _ = transport.socket.send(handshake.hello());
        transport.encryption = Some(Encryption::Greeting {
            handshake,
            sent_ms: 0,
            queued: Vec::new(),
        });
        Ok(transport)
    }

    /// Put one datagram on the wire, sealed if the connection is encrypted.
    fn transmit(&mut self, frame: &[u8]) -> Result<(), std::io::Error> {
        match &mut self.encryption {
            None => {
                self.socket.send(frame)?;
            }
            Some(Encryption::Greeting { queued, .. }) => {
                if queued.len() >= MAX_QUEUED {
                    return Err(ErrorKind::WouldBlock.into());
                }
                queued.push(frame.to_vec());
            }
            Some(Encryption::Established(link)) => {
                let packet = link
                    .seal(frame)
                    .ok_or_else(|| std::io::Error::other("connection used up"))?;
                self.socket.send(&packet)?;
            }
        }
        Ok(())
    }

    fn is_greeting(&self) -> bool {
        matches!(self.encryption, Some(Encryption::Greeting { .. }))
    }

    /// The frame inside a received datagram; `None` if there is none for the
    /// caller. An encrypted connection believes only what it can authenticate.
    fn unwrap<'a>(&mut self, packet: &'a [u8]) -> Option<Cow<'a, [u8]>> {
        match &mut self.encryption {
            None => Some(Cow::Borrowed(packet)),
            Some(Encryption::Established(link)) => link.open(packet).map(Cow::Owned),
            Some(Encryption::Greeting {
                handshake, queued, ..
            }) => {
                if packet.first() != Some(&SECURE_WELCOME) {
                    return None;
                }
                let link = handshake.finish(packet)?;
                let queued = std::mem::take(queued);
                self.encryption = Some(Encryption::Established(Box::new(link)));
                self.received = true;
                for frame in queued {
                    let _ = self.transmit(&frame);
                }
                None
            }
        }
    }

    /// Send the hello again if it is still unanswered.
    fn greet(&mut self, now: u64) {
        if let Some(Encryption::Greeting {
            handshake, sent_ms, ..
        }) = &mut self.encryption
            && now.saturating_sub(*sent_ms) >= HELLO_INTERVAL_MS
        {
            *sent_ms = now;
            let _ = self.socket.send(handshake.hello());
        }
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
            self.transmit(pkt)?;
            return Ok(());
        }

        self.msg_id = self.msg_id.wrapping_add(1);
        // The first fragment takes the message's own number: the receiver hands
        // reliable packets on in order and would wait for a number never sent.
        let mut own = Some(hdr.seq);
        let frames = fragment_frames(
            self.msg_id,
            reliable,
            pkt,
            || {
                if reliable {
                    own.take().unwrap_or_else(|| state.link.next_tx_seq())
                } else {
                    state.next_seq()
                }
            },
            &mut self.scratch,
        )
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidInput, e.to_string()))?;
        for (seq, frame) in frames {
            if !reliable || state.link.submit(seq, frame.clone(), now) {
                self.transmit(&frame)?;
            }
        }
        Ok(())
    }

    /// Handle one authenticated frame; how many payloads reached `state`.
    fn on_frame(&mut self, state: &mut ClientState, pkt: &[u8], now: u64) -> usize {
        self.received = true;
        if let Some(code) = decode_close(pkt) {
            self.close_notice = Some(code);
            return 0;
        }
        if let Some(ack) = decode_ack(pkt) {
            state.link.on_ack_at(ack.ack_seq, ack.ack_bitfield, now);
            return 0;
        }
        let Ok((hdr, _)) = decode_frame(pkt) else {
            return 0;
        };
        if hdr.frame_flags().contains(FrameFlags::RELIABLE) {
            let (is_new, ack) = state.link.on_receive(hdr.seq);
            let ack_pkt = encode_ack(&ack, &mut self.scratch);
            let _ = self.transmit(&ack_pkt);
            if !is_new {
                return 0;
            }
            let mut count = 0;
            for next in self.reorder.push(hdr.seq, Bytes::copy_from_slice(pkt), now) {
                state.feed_datagram(&next, now);
                count += 1;
            }
            return count;
        }
        state.feed_datagram(pkt, now);
        1
    }

    pub fn poll(&mut self, state: &mut ClientState) -> usize {
        let mut count = 0usize;
        let now = self.now_ms();

        // Taken out so a received frame can be borrowed in place while `self` is used.
        let mut buf = std::mem::take(&mut self.recv_buf);
        loop {
            match self.socket.recv(&mut buf) {
                Ok(n) if n > 0 => {
                    let Some(frame) = self.unwrap(&buf[..n]) else {
                        continue;
                    };
                    count += self.on_frame(state, &frame, now);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
                Ok(_) => break,
            }
        }
        self.recv_buf = buf;

        self.greet(now);
        // Nothing has been sent while greeting, so nothing is overdue.
        if !self.is_greeting() {
            for packet in state.link.release(now) {
                let _ = self.transmit(&packet);
            }
            for packet in state.link.retransmit_due(now) {
                let _ = self.transmit(&packet);
            }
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
