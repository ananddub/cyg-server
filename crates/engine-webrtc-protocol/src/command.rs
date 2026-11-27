//! The body of a [`crate::Opcode::Command`] frame: numbered player commands, the
//! latest one and some before it, so that a lost packet costs nothing.
//!
//! `[count u8][first number u32]` then `[length u8][bytes]` per command; the
//! numbers are consecutive.

/// Largest single command.
pub const MAX_COMMAND_BYTES: usize = 128;
/// Most commands one frame carries.
pub const MAX_COMMANDS_PER_FRAME: usize = 8;

/// Append a command frame body to `out`. Commands beyond the limits are the
/// caller's mistake: at most [`MAX_COMMANDS_PER_FRAME`] are written, each cut to
/// [`MAX_COMMAND_BYTES`].
pub fn encode_commands<'a>(
    out: &mut Vec<u8>,
    first: u32,
    commands: impl ExactSizeIterator<Item = &'a [u8]>,
) {
    let count = commands.len().min(MAX_COMMANDS_PER_FRAME);
    out.push(count as u8);
    out.extend_from_slice(&first.to_le_bytes());
    for command in commands.take(count) {
        let length = command.len().min(MAX_COMMAND_BYTES);
        out.push(length as u8);
        out.extend_from_slice(&command[..length]);
    }
}

/// The `(number, command)` pairs of a frame body, or `None` if it is malformed.
pub fn decode_commands(body: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let (&count, rest) = body.split_first()?;
    let count = usize::from(count);
    if count == 0 || count > MAX_COMMANDS_PER_FRAME {
        return None;
    }
    let (first, mut rest) = rest.split_first_chunk::<4>()?;
    let first = u32::from_le_bytes(*first);
    let mut commands = Vec::with_capacity(count);
    for index in 0..count {
        let (&length, tail) = rest.split_first()?;
        let length = usize::from(length);
        if length > MAX_COMMAND_BYTES {
            return None;
        }
        let (command, tail) = tail.split_at_checked(length)?;
        commands.push((first.checked_add(index as u32)?, command));
        rest = tail;
    }
    rest.is_empty().then_some(commands)
}
