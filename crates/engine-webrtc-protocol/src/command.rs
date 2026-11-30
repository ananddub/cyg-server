//! The body of a [`crate::Opcode::Command`] frame: numbered player commands, the
//! latest one and some before it, so that a lost packet costs nothing.
//!
//! `[count u8][first number u32]` then `[length u8][bytes]` per command; the
//! numbers are consecutive.

use cyg_wire::bytes::BufMut;
use cyg_wire::Reader;

pub use engine_constants::webrtc::{MAX_COMMAND_BYTES, MAX_COMMANDS_PER_FRAME};

/// Append a command frame body to `out`. Commands beyond the limits are the
/// caller's mistake: at most [`MAX_COMMANDS_PER_FRAME`] are written, each cut to
/// [`MAX_COMMAND_BYTES`].
pub fn encode_commands<'a>(
    out: &mut Vec<u8>,
    first: u32,
    commands: impl ExactSizeIterator<Item = &'a [u8]>,
) {
    let count = commands.len().min(MAX_COMMANDS_PER_FRAME);
    out.put_u8(count as u8);
    out.put_u32_le(first);
    for command in commands.take(count) {
        let length = command.len().min(MAX_COMMAND_BYTES);
        out.put_u8(length as u8);
        out.put_slice(&command[..length]);
    }
}

/// The `(number, command)` pairs of a frame body, or `None` if it is malformed.
pub fn decode_commands(body: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut r = Reader::new(body);
    let count = usize::from(r.u8()?);
    if count == 0 || count > MAX_COMMANDS_PER_FRAME {
        return None;
    }
    let first = r.u32()?;
    let mut commands = Vec::with_capacity(count);
    for index in 0..count {
        let length = usize::from(r.u8()?);
        if length > MAX_COMMAND_BYTES {
            return None;
        }
        commands.push((first.checked_add(index as u32)?, r.bytes(length)?));
    }
    r.is_empty().then_some(commands)
}
