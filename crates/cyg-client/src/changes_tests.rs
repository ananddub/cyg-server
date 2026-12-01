//! A consumer that only applies change batches must always match the core.

use std::collections::BTreeMap;

use proptest::prelude::*;

use crate::changes::{
    CHANGE_ARRAY_ENTRY, CHANGE_ARRAY_LEN, CHANGE_FIELD, CHANGE_GONE, CHANGE_MAP_ENTRY, CHANGE_NEW,
    CHANGE_ROOT,
};
use crate::core::{ClientState, Collection, EntityValue};

const SCHEMA: &[u8] = b"\x040:1:a,1:1:b,2:1:c";
const SYNC_END: &[u8] = &[0x05];

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Entity(BTreeMap<String, EntityValue>),
    Map(BTreeMap<String, EntityValue>),
    Array(Vec<Option<EntityValue>>),
}

/// What an SDK would hold.
#[derive(Debug, Default, PartialEq)]
struct Mirror {
    nodes: BTreeMap<i32, Node>,
    root: Option<i32>,
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        head
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn text(&mut self) -> String {
        let n = u16::from_le_bytes(self.take(2).try_into().unwrap()) as usize;
        String::from_utf8(self.take(n).to_vec()).unwrap()
    }
    fn value(&mut self) -> Option<EntityValue> {
        match self.u8() {
            0 => None,
            1 => Some(EntityValue::I32(self.i32())),
            5 => Some(EntityValue::Ref(self.i32())),
            other => panic!("unexpected kind {other}"),
        }
    }
}

fn set(map: &mut BTreeMap<String, EntityValue>, key: String, value: Option<EntityValue>) {
    match value {
        Some(value) => map.insert(key, value),
        None => map.remove(&key),
    };
}

impl Mirror {
    fn apply(&mut self, batch: &[u8]) {
        let mut b = Bytes(batch);
        let count = u32::from_le_bytes(b.take(4).try_into().unwrap());
        for _ in 0..count {
            let record = b.u8();
            let id = b.i32();
            match record {
                CHANGE_GONE => assert!(self.nodes.remove(&id).is_some(), "gone unknown {id}"),
                CHANGE_NEW => {
                    let node = match b.u8() {
                        1 => Node::Entity(BTreeMap::new()),
                        2 => Node::Map(BTreeMap::new()),
                        _ => Node::Array(Vec::new()),
                    };
                    assert!(self.nodes.insert(id, node).is_none(), "new twice {id}");
                }
                CHANGE_FIELD => {
                    let (key, value) = (b.text(), b.value());
                    let Some(Node::Entity(fields)) = self.nodes.get_mut(&id) else {
                        panic!("field of non-entity {id}");
                    };
                    set(fields, key, value);
                }
                CHANGE_MAP_ENTRY => {
                    let (key, value) = (b.text(), b.value());
                    let Some(Node::Map(map)) = self.nodes.get_mut(&id) else {
                        panic!("entry of non-map {id}");
                    };
                    set(map, key, value);
                }
                CHANGE_ARRAY_LEN => {
                    let len = b.i32() as usize;
                    let Some(Node::Array(items)) = self.nodes.get_mut(&id) else {
                        panic!("length of non-array {id}");
                    };
                    items.resize(len, None);
                }
                CHANGE_ARRAY_ENTRY => {
                    let index = b.i32() as usize;
                    let value = b.value();
                    let Some(Node::Array(items)) = self.nodes.get_mut(&id) else {
                        panic!("item of non-array {id}");
                    };
                    items[index] = value;
                }
                CHANGE_ROOT => self.root = (id != 0).then_some(id),
                other => panic!("unknown record {other}"),
            }
        }
        assert!(b.0.is_empty(), "trailing bytes");
    }

    /// What the core holds, as a consumer should see it.
    fn expected(c: &ClientState) -> Self {
        let exists = |id: &i32| c.entities.contains_key(id) || c.collections.contains_key(id);
        let visible = |v: &EntityValue| !matches!(v, EntityValue::Ref(t) if !exists(t));
        let mut nodes = BTreeMap::new();
        for (&id, fields) in &c.entities {
            let named = fields
                .iter()
                .filter(|(_, v)| visible(v))
                .filter_map(|(f, v)| Some((c.fields.get(f)?.name.to_string(), v.clone())))
                .collect();
            nodes.insert(id, Node::Entity(named));
        }
        for (&id, collection) in &c.collections {
            let node = match collection {
                Collection::Map(map) => Node::Map(
                    map.iter()
                        .filter(|(_, v)| visible(v))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                ),
                Collection::Array(items) => Node::Array(
                    items
                        .iter()
                        .map(|v| v.clone().filter(|v| visible(v)))
                        .collect(),
                ),
            };
            nodes.insert(id, node);
        }
        Self {
            nodes,
            root: c.root.filter(exists),
        }
    }
}

// ─── Operation builders: entities 1-5, maps 6-7, arrays 8-9 ──────────────────

#[derive(Debug, Clone)]
enum Step {
    Operation(Vec<u8>),
    Take,
    Schema,
    /// Reconnect and receive these operations as the snapshot.
    Resync(Vec<Vec<u8>>),
}

fn op(code: u8, id: i32, operands: &[u8]) -> Vec<u8> {
    let mut out = vec![code];
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(operands);
    out
}

fn value() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        (0i32..3).prop_map(|v| [vec![1], v.to_le_bytes().to_vec()].concat()),
        (1i32..10).prop_map(|v| [vec![5], v.to_le_bytes().to_vec()].concat()),
    ]
}

fn key() -> impl Strategy<Value = Vec<u8>> {
    (0u8..3).prop_map(|k| vec![2, 0, b'k', b'0' + k])
}

fn operation() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        6 => (1i32..6, 0u8..4, value()).prop_map(|(id, f, v)| op(1, id, &[vec![f], v].concat())),
        2 => (1i32..10).prop_map(|id| op(2, id, &[])),
        3 => (6i32..8, key(), value()).prop_map(|(id, k, v)| op(3, id, &[k, v].concat())),
        1 => (6i32..8, key()).prop_map(|(id, k)| op(4, id, &k)),
        3 => (8i32..10, 0u32..4, value())
            .prop_map(|(id, i, v)| op(5, id, &[i.to_le_bytes().to_vec(), v].concat())),
        1 => (8i32..10, 0u32..4).prop_map(|(id, n)| op(6, id, &n.to_le_bytes())),
        1 => (1i32..10).prop_map(|id| op(7, id, &[])),
        1 => (1i32..6, 0u8..4).prop_map(|(id, f)| op(8, id, &[f])),
        1 => (6i32..10).prop_map(|id| op(9, id, &[])),
        1 => (6i32..8).prop_map(|id| op(10, id, &[])),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        12 => operation().prop_map(Step::Operation),
        3 => Just(Step::Take),
        1 => Just(Step::Schema),
        1 => prop::collection::vec(operation(), 0..8).prop_map(Step::Resync),
    ]
}

fn feed(c: &mut ClientState, operation: &[u8]) {
    c.feed_packet(&[&[0x01], operation].concat());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(if cfg!(miri) { 4 } else { 4000 }))]

    #[test]
    fn batches_keep_a_mirror_identical_to_the_core(
        schema_first in any::<bool>(),
        steps in prop::collection::vec(step(), 1..80),
    ) {
        let mut c = ClientState::new();
        c.track_changes();
        if schema_first {
            c.feed_packet(SCHEMA);
        }
        let mut mirror = Mirror::default();
        for step in steps.into_iter().chain([Step::Schema, Step::Take]) {
            match step {
                Step::Operation(operation) => feed(&mut c, &operation),
                Step::Schema => c.feed_packet(SCHEMA),
                Step::Take => {
                    if let Some(batch) = c.take_changes() {
                        mirror.apply(&batch);
                    }
                    let expected = Mirror::expected(&c);
                    prop_assert_eq!(&mirror, &expected);
                    prop_assert!(c.take_changes().is_none(), "a second take must be empty");
                }
                Step::Resync(snapshot) => {
                    c.begin_resync();
                    for operation in snapshot {
                        feed(&mut c, &operation);
                        prop_assert!(c.take_changes().is_none(), "silent while resyncing");
                    }
                    c.feed_packet(SYNC_END);
                }
            }
        }
    }
}

#[test]
fn a_small_update_makes_a_small_batch() {
    let mut c = ClientState::new();
    c.track_changes();
    c.feed_packet(SCHEMA);
    let count: i32 = if cfg!(miri) { 50 } else { 5_000 };
    for id in 1..=count {
        feed(&mut c, &op(1, id, &[0, 1, 1, 0, 0, 0]));
    }
    c.take_changes().expect("initial state");
    feed(&mut c, &op(1, 7, &[0, 1, 2, 0, 0, 0]));
    // count + one FIELD record: type, id, name "a", i32 value.
    assert_eq!(c.take_changes().unwrap().len(), 4 + 1 + 4 + 3 + 5);
    // Receiving the same value again is not a change.
    feed(&mut c, &op(1, 7, &[0, 1, 2, 0, 0, 0]));
    assert!(c.take_changes().is_none());
}

#[test]
fn a_node_removed_and_recreated_is_replaced() {
    let mut c = ClientState::new();
    c.track_changes();
    c.feed_packet(SCHEMA);
    let create = op(1, 3, &[0, 1, 1, 0, 0, 0]);
    feed(&mut c, &create);
    c.take_changes().expect("created");
    // Both operations reach the consumer in one batch: it must see a new object.
    feed(&mut c, &op(2, 3, &[]));
    feed(&mut c, &create);
    let batch = c.take_changes().expect("replaced");
    assert_eq!(batch[4], CHANGE_GONE);
    assert_eq!(batch[4 + 5], CHANGE_NEW);
}
