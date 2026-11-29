//! Dynamic `bitcode` field-patch deltas, DirtyMask tracking, reliability splitting, and LZ4 snapshots.

use bitcode::{Decode, Encode};
use bytes::Bytes;

use engine_constants::schema::MAX_SNAPSHOT_BYTES;

use crate::descriptor::SchemaDescriptor;
use crate::error::SchemaError;
use crate::flags::FieldFlags;

/// Zero-allocation 64-field dirty tracker per entity (1 CPU instruction to mark a field).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtyMask(pub u64);

impl DirtyMask {
    #[inline]
    pub fn mark(&mut self, field_idx: u8) {
        if field_idx < 64 {
            self.0 |= 1u64 << field_idx;
        }
    }

    #[inline]
    pub fn is_dirty(self, field_idx: u8) -> bool {
        field_idx < 64 && (self.0 & (1u64 << field_idx)) != 0
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.0 = 0;
    }

    /// Iterate over all dirty field indices using hardware `trailing_zeros`.
    pub fn iter_dirty(mut self) -> impl Iterator<Item = u8> {
        std::iter::from_fn(move || {
            if self.0 == 0 {
                None
            } else {
                let idx = self.0.trailing_zeros() as u8;
                self.0 &= self.0 - 1;
                Some(idx)
            }
        })
    }
}

/// Dynamic typed field value matching [`crate::descriptor::WireKind`] 1-to-1.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub enum WireValue {
    Bool(bool),
    I8(i8),
    U8(u8),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    F32(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Str(String),
    Bytes(Vec<u8>),
}

/// Scalar or collection patch operation for a schema field.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub enum PatchOp {
    Set(WireValue),
    MapSet { key: String, value: WireValue },
    MapRemove { key: String },
    ArrayPush(WireValue),
    ArrayRemove { index: u32 },
}

/// Single changed field on an entity, addressed by schema field index.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub struct FieldPatch {
    pub field_idx: u8,
    pub op: PatchOp,
}

/// All changed fields for a single entity in the current tick.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub struct EntityPatch {
    pub entity_id: u32,
    pub patches: Vec<FieldPatch>,
}

/// Tick-level dynamic delta batch for any SaaS game schema.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub struct DynamicDeltaBatch {
    pub tick: u64,
    pub ack_seq: u32,
    pub updated: Vec<EntityPatch>,
    pub removed: Vec<u32>,
}

/// Delta packet calculated against a client's acknowledged baseline tick (Quake 3 / Gaffer model).
/// When `base_tick == 0`, this represents a full baseline snapshot.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub struct BaselineDeltaBatch {
    /// The acknowledged baseline tick against which this delta was computed (0 for full baseline).
    pub base_tick: u64,
    /// Target server tick represented by this state.
    pub target_tick: u64,
    /// Inbound ack sequence number for transport watermarking.
    pub ack_seq: u32,
    /// Entities with field values that changed between `base_tick` and `target_tick`.
    pub updated: Vec<EntityPatch>,
    /// Entities created since `base_tick` with their initial field states.
    pub spawned: Vec<EntityPatch>,
    /// Entities destroyed since `base_tick`.
    pub despawned: Vec<u32>,
}

impl BaselineDeltaBatch {
    /// Whether this delta batch is a full uncompressed baseline snapshot.
    #[inline]
    pub fn is_full_snapshot(&self) -> bool {
        self.base_tick == 0
    }

    /// Total number of field patches across updated and spawned entities.
    pub fn total_patches(&self) -> usize {
        self.updated.iter().map(|e| e.patches.len()).sum::<usize>()
            + self.spawned.iter().map(|e| e.patches.len()).sum::<usize>()
    }
}

/// Result of splitting a delta batch into Reliable (gameplay/state) and Unreliable (positions) lanes.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitDeltaBatch {
    pub reliable: DynamicDeltaBatch,
    pub unreliable: DynamicDeltaBatch,
}

/// Split a [`DynamicDeltaBatch`] by value into Reliable and Unreliable lanes with **zero clones**.
pub fn split_by_reliability(
    batch: DynamicDeltaBatch,
    desc: &SchemaDescriptor,
) -> SplitDeltaBatch {
    let mut reliable_entities = Vec::with_capacity(batch.updated.len());
    let mut unreliable_entities = Vec::with_capacity(batch.updated.len());

    for ent in batch.updated {
        let mut rel = Vec::new();
        let mut unrel = Vec::new();
        for p in ent.patches {
            if desc.field_flags(p.field_idx).contains(FieldFlags::UNRELIABLE) {
                unrel.push(p);
            } else {
                rel.push(p);
            }
        }
        if !rel.is_empty() {
            reliable_entities.push(EntityPatch {
                entity_id: ent.entity_id,
                patches: rel,
            });
        }
        if !unrel.is_empty() {
            unreliable_entities.push(EntityPatch {
                entity_id: ent.entity_id,
                patches: unrel,
            });
        }
    }

    SplitDeltaBatch {
        reliable: DynamicDeltaBatch {
            tick: batch.tick,
            ack_seq: batch.ack_seq,
            updated: reliable_entities,
            removed: batch.removed,
        },
        unreliable: DynamicDeltaBatch {
            tick: batch.tick,
            ack_seq: batch.ack_seq,
            updated: unreliable_entities,
            removed: Vec::new(),
        },
    }
}

/// Partition a [`DynamicDeltaBatch`] into `(public_broadcast, owner_only_for_entity)`.
/// Public fields encode once for the whole room; `OWNER_ONLY` fields stay hidden from other clients.
pub fn partition_owner_fields(
    batch: &DynamicDeltaBatch,
    desc: &SchemaDescriptor,
    owner_entity_id: u32,
) -> (DynamicDeltaBatch, DynamicDeltaBatch) {
    let (private_mask, owner_only_mask, _) = desc.flag_masks();
    if desc.fields.len() <= 64 && (private_mask | owner_only_mask) == 0 {
        return (
            batch.clone(),
            DynamicDeltaBatch {
                tick: batch.tick,
                ack_seq: batch.ack_seq,
                updated: Vec::new(),
                removed: Vec::new(),
            },
        );
    }

    let mut public_entities = Vec::with_capacity(batch.updated.len());
    let mut owner_entities = Vec::new();

    for ent in &batch.updated {
        let is_owner = ent.entity_id == owner_entity_id;
        let (mut pub_count, mut priv_count) = (0usize, 0usize);
        for p in &ent.patches {
            let (is_private, is_owner_only) = patch_privacy(desc, p.field_idx, private_mask, owner_only_mask);
            if is_private {
                continue;
            }
            if is_owner_only {
                if is_owner {
                    priv_count += 1;
                }
            } else {
                pub_count += 1;
            }
        }

        if pub_count > 0 && priv_count == 0 {
            let mut pub_patches = Vec::with_capacity(pub_count);
            for p in &ent.patches {
                let (is_private, is_owner_only) =
                    patch_privacy(desc, p.field_idx, private_mask, owner_only_mask);
                if !is_private && !is_owner_only {
                    pub_patches.push(p.clone());
                }
            }
            public_entities.push(EntityPatch {
                entity_id: ent.entity_id,
                patches: pub_patches,
            });
        } else if pub_count > 0 || priv_count > 0 {
            let mut pub_patches = if pub_count > 0 {
                Vec::with_capacity(pub_count)
            } else {
                Vec::new()
            };
            let mut priv_patches = if priv_count > 0 {
                Vec::with_capacity(priv_count)
            } else {
                Vec::new()
            };
            for p in &ent.patches {
                let (is_private, is_owner_only) =
                    patch_privacy(desc, p.field_idx, private_mask, owner_only_mask);
                if is_private {
                    continue;
                }
                if is_owner_only {
                    if is_owner {
                        priv_patches.push(p.clone());
                    }
                } else {
                    pub_patches.push(p.clone());
                }
            }
            if !pub_patches.is_empty() {
                public_entities.push(EntityPatch {
                    entity_id: ent.entity_id,
                    patches: pub_patches,
                });
            }
            if !priv_patches.is_empty() {
                owner_entities.push(EntityPatch {
                    entity_id: ent.entity_id,
                    patches: priv_patches,
                });
            }
        }
    }

    (
        DynamicDeltaBatch {
            tick: batch.tick,
            ack_seq: batch.ack_seq,
            updated: public_entities,
            removed: batch.removed.clone(),
        },
        DynamicDeltaBatch {
            tick: batch.tick,
            ack_seq: batch.ack_seq,
            updated: owner_entities,
            removed: Vec::new(),
        },
    )
}

/// Partition a [`DynamicDeltaBatch`] into reusable `public` and `owner` scratch batches.
/// Zero heap allocations once `public` and `owner` capacities have warmed up.
pub fn partition_owner_fields_into(
    batch: &DynamicDeltaBatch,
    desc: &SchemaDescriptor,
    owner_entity_id: u32,
    public: &mut DynamicDeltaBatch,
    owner: &mut DynamicDeltaBatch,
) {
    public.tick = batch.tick;
    public.ack_seq = batch.ack_seq;
    public.removed.clear();
    public.removed.extend_from_slice(&batch.removed);

    owner.tick = batch.tick;
    owner.ack_seq = batch.ack_seq;
    owner.removed.clear();

    let (private_mask, owner_only_mask, _) = desc.flag_masks();
    let old_pub_len = public.updated.len();
    let old_own_len = owner.updated.len();
    let mut pub_idx = 0usize;
    let mut own_idx = 0usize;

    for ent in &batch.updated {
        let is_owner = ent.entity_id == owner_entity_id;
        let mut pub_slot: Option<usize> = None;
        let mut own_slot: Option<usize> = None;

        for p in &ent.patches {
            let (is_private, is_owner_only) =
                patch_privacy(desc, p.field_idx, private_mask, owner_only_mask);
            if is_private {
                continue;
            }
            if is_owner_only {
                if is_owner {
                    let idx = *own_slot.get_or_insert_with(|| {
                        let idx = own_idx;
                        if idx < old_own_len {
                            owner.updated[idx].entity_id = ent.entity_id;
                            owner.updated[idx].patches.clear();
                        } else {
                            owner.updated.push(EntityPatch {
                                entity_id: ent.entity_id,
                                patches: Vec::new(),
                            });
                        }
                        own_idx += 1;
                        idx
                    });
                    owner.updated[idx].patches.push(p.clone());
                }
            } else {
                let idx = *pub_slot.get_or_insert_with(|| {
                    let idx = pub_idx;
                    if idx < old_pub_len {
                        public.updated[idx].entity_id = ent.entity_id;
                        public.updated[idx].patches.clear();
                    } else {
                        public.updated.push(EntityPatch {
                            entity_id: ent.entity_id,
                            patches: Vec::new(),
                        });
                    }
                    pub_idx += 1;
                    idx
                });
                public.updated[idx].patches.push(p.clone());
            }
        }
    }

    public.updated.truncate(pub_idx);
    owner.updated.truncate(own_idx);
}

#[inline]
fn patch_privacy(
    desc: &SchemaDescriptor,
    field_idx: u8,
    private_mask: u64,
    owner_only_mask: u64,
) -> (bool, bool) {
    if (field_idx as usize) < 64 {
        let bit = 1u64 << field_idx;
        ((private_mask & bit) != 0, (owner_only_mask & bit) != 0)
    } else {
        let flags = desc.field_flags(field_idx);
        (
            flags.contains(FieldFlags::PRIVATE),
            flags.contains(FieldFlags::OWNER_ONLY),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub enum WireMessage {
    /// Opaque customer-defined input payload routed straight to the room's WASM `on_input`.
    Input { seq: u32, payload: Vec<u8> },
    /// Dynamic field-index delta sync (works for any game without server rebuild).
    Delta(DynamicDeltaBatch),
    /// Named custom game event.
    Event { name: String, payload: Vec<u8> },
    /// LZ4-compressed full room snapshot.
    SnapshotCompressed(Vec<u8>),
}

/// Reusable scratch encoder that avoids heap allocations across 128Hz ticks.
#[derive(Default)]
pub struct WireEncoder {
    buf: bitcode::Buffer,
}

impl WireEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Encode into the reusable internal buffer (zero heap reallocations after warmup).
    #[inline]
    pub fn encode(&mut self, msg: &WireMessage) -> &[u8] {
        self.buf.encode(msg)
    }

    /// Encode into a shared `Bytes` frame ready for `engine-bus`.
    #[inline]
    pub fn encode_bytes(&mut self, msg: &WireMessage) -> Bytes {
        Bytes::copy_from_slice(self.buf.encode(msg))
    }
}

/// Encode any [`WireMessage`] into compact `bitcode` bytes wrapped in zero-copy `Bytes`.
#[inline]
pub fn encode_wire(msg: &WireMessage) -> Bytes {
    Bytes::from(bitcode::encode(msg))
}

/// Decode a `bitcode` byte slice into a [`WireMessage`].
#[inline]
pub fn decode_wire(bytes: &[u8]) -> Result<WireMessage, SchemaError> {
    Ok(bitcode::decode(bytes)?)
}

/// Compress a large state snapshot using fast `lz4_flex` with prepended uncompressed size.
#[inline]
pub fn compress_snapshot(raw: &[u8]) -> Vec<u8> {
    debug_assert!(
        raw.len() <= MAX_SNAPSHOT_BYTES,
        "snapshot exceeds MAX_SNAPSHOT_BYTES ({MAX_SNAPSHOT_BYTES}); the decoder will reject it"
    );
    lz4_flex::compress_prepend_size(raw)
}

/// Decompress an LZ4 snapshot created by [`compress_snapshot`].
///
/// The 4-byte size prefix is untrusted whenever the payload can come from a
/// remote peer. It is validated against [`MAX_SNAPSHOT_BYTES`] *before* any
/// allocation: lz4_flex's `decompress_size_prepended` would otherwise reserve
/// up to `u32::MAX` (~4 GiB) of heap from a handful of crafted input bytes
/// (memory-amplification DoS).
#[inline]
pub fn decompress_snapshot(compressed: &[u8]) -> Result<Vec<u8>, SchemaError> {
    let (declared, rest) = lz4_flex::block::uncompressed_size(compressed)?;
    if declared > MAX_SNAPSHOT_BYTES {
        return Err(SchemaError::SnapshotTooLarge {
            declared,
            max: MAX_SNAPSHOT_BYTES,
        });
    }
    Ok(lz4_flex::decompress(rest, declared)?)
}
