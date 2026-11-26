//! MTU-safe fragmentation & TTL-bounded reassembly for payloads exceeding `MAX_FRAME` (1200B).

use bytemuck::{Pod, Zeroable};
use bytes::{BufMut, Bytes, BytesMut};
use rustc_hash::FxHashMap;

use crate::error::ProtocolError;
use crate::frames::{FrameFlags, FrameHeader, MAX_FRAME, Opcode, encode_frame};

pub const MAX_FRAGMENTS: u16 = 64;
pub const FRAGMENT_TTL_MS: u64 = 2_000;

/// 12-byte fragment header prepended to each MTU-sized chunk.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct DeltaFragHeader {
    pub opcode: u8,
    pub _pad: u8,
    pub msg_id: u16,
    pub frag_idx: u16,
    pub frag_count: u16,
    pub total_len: u32,
}

impl DeltaFragHeader {
    pub const SIZE: usize = std::mem::size_of::<Self>();
}

/// Payload bytes per fragment, leaving room for the frame and fragment headers.
pub const MAX_FRAG_BODY: usize = MAX_FRAME - FrameHeader::SIZE - DeltaFragHeader::SIZE;
/// Largest message that can be fragmented.
pub const MAX_MESSAGE: usize = MAX_FRAGMENTS as usize * MAX_FRAG_BODY;
/// Partially received messages kept per sender; the oldest is evicted beyond this.
pub const MAX_PENDING_MESSAGES: usize = 64;

/// Fragment `payload` into ready-to-send frames. Each fragment travels in its own
/// [`FrameHeader`] flagged `FRAGMENTED`, with its own sequence number from
/// `next_seq`, so reliable fragments are acknowledged individually.
pub fn fragment_frames(
    msg_id: u16,
    reliable: bool,
    payload: &[u8],
    mut next_seq: impl FnMut() -> u16,
    scratch: &mut BytesMut,
) -> Result<Vec<(u16, Bytes)>, ProtocolError> {
    let mut flags = FrameFlags::FRAGMENTED;
    flags.set(FrameFlags::RELIABLE, reliable);
    Ok(fragment_payload(msg_id, payload)?
        .into_iter()
        .map(|fragment| {
            let seq = next_seq();
            let frame = encode_frame(Opcode::Delta, flags.bits(), seq, 0, &fragment, scratch);
            (seq, frame)
        })
        .collect())
}

/// Split `payload` into MTU-safe (`<= 1200` bytes) `Delta` fragment frames.
pub fn fragment_payload(msg_id: u16, payload: &[u8]) -> Result<Vec<Bytes>, ProtocolError> {
    let total_len = payload.len();
    let chunks: Vec<&[u8]> = if payload.is_empty() {
        vec![&[][..]]
    } else {
        payload.chunks(MAX_FRAG_BODY).collect()
    };

    if chunks.len() > MAX_FRAGMENTS as usize {
        return Err(ProtocolError::TooManyFragments {
            count: chunks.len(),
            max: MAX_FRAGMENTS,
        });
    }

    let frag_count = chunks.len() as u16;
    let mut out = Vec::with_capacity(chunks.len());
    let mut buf = BytesMut::with_capacity(MAX_FRAME);

    for (idx, chunk) in chunks.into_iter().enumerate() {
        buf.clear();
        let hdr = DeltaFragHeader {
            opcode: Opcode::Delta as u8,
            _pad: 0,
            msg_id,
            frag_idx: idx as u16,
            frag_count,
            total_len: total_len as u32,
        };
        buf.put_slice(bytemuck::bytes_of(&hdr));
        buf.put_slice(chunk);
        out.push(buf.split().freeze());
    }
    Ok(out)
}

struct PendingMessage {
    created_ms: u64,
    total_len: usize,
    received: u16,
    parts: Vec<Option<Bytes>>,
}

/// Reassembles out-of-order MTU fragments with automatic TTL cleanup.
#[derive(Default)]
pub struct FragmentAssembler {
    pending: FxHashMap<u16, PendingMessage>,
}

impl FragmentAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prune_expired(&mut self, now_ms: u64) {
        self.pending
            .retain(|_, msg| now_ms.saturating_sub(msg.created_ms) <= FRAGMENT_TTL_MS);
    }

    /// Push a raw fragment frame; returns `Ok(Some(full_payload))` once all chunks arrive.
    pub fn push(&mut self, frame: &[u8], now_ms: u64) -> Result<Option<Bytes>, ProtocolError> {
        if frame.len() < DeltaFragHeader::SIZE {
            return Err(ProtocolError::TruncatedFrame {
                expected: DeltaFragHeader::SIZE,
                actual: frame.len(),
            });
        }
        // SAFETY: Use pod_read_unaligned — UDP buffer is not guaranteed to be
        
        let hdr: DeltaFragHeader =
            bytemuck::pod_read_unaligned(&frame[..DeltaFragHeader::SIZE]);
        if hdr.opcode != Opcode::Delta as u8 {
            return Err(ProtocolError::InvalidOpcode(hdr.opcode));
        }
        if hdr.frag_count == 0
            || hdr.frag_count > MAX_FRAGMENTS
            || hdr.frag_idx >= hdr.frag_count
        {
            return Err(ProtocolError::InvalidFragment {
                idx: hdr.frag_idx,
                count: hdr.frag_count,
            });
        }

        self.prune_expired(now_ms);

        let body = Bytes::copy_from_slice(&frame[DeltaFragHeader::SIZE..]);
        if hdr.frag_count == 1 {
            if body.len() != hdr.total_len as usize {
                return Err(ProtocolError::LengthMismatch);
            }
            return Ok(Some(body));
        }

        if hdr.total_len as usize > MAX_MESSAGE {
            return Err(ProtocolError::InvalidFragment {
                idx: hdr.frag_idx,
                count: hdr.frag_count,
            });
        }

        if self.pending.len() >= MAX_PENDING_MESSAGES
            && !self.pending.contains_key(&hdr.msg_id)
            && let Some(oldest) = self
                .pending
                .iter()
                .min_by_key(|(_, msg)| msg.created_ms)
                .map(|(&id, _)| id)
        {
            self.pending.remove(&oldest);
        }

        let entry = self.pending.entry(hdr.msg_id).or_insert_with(|| PendingMessage {
            created_ms: now_ms,
            total_len: hdr.total_len as usize,
            received: 0,
            parts: vec![None; hdr.frag_count as usize],
        });

        
        if hdr.frag_count as usize != entry.parts.len() {
            return Err(ProtocolError::InvalidFragment {
                idx: hdr.frag_idx,
                count: hdr.frag_count,
            });
        }

        
        if hdr.frag_idx as usize >= entry.parts.len() {
            return Err(ProtocolError::InvalidFragment {
                idx: hdr.frag_idx,
                count: hdr.frag_count,
            });
        }

        let slot = &mut entry.parts[hdr.frag_idx as usize];
        if slot.is_none() {
            *slot = Some(body);
            entry.received += 1;
        }

        if entry.received < hdr.frag_count {
            return Ok(None);
        }

        let completed = self.pending.remove(&hdr.msg_id).expect("present");
        let mut out = BytesMut::with_capacity(completed.total_len);
        for part in completed.parts.into_iter().flatten() {
            out.put_slice(&part);
        }
        if out.len() != completed.total_len {
            return Err(ProtocolError::LengthMismatch);
        }
        Ok(Some(out.freeze()))
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
}
