//! Outgoing frames.

use cyg_wire::WriteExt;
use engine_webrtc_protocol::FrameFlags;
use smallvec::SmallVec;

use super::ClientState;
use super::protocol::*;

/// The 8-byte frame header: `[opcode][flags][seq u16][tick u32]`, little-endian.
pub(crate) fn header_bytes(opcode: u8, flags: u8, seq: u16, tick: u32) -> [u8; 8] {
    let mut h = [0u8; 8];
    let mut w = &mut h[..];
    w.put_num(opcode);
    w.put_num(flags);
    w.put_num(seq);
    w.put_num(tick);
    h
}

fn nonce_bytes(nonce: u32) -> [u8; 4] {
    let mut b = [0u8; 4];
    (&mut b[..]).put_num(nonce);
    b
}

impl ClientState {
    pub(crate) fn next_seq(&mut self) -> u16 {
        let s = self.seq;
        self.seq = self.seq.wrapping_add(1).max(1);
        s
    }

    pub fn encode_frame(
        opcode: u8,
        flags: u8,
        seq: u16,
        tick: u32,
        payload: &[u8],
    ) -> SmallVec<[u8; 256]> {
        let mut out = SmallVec::with_capacity(8 + payload.len());
        out.extend_from_slice(&header_bytes(opcode, flags, seq, tick));
        out.extend_from_slice(payload);
        out
    }

    pub fn encode_input(
        &mut self,
        reliable: bool,
        tick: u32,
        payload: &[u8],
    ) -> SmallVec<[u8; 256]> {
        // Reliable frames use their own sequence space so acknowledgements stay dense.
        let seq = if reliable {
            self.link.next_tx_seq()
        } else {
            self.next_seq()
        };
        // `TAG_INPUT` keeps an input whose first byte is `TAG_MESSAGE` from reading as a message.
        let mut tagged = SmallVec::<[u8; 256]>::with_capacity(1 + payload.len());
        tagged.push(TAG_INPUT);
        tagged.extend_from_slice(payload);
        Self::encode_frame(OPCODE_INPUT, u8::from(reliable), seq, tick, &tagged)
    }

    /// Encode the join handshake carrying a matchmaking seat token.
    pub fn encode_join(&mut self, seat_token: &str) -> SmallVec<[u8; 256]> {
        let seq = self.link.next_tx_seq();
        Self::encode_frame(
            OPCODE_JOIN,
            FrameFlags::RELIABLE.bits(),
            seq,
            0,
            seat_token.as_bytes(),
        )
    }

    /// Latency probe answered with [`ClientEvent::Pong`].
    pub fn encode_ping(&mut self, nonce: u32) -> SmallVec<[u8; 256]> {
        let seq = self.next_seq();
        Self::encode_frame(OPCODE_PING, 0, seq, 0, &nonce_bytes(nonce))
    }

    /// A clock ping that also reports how far behind this client draws.
    pub(super) fn encode_view_ping(&mut self, nonce: u32, delay_ms: u16) -> SmallVec<[u8; 256]> {
        let mut body = [0u8; 6];
        let mut w = &mut body[..];
        w.put_num(nonce);
        w.put_num(delay_ms);
        let seq = self.next_seq();
        Self::encode_frame(OPCODE_PING, 0, seq, 0, &body)
    }

    /// Tell the server this is a deliberate departure.
    pub fn encode_leave(&mut self) -> SmallVec<[u8; 256]> {
        let seq = self.link.next_tx_seq();
        Self::encode_frame(OPCODE_LEAVE, FrameFlags::RELIABLE.bits(), seq, 0, &[])
    }

    pub fn encode_voice(&mut self, opus_payload: &[u8]) -> SmallVec<[u8; 256]> {
        let seq = self.next_seq();
        Self::encode_frame(OPCODE_VOICE, 0, seq, 0, opus_payload)
    }

    pub fn encode_message(&mut self, kind: &str, payload: &[u8]) -> SmallVec<[u8; 256]> {
        let k = kind.as_bytes();
        let k_len = k.len().min(u16::MAX as usize) as u16;
        let seq = self.link.next_tx_seq();
        let mut out = SmallVec::with_capacity(11 + k_len as usize + payload.len());
        out.extend_from_slice(&header_bytes(OPCODE_INPUT, 1, seq, 0));
        out.push(TAG_MESSAGE);
        out.extend_from_slice(&{
            let mut len = [0u8; 2];
            (&mut len[..]).put_num(k_len);
            len
        });
        out.extend_from_slice(&k[..k_len as usize]);
        out.extend_from_slice(payload);
        out
    }
}
