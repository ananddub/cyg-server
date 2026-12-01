//! Per-client command numbering for a typed `#[on_step]`.
//!
//! A numbered frame (`on_command`) carries its own `number`; a frame that arrived without one
//! (`on_input`) continues the client's count. [`resolve`] hands the step a plain `u32` either way,
//! so room code never sees a sentinel. The count is forgotten when the client leaves or drops
//! (the macro-generated `on_leave` / `on_drop` call [`clear`]). Thread-local like the rest of
//! the single-threaded guest, so native tests stay isolated.

use core::cell::RefCell;

use smallvec::SmallVec;

use crate::UNNUMBERED;

thread_local! {
    static LAST: RefCell<SmallVec<[(i32, u32); 16]>> = RefCell::new(SmallVec::new());
}

/// The number to hand the step: `number` itself, or the client's last number + 1 for
/// [`UNNUMBERED`] (0 for a client's first frame). The result becomes the client's new last number.
pub fn resolve(pid: i32, number: u32) -> u32 {
    LAST.with(|l| {
        let mut l = l.borrow_mut();
        let slot = l.iter().position(|(p, _)| *p == pid);
        let n = if number == UNNUMBERED {
            slot.map_or(0, |i| l[i].1.wrapping_add(1))
        } else {
            number
        };
        match slot {
            Some(i) => l[i].1 = n,
            None => l.push((pid, n)),
        }
        n
    })
}

/// Forget a client's count (it left or dropped).
pub fn clear(pid: i32) {
    LAST.with(|l| l.borrow_mut().retain(|(p, _)| *p != pid));
}

/// Forget every client (room `on_create`).
pub fn reset() {
    LAST.with(|l| l.borrow_mut().clear());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unnumbered_continues_the_clients_count() {
        reset();
        assert_eq!(resolve(1, UNNUMBERED), 0);
        assert_eq!(resolve(1, UNNUMBERED), 1);
        assert_eq!(resolve(1, 10), 10);
        assert_eq!(resolve(1, UNNUMBERED), 11);
        assert_eq!(resolve(2, UNNUMBERED), 0, "per client");
        clear(1);
        assert_eq!(resolve(1, UNNUMBERED), 0, "cleared on leave/drop");
        assert_eq!(resolve(2, UNNUMBERED), 1);
    }
}
