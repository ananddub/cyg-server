//! Dynamic Colyseus/WASM state-sync schema descriptors, field-patch deltas, and lz4 snapshots.

pub mod descriptor;
pub mod error;
pub mod flags;
pub mod history;
pub mod packet;
pub mod priority;
pub mod view;

pub use descriptor::{
    DESCRIPTOR_MAGIC, DESCRIPTOR_VERSION, JoinOptionsMeta, SchemaDescriptor, SchemaField,
    WireKind, wire_hash,
};
pub use error::SchemaError;
pub use flags::FieldFlags;
pub use history::{DEFAULT_HISTORY_CAPACITY, SnapshotHistory, TickSnapshot, apply_baseline_delta};
pub use packet::{
    BaselineDeltaBatch, DirtyMask, DynamicDeltaBatch, EntityPatch, FieldPatch, PatchOp,
    SplitDeltaBatch, WireEncoder, WireMessage, WireValue, compress_snapshot, decode_wire,
    decompress_snapshot, encode_wire, partition_owner_fields, partition_owner_fields_into,
    split_by_reliability,
};
pub use priority::{
    BandwidthBudgetConfig, BandwidthBudgeter, DEFAULT_BATCH_PREAMBLE_BYTES,
    DEFAULT_MAX_ENTITIES_PER_PACKET, DEFAULT_MAX_PACKET_BYTES, DEFAULT_PACKET_HEADER_OVERHEAD,
    DEFAULT_SAFETY_MARGIN_BYTES, OWNER_ENTITY_PRIORITY, PriorityAccumulator,
};
pub use view::{StateView, filter_batch_for_view, filter_batch_for_view_into};

#[cfg(test)]
mod tests;
