//! Dynamic Colyseus/WASM state-sync schema descriptors, field-patch deltas, and lz4 snapshots.

pub mod descriptor;
pub mod error;
pub mod flags;
pub mod packet;

pub use descriptor::{
    DESCRIPTOR_MAGIC, DESCRIPTOR_VERSION, JoinOptionsMeta, SchemaDescriptor, SchemaField,
    WireKind, wire_hash,
};
pub use error::SchemaError;
pub use flags::FieldFlags;
pub use packet::{
    DirtyMask, DynamicDeltaBatch, EntityPatch, FieldPatch, PatchOp, SplitDeltaBatch, WireEncoder,
    WireMessage, WireValue, compress_snapshot, decode_wire, decompress_snapshot, encode_wire,
    partition_owner_fields, split_by_reliability,
};

#[cfg(test)]
mod tests;
