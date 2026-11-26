//! Reliable datagram ARQ shared by the server and the client core: 32-packet
//! `AckFrame` bitfield, send window, adaptive RTO with backoff, and deduplication.

use std::collections::VecDeque;

use bytes::{Bytes, BytesMut};

use crate::frames::{AckFrame, FrameHeader, Opcode, decode_frame, encode_frame, is_newer_seq};

/// Largest distance between the oldest unacknowledged packet and the newest one in
/// flight. An `AckFrame` describes `ack_seq` plus 32 earlier packets, so anything
/// further behind could never be acknowledged again.
pub const SEND_WINDOW: u16 = 32;
/// Packets allowed to wait for window space before the link is declared broken.
pub const MAX_BACKLOG: usize = 1024;
/// Ceiling for the exponential retransmission backoff.
pub const MAX_BACKOFF_MS: u64 = 1_000;

/// Retransmissions before the server and client give up on a link (about 6 s).
pub const DEFAULT_MAX_RETRIES: u8 = 10;

/// Encode the wire form of an acknowledgement: `[FrameHeader(Ack)][AckFrame]`.
pub fn encode_ack(ack: &AckFrame, scratch: &mut BytesMut) -> Bytes {
    encode_frame(Opcode::Ack, 0, ack.ack_seq, 0, ack.as_bytes(), scratch)
}

/// Decode a packet produced by [`encode_ack`].
pub fn decode_ack(packet: &[u8]) -> Option<AckFrame> {
    let (hdr, body) = decode_frame(packet).ok()?;
    if hdr.opcode != Opcode::Ack as u8 || packet.len() < FrameHeader::SIZE + AckFrame::SIZE {
        return None;
    }
    AckFrame::from_bytes(body).ok()
}

#[derive(Debug, Clone)]
struct InFlight {
    seq: u16,
    packet: Bytes,
    last_sent_ms: u64,
    retries: u8,
}

/// Per-link reliability state: one reliable sequence space in each direction.
pub struct ReliableUdpState {
    next_seq: u16,
    in_flight: VecDeque<InFlight>,
    backlog: VecDeque<(u16, Bytes)>,
    broken: bool,
    has_remote: bool,
    remote_seq: u16,
    recv_bitfield: u32,
    srtt_ms: f64,
    rttvar_ms: f64,
    has_rtt: bool,
    rto_ms: u64,
}

impl Default for ReliableUdpState {
    fn default() -> Self {
        Self::new()
    }
}

impl ReliableUdpState {
    pub fn new() -> Self {
        Self {
            next_seq: 0,
            in_flight: VecDeque::with_capacity(32),
            backlog: VecDeque::new(),
            broken: false,
            has_remote: false,
            remote_seq: 0,
            recv_bitfield: 0,
            srtt_ms: 50.0,
            rttvar_ms: 25.0,
            has_rtt: false,
            rto_ms: 50,
        }
    }

    /// Current adaptive RTO in milliseconds (clamped to 20..=250 ms).
    #[inline]
    pub fn rto_ms(&self) -> u64 {
        self.rto_ms
    }

    /// Smoothed round-trip time (SRTT) in milliseconds.
    #[inline]
    pub fn srtt_ms(&self) -> f64 {
        self.srtt_ms
    }

    /// RTT variance (jitter estimate) in milliseconds.
    #[inline]
    pub fn rttvar_ms(&self) -> f64 {
        self.rttvar_ms
    }

    /// `true` once a reliable packet could not be delivered. The stream now has a
    /// hole that cannot be repaired, so the owner should drop the connection.
    #[inline]
    pub fn is_broken(&self) -> bool {
        self.broken
    }

    fn update_rtt(&mut self, sample_ms: f64) {
        if !self.has_rtt {
            self.srtt_ms = sample_ms;
            self.rttvar_ms = sample_ms / 2.0;
            self.has_rtt = true;
        } else {
            let err = (sample_ms - self.srtt_ms).abs();
            self.rttvar_ms = 0.75 * self.rttvar_ms + 0.25 * err;
            self.srtt_ms = 0.875 * self.srtt_ms + 0.125 * sample_ms;
        }
        let rto = (self.srtt_ms + 4.0 * self.rttvar_ms).round() as u64;
        self.rto_ms = rto.clamp(20, 250);
    }

    /// Allocate the next outbound reliable sequence number.
    #[inline]
    pub fn next_tx_seq(&mut self) -> u16 {
        self.next_seq = self.next_seq.wrapping_add(1);
        self.next_seq
    }

    fn fits_window(&self, seq: u16) -> bool {
        self.in_flight
            .front()
            .is_none_or(|oldest| seq.wrapping_sub(oldest.seq) < SEND_WINDOW)
    }

    /// Hand over an encoded reliable packet. Returns `true` when it should be put on
    /// the wire now; otherwise it waits for window space (see [`Self::release`]).
    pub fn submit(&mut self, seq: u16, packet: Bytes, now_ms: u64) -> bool {
        if self.backlog.is_empty() && self.fits_window(seq) {
            self.track_sent(seq, packet, now_ms);
            return true;
        }
        if self.backlog.len() >= MAX_BACKLOG {
            self.broken = true;
        } else {
            self.backlog.push_back((seq, packet));
        }
        false
    }

    /// Move queued packets into the window after acknowledgements; send each one.
    pub fn release(&mut self, now_ms: u64) -> Vec<Bytes> {
        let mut ready = Vec::new();
        while let Some(&(seq, _)) = self.backlog.front() {
            if !self.fits_window(seq) {
                break;
            }
            if let Some((seq, packet)) = self.backlog.pop_front() {
                ready.push(packet.clone());
                self.track_sent(seq, packet, now_ms);
            }
        }
        ready
    }

    /// Track a packet that has just been sent for retransmission until acknowledged.
    pub fn track_sent(&mut self, seq: u16, packet: Bytes, now_ms: u64) {
        if self.in_flight.len() >= 256 {
            self.in_flight.pop_front();
            self.broken = true;
        }
        self.in_flight.push_back(InFlight {
            seq,
            packet,
            last_sent_ms: now_ms,
            retries: 0,
        });
    }

    /// Process an incoming [`AckFrame`] (`ack_seq` + 32-bit `ack_bitfield`), clearing acknowledged packets.
    pub fn on_ack(&mut self, ack_seq: u16, ack_bitfield: u32) {
        self.in_flight
            .retain(|pkt| !is_acked(pkt.seq, ack_seq, ack_bitfield));
    }

    /// Process an incoming [`AckFrame`] at `now_ms`, updating adaptive SRTT/RTO from first-transmission ACKs.
    pub fn on_ack_at(&mut self, ack_seq: u16, ack_bitfield: u32, now_ms: u64) {
        let mut rtt_sample = None;
        self.in_flight.retain(|pkt| {
            if is_acked(pkt.seq, ack_seq, ack_bitfield) {
                if pkt.retries == 0 {
                    rtt_sample = Some(now_ms.saturating_sub(pkt.last_sent_ms) as f64);
                }
                false
            } else {
                true
            }
        });
        if let Some(sample) = rtt_sample {
            self.update_rtt(sample.max(1.0));
        }
    }

    /// Collect packets whose fixed timeout (`rto_ms`) elapsed without an ACK. A
    /// packet that exhausts `max_retries` is discarded and marks the link broken.
    pub fn collect_retransmits(&mut self, now_ms: u64, rto_ms: u64, max_retries: u8) -> Vec<Bytes> {
        self.retransmit(now_ms, max_retries, |_| rto_ms)
    }

    /// Like [`Self::collect_retransmits`] using the adaptive RTO, doubling the
    /// timeout with every retry up to [`MAX_BACKOFF_MS`].
    pub fn retransmit_due(&mut self, now_ms: u64) -> Vec<Bytes> {
        let rto = self.rto_ms;
        let ceiling = MAX_BACKOFF_MS.max(rto);
        self.retransmit(now_ms, DEFAULT_MAX_RETRIES, |retries| {
            rto.saturating_mul(1u64 << retries.min(16)).min(ceiling)
        })
    }

    fn retransmit(
        &mut self,
        now_ms: u64,
        max_retries: u8,
        timeout_for: impl Fn(u8) -> u64,
    ) -> Vec<Bytes> {
        let mut resend = Vec::new();
        let mut gave_up = false;
        self.in_flight.retain_mut(|pkt| {
            if now_ms.saturating_sub(pkt.last_sent_ms) >= timeout_for(pkt.retries) {
                if pkt.retries >= max_retries {
                    gave_up = true;
                    return false;
                }
                pkt.retries += 1;
                pkt.last_sent_ms = now_ms;
                resend.push(pkt.packet.clone());
            }
            true
        });
        self.broken |= gave_up;
        resend
    }

    /// Record an inbound reliable `seq`. Returns `(is_new, ack_frame_to_send)`.
    pub fn on_receive(&mut self, seq: u16) -> (bool, AckFrame) {
        let is_new = if !self.has_remote {
            self.has_remote = true;
            self.remote_seq = seq;
            self.recv_bitfield = 0;
            true
        } else if seq == self.remote_seq {
            false
        } else if is_newer_seq(seq, self.remote_seq) {
            let shift = u32::from(seq.wrapping_sub(self.remote_seq));
            // Bit `n - 1` records `remote_seq - n`; the old head moves to `shift - 1`.
            self.recv_bitfield = if shift <= 32 {
                self.recv_bitfield.checked_shl(shift).unwrap_or(0) | (1u32 << (shift - 1))
            } else {
                0
            };
            self.remote_seq = seq;
            true
        } else {
            let diff = self.remote_seq.wrapping_sub(seq);
            if (1..=32).contains(&diff) {
                let bit = 1u32 << (diff - 1);
                let fresh = (self.recv_bitfield & bit) == 0;
                self.recv_bitfield |= bit;
                fresh
            } else {
                false
            }
        };

        (is_new, AckFrame::new(0, self.remote_seq, self.recv_bitfield))
    }

    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    pub fn backlog_count(&self) -> usize {
        self.backlog.len()
    }
}

#[inline]
fn is_acked(seq: u16, ack_seq: u16, bitfield: u32) -> bool {
    if seq == ack_seq {
        return true;
    }
    if is_newer_seq(ack_seq, seq) {
        let diff = ack_seq.wrapping_sub(seq);
        if (1..=32).contains(&diff) {
            return (bitfield & (1u32 << (diff - 1))) != 0;
        }
    }
    false
}
