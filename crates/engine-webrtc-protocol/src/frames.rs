//! Zero-copy `bytemuck` DataChannel wire headers, opcodes, acks, and checksums.

use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};
use bytes::{BufMut, Bytes, BytesMut};
use strum::{AsRefStr, Display};

use crate::error::ProtocolError;

pub use engine_constants::webrtc::MAX_FRAME;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub enum Opcode {
    Input = 1,
    State = 2,
    Delta = 3,
    Event = 4,
    Voice = 5,
    Ack = 6,
    Checksum = 7,
    /// First frame from a datagram client: the matchmaking seat token as UTF-8.
    Join = 8,
    /// The client leaves on purpose.
    Leave = 9,
    /// Latency probe; the payload comes back in a pong.
    Ping = 10,
    /// Numbered player commands (see the `command` module).
    Command = 11,
}

impl TryFrom<u8> for Opcode {
    type Error = ProtocolError;

    #[inline]
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        match v {
            1 => Ok(Self::Input),
            2 => Ok(Self::State),
            3 => Ok(Self::Delta),
            4 => Ok(Self::Event),
            5 => Ok(Self::Voice),
            6 => Ok(Self::Ack),
            7 => Ok(Self::Checksum),
            8 => Ok(Self::Join),
            9 => Ok(Self::Leave),
            10 => Ok(Self::Ping),
            11 => Ok(Self::Command),
            other => Err(ProtocolError::InvalidOpcode(other)),
        }
    }
}

bitflags! {
    /// Wire flags stored in [`FrameHeader::flags`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct FrameFlags: u8 {
        const RELIABLE   = 0b0000_0001;
        const COMPRESSED = 0b0000_0010;
        const FRAGMENTED = 0b0000_0100;
    }
}

/// 8-byte general DataChannel frame header.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct FrameHeader {
    pub opcode: u8,
    pub flags: u8,
    pub seq: u16,
    pub tick: u32,
}

impl FrameHeader {
    pub const SIZE: usize = std::mem::size_of::<Self>();

    pub fn new(opcode: Opcode, flags: u8, seq: u16, tick: u32) -> Self {
        Self {
            opcode: opcode as u8,
            flags,
            seq,
            tick,
        }
    }

    #[inline]
    pub fn opcode(&self) -> Result<Opcode, ProtocolError> {
        Opcode::try_from(self.opcode)
    }

    #[inline]
    pub fn frame_flags(&self) -> FrameFlags {
        FrameFlags::from_bits_truncate(self.flags)
    }
}

/// 8-byte packet acknowledgement + 32-packet bitfield.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct AckFrame {
    pub opcode: u8,
    pub kind: u8,
    pub ack_seq: u16,
    pub ack_bitfield: u32,
}

impl AckFrame {
    pub const SIZE: usize = std::mem::size_of::<Self>();

    pub fn new(kind: u8, ack_seq: u16, ack_bitfield: u32) -> Self {
        Self {
            opcode: Opcode::Ack as u8,
            kind,
            ack_seq,
            ack_bitfield,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(self)
    }

    /// Decode from a wire buffer. Uses `pod_read_unaligned` for safety on
    
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < Self::SIZE {
            return Err(ProtocolError::TruncatedFrame {
                expected: Self::SIZE,
                actual: bytes.len(),
            });
        }
        let ack: Self = bytemuck::pod_read_unaligned(&bytes[..Self::SIZE]);
        if ack.opcode != Opcode::Ack as u8 {
            return Err(ProtocolError::InvalidOpcode(ack.opcode));
        }
        Ok(ack)
    }
}

/// 16-byte state checksum frame for desync detection.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct ChecksumFrame {
    pub opcode: u8,
    pub _pad: [u8; 3],
    pub tick: u32,
    pub hash: u64,
}

impl ChecksumFrame {
    pub const SIZE: usize = std::mem::size_of::<Self>();

    pub fn new(tick: u32, hash: u64) -> Self {
        Self {
            opcode: Opcode::Checksum as u8,
            _pad: [0; 3],
            tick,
            hash,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(self)
    }

    /// Decode from a wire buffer. Uses `pod_read_unaligned` for safety on
    
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < Self::SIZE {
            return Err(ProtocolError::TruncatedFrame {
                expected: Self::SIZE,
                actual: bytes.len(),
            });
        }
        let frame: Self = bytemuck::pod_read_unaligned(&bytes[..Self::SIZE]);
        if frame.opcode != Opcode::Checksum as u8 {
            return Err(ProtocolError::InvalidOpcode(frame.opcode));
        }
        Ok(frame)
    }
}

/// Encode header + payload into a reusable `BytesMut` buffer and freeze as zero-copy `Bytes`.
#[inline]
pub fn encode_frame(
    opcode: Opcode,
    flags: u8,
    seq: u16,
    tick: u32,
    payload: &[u8],
    scratch: &mut BytesMut,
) -> Bytes {
    scratch.clear();
    scratch.reserve(FrameHeader::SIZE + payload.len());
    let hdr = FrameHeader::new(opcode, flags, seq, tick);
    scratch.put_slice(bytemuck::bytes_of(&hdr));
    scratch.put_slice(payload);
    scratch.split().freeze()
}

/// Decode a raw DataChannel frame into `(FrameHeader, payload_slice)` with zero copies.
#[inline]
pub fn decode_frame(bytes: &[u8]) -> Result<(FrameHeader, &[u8]), ProtocolError> {
    if bytes.len() < FrameHeader::SIZE {
        return Err(ProtocolError::TruncatedFrame {
            expected: FrameHeader::SIZE,
            actual: bytes.len(),
        });
    }
    let hdr: FrameHeader = bytemuck::pod_read_unaligned(&bytes[..FrameHeader::SIZE]);
    let _ = hdr.opcode()?;
    Ok((hdr, &bytes[FrameHeader::SIZE..]))
}

/// Wraparound-safe 16-bit sequence comparison (`seq` is newer than `last`).
#[inline]
pub fn is_newer_seq(seq: u16, last: u16) -> bool {
    seq != last && seq.wrapping_sub(last) < 32_768
}
