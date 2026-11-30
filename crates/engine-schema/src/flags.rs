//! Compact 1-byte bitflags for schema field replication attributes.

use bitflags::bitflags;

bitflags! {
    /// Schema field replication flags (universal across all SaaS games).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct FieldFlags: u8 {
        const OPTIONAL   = 1 << 0;
        const PRIVATE    = 1 << 1;
        const STATIC     = 1 << 2;
        const TRANSIENT  = 1 << 3;
        /// Sync over unreliable lane (WebRTC DataChannel / UDP) to avoid TCP head-of-line blocking.
        const UNRELIABLE = 1 << 4;
        /// Replicate only to the owning client (e.g. hidden cards, private inventory).
        const OWNER_ONLY = 1 << 5;
        /// Replicate only when the entity is present in the client's `StateView`.
        const VIEW          = 1 << 6;
        /// Whole entity is default-deny secret (`#[sync(view_entity)]`).
        const ENTITY_SECRET = 1 << 7;
    }
}
