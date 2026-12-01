//! Lazy per-client announcement of the server-message schema (`__server_schema`).
//!
//! The first time a [`CygMessage`](crate::CygMessage) leaves through `send_bin` / `broadcast_bin`, every
//! joined client that has not yet received the schema gets it first (same ordered reliable channel), so
//! `#[cyg::room(...)]` needs no `server_msg = ...` key. Reconnects clear the per-client flag so the new
//! session receives it again. The wasm guest is single-threaded; state is thread-local so native tests
//! stay isolated.

use core::cell::RefCell;

use smallvec::SmallVec;

pub const SERVER_SCHEMA_KIND: &str = "__server_schema";

#[derive(Default)]
struct Registry {
    /// Clients currently in the room (joined, not left/dropped).
    joined: SmallVec<[i32; 16]>,
    /// Clients that already got `__server_schema` on their current session.
    sent: SmallVec<[i32; 16]>,
    /// Debug aid: `type_name` of the first announced message type.
    first_ty: Option<&'static str>,
}

thread_local! {
    static REG: RefCell<Registry> = RefCell::new(Registry::default());
}

/// Forget everything (room `on_create`).
pub fn reset() {
    REG.with(|r| *r.borrow_mut() = Registry::default());
}

/// A client joined (or reconnected): it needs the schema again before its next `__bin` message.
pub fn on_client_join(pid: i32) {
    REG.with(|r| {
        let mut r = r.borrow_mut();
        r.sent.retain(|p| *p != pid);
        if !r.joined.contains(&pid) {
            r.joined.push(pid);
        }
    });
}

/// A client left or dropped.
pub fn on_client_gone(pid: i32) {
    REG.with(|r| {
        let mut r = r.borrow_mut();
        r.joined.retain(|p| *p != pid);
        r.sent.retain(|p| *p != pid);
    });
}

/// The schema was sent to `pid` by other means (explicit `server_msg = ...`).
pub fn mark_sent(pid: i32) {
    REG.with(|r| {
        let mut r = r.borrow_mut();
        if !r.sent.contains(&pid) {
            r.sent.push(pid);
        }
    });
}

fn note_type<M>(r: &mut Registry) {
    let name = core::any::type_name::<M>();
    match r.first_ty {
        None => r.first_ty = Some(name),
        Some(first) => debug_assert!(
            first == name,
            "a room supports one server message enum; saw `{first}` and `{name}`"
        ),
    }
}

/// Ensure `target` (or, with `None`, every joined client) has the server schema before a `__bin` message.
pub fn announce<M: crate::CygMessage>(target: Option<i32>) {
    let pending: SmallVec<[i32; 8]> = REG.with(|r| {
        let mut r = r.borrow_mut();
        note_type::<M>(&mut r);
        let mut out = SmallVec::new();
        match target {
            Some(pid) => {
                if !r.sent.contains(&pid) {
                    r.sent.push(pid);
                    out.push(pid);
                }
            }
            None => {
                let joined = r.joined.clone();
                for pid in joined {
                    if !r.sent.contains(&pid) {
                        r.sent.push(pid);
                        out.push(pid);
                    }
                }
            }
        }
        out
    });
    if pending.is_empty() {
        return;
    }
    let json = M::schema_json();
    for pid in pending {
        crate::RoomContext.net().msg(pid, SERVER_SCHEMA_KIND, json.as_bytes());
    }
}
