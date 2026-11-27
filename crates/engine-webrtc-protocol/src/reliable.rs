//! Reliable datagram ARQ shared by the server and the client core: 32-packet
//! `AckFrame` bitfield, send window, adaptive RTO with backoff, and deduplication.

use std::collections::{BTreeMap, VecDeque};

use bytes::{Bytes, BytesMut};

use crate::congestion::{AimdConfig, AimdController, CongestionReason, CongestionState};
use crate::frames::{AckFrame, FrameHeader, Opcode, decode_frame, encode_frame, is_newer_seq};

/// Largest distance between the oldest unacknowledged packet and the newest one in
/// flight. An `AckFrame` describes `ack_seq` plus 32 earlier packets, so anything
/// further behind could never be acknowledged again.
pub use engine_constants::webrtc::{
    DEFAULT_MAX_RETRIES, MAX_BACKLOG, MAX_BACKOFF_MS, SEND_WINDOW,
};
use engine_constants::webrtc::TIMER_GRANULARITY_MS;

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

/// Ping nonce of automatic heartbeats. A server treats a client that sends them
/// as gone once they stop; other pings carry no such promise.
///
/// Ping nonces `CLOCK_NONCE..CLOCK_NONCE + 0x100_0000` are a client following
/// the server's clock. Their pong carries the server time, and two further bytes
/// in the ping say how many milliseconds behind the client draws.
pub use engine_constants::webrtc::{CLOCK_NONCE, HEARTBEAT_NONCE};

/// Whether a ping nonce is one of [`CLOCK_NONCE`]'s.
pub fn is_clock_nonce(nonce: u32) -> bool {
    nonce & 0xFF00_0000 == CLOCK_NONCE
}

/// The server's notice that it dropped a datagram peer, which has no connection
/// whose close could say so: `[FrameHeader(Leave)][code u16]`. The codes are
/// WebSocket close codes.
pub fn encode_close(code: u16, scratch: &mut BytesMut) -> Bytes {
    encode_frame(Opcode::Leave, 0, 0, 0, &code.to_le_bytes(), scratch)
}

/// Decode a packet produced by [`encode_close`].
pub fn decode_close(packet: &[u8]) -> Option<u16> {
    let (hdr, body) = decode_frame(packet).ok()?;
    if hdr.opcode != Opcode::Leave as u8 {
        return None;
    }
    Some(u16::from_le_bytes(body.get(..2)?.try_into().ok()?))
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
    /// When the timeout was last raised after one expired.
    rto_raised_ms: u64,
    /// AIMD congestion controller (RFC 9002 / Gaffer).
    pub(crate) congestion: AimdController,
}

impl Default for ReliableUdpState {
    fn default() -> Self {
        Self::new()
    }
}

impl ReliableUdpState {
    pub fn new() -> Self {
        Self::with_congestion(AimdConfig::default())
    }

    pub fn with_congestion(config: AimdConfig) -> Self {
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
            rto_raised_ms: 0,
            congestion: AimdController::new(config),
        }
    }

    /// Current adaptive RTO in milliseconds (20 ms to [`MAX_BACKOFF_MS`]).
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
        // The margin covers timer steps, so a steady link is not retransmitted to.
        let margin = (4.0 * self.rttvar_ms).max(TIMER_GRANULARITY_MS);
        let rto = (self.srtt_ms + margin).round() as u64;
        self.rto_ms = rto.clamp(20, MAX_BACKOFF_MS);
    }

    /// Allocate the next outbound reliable sequence number.
    #[inline]
    pub fn next_tx_seq(&mut self) -> u16 {
        self.next_seq = self.next_seq.wrapping_add(1);
        self.next_seq
    }

    fn fits_window(&self, seq: u16) -> bool {
        let max_window = self.congestion.cwnd_packets().min(SEND_WINDOW);
        self.in_flight
            .front()
            .is_none_or(|oldest| seq.wrapping_sub(oldest.seq) < max_window)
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

    /// Process an incoming [`AckFrame`] at `now_ms`, updating adaptive SRTT/RTO and AIMD congestion control.
    /// Returns the round trip in milliseconds if this acknowledgement timed one.
    pub fn on_ack_at(&mut self, ack_seq: u16, ack_bitfield: u32, now_ms: u64) -> Option<f64> {
        let mut rtt_sample = None;
        let mut acked_packets = 0usize;
        let mut last_sent_time = 0u64;
        self.in_flight.retain(|pkt| {
            if is_acked(pkt.seq, ack_seq, ack_bitfield) {
                if pkt.retries == 0 {
                    rtt_sample = Some(now_ms.saturating_sub(pkt.last_sent_ms) as f64);
                }
                acked_packets += 1;
                last_sent_time = pkt.last_sent_ms;
                false
            } else {
                true
            }
        });
        // The clock has millisecond steps.
        let sample = rtt_sample.map(|sample| sample.max(1.0));
        if let Some(sample) = sample {
            self.update_rtt(sample);
        }
        let srtt = self.has_rtt.then_some(self.srtt_ms);
        for _ in 0..acked_packets {
            self.congestion.on_packet_acked(last_sent_time, now_ms, sample, srtt);
        }
        sample
    }

    /// Collect packets whose fixed timeout (`rto_ms`) elapsed without an ACK. A
    /// packet that exhausts `max_retries` is discarded and marks the link broken.
    pub fn collect_retransmits(&mut self, now_ms: u64, rto_ms: u64, max_retries: u8) -> Vec<Bytes> {
        self.retransmit(now_ms, max_retries, |_| rto_ms)
    }

    /// Like [`Self::collect_retransmits`] using the adaptive RTO, doubling the
    /// timeout with every retry up to [`MAX_BACKOFF_MS`].
    ///
    /// A retransmitted packet cannot be timed, so if the timeout is shorter than
    /// the round trip no packet ever would be. When one sent since the last raise
    /// times out, the timeout for later packets is doubled until a round trip is
    /// measured again (RFC 6298, section 5).
    pub fn retransmit_due(&mut self, now_ms: u64) -> Vec<Bytes> {
        let rto = self.rto_ms;
        let ceiling = MAX_BACKOFF_MS.max(rto);
        let timeout = |retries: u8| rto.saturating_mul(1u64 << retries.min(16)).min(ceiling);
        let too_short = self.in_flight.iter().any(|pkt| {
            pkt.retries == 0
                && pkt.last_sent_ms >= self.rto_raised_ms
                && now_ms.saturating_sub(pkt.last_sent_ms) >= timeout(0)
        });
        if too_short {
            self.rto_ms = rto.saturating_mul(2).min(ceiling);
            self.rto_raised_ms = now_ms;
        }
        self.retransmit(now_ms, DEFAULT_MAX_RETRIES, timeout)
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
        if !resend.is_empty() && self.has_rtt {
            self.congestion.on_congestion_event(now_ms, CongestionReason::PacketLoss);
        }
        resend
    }

    /// Reference to the active AIMD congestion controller.
    #[inline]
    pub fn congestion(&self) -> &AimdController {
        &self.congestion
    }

    /// Mutable reference to the active AIMD congestion controller.
    #[inline]
    pub fn congestion_mut(&mut self) -> &mut AimdController {
        &mut self.congestion
    }

    /// Current congestion window in packets.
    #[inline]
    pub fn cwnd(&self) -> f32 {
        self.congestion.cwnd()
    }

    /// Current congestion window clamped to an integer packet count.
    #[inline]
    pub fn cwnd_packets(&self) -> u16 {
        self.congestion.cwnd_packets()
    }

    /// Slow start threshold in packets.
    #[inline]
    pub fn ssthresh(&self) -> f32 {
        self.congestion.ssthresh()
    }

    /// Current congestion state (SlowStart, CongestionAvoidance, or Recovery).
    #[inline]
    pub fn congestion_state(&self) -> CongestionState {
        self.congestion.state()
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

/// A missing packet that has not arrived for this long never will: the sender
/// gives up sooner.
use engine_constants::webrtc::GAP_TIMEOUT_MS;

/// Hands reliable packets on in the order they were sent. Give it each packet
/// once, after [`ReliableUdpState::on_receive`] found it new.
pub struct ReorderBuffer {
    /// Packets that arrived ahead of a missing one.
    held: BTreeMap<u16, Bytes>,
    /// Next sequence to hand on; a sender starts at 1.
    expected: u16,
    /// Since when the next packet has been missing.
    waiting_since: u64,
}

impl Default for ReorderBuffer {
    fn default() -> Self {
        Self {
            held: BTreeMap::new(),
            expected: 1,
            waiting_since: 0,
        }
    }
}

impl ReorderBuffer {
    /// Take packet `seq` and return those that may now be handled, oldest first.
    pub fn push(&mut self, seq: u16, packet: Bytes, now_ms: u64) -> Vec<Bytes> {
        let ahead = seq.wrapping_sub(self.expected);
        // Given up on already.
        if ahead >= u16::MAX / 2 {
            return Vec::new();
        }
        if ahead >= SEND_WINDOW * 2 {
            // The sender is elsewhere in its sequence than we thought.
            self.held.clear();
            self.expected = seq;
        }
        if self.held.is_empty() {
            self.waiting_since = now_ms;
        }
        self.held.insert(seq, packet);
        let mut ready = Vec::new();
        loop {
            while let Some(next) = self.held.remove(&self.expected) {
                self.expected = self.expected.wrapping_add(1);
                self.waiting_since = now_ms;
                ready.push(next);
            }
            // A sender cannot be a whole window past a packet it still means to
            // deliver, nor still be retrying one after this long.
            let hopeless = self.held.len() >= usize::from(SEND_WINDOW)
                || now_ms.saturating_sub(self.waiting_since) >= GAP_TIMEOUT_MS;
            let oldest = self
                .held
                .keys()
                .copied()
                .min_by_key(|held| held.wrapping_sub(self.expected));
            match oldest {
                Some(oldest) if hopeless => self.expected = oldest,
                _ => return ready,
            }
        }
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
