//! Browser-side WASM export helper (`export_predict_step!`) so a user's shared Rust
//! step function can be compiled once to a standalone `.wasm` and loaded directly by
//! `cyg-web`'s `room.predictWasm(...)` without rewriting it in JS/TS.
//!
//! Two forms:
//! - **Typed (recommended):** `export_predict_step!(State, Input, step)` with
//!   `fn step(state: &mut State, input: &Input)`. `State: PredictState` (see
//!   [`predict_state!`]) maps named `f32` fields to the flat value list JS passes, and
//!   `Input: PredictInput` decodes the command bytes. A command that fails to decode
//!   leaves the state untouched.
//! - **Raw:** `export_predict_step!(step)` with `fn step(&mut [f32], &[u8], i32)`.

use std::cell::RefCell;

use cyg_wire::WriteExt;

#[doc(hidden)]
pub struct StepScratch {
    pub vals: Vec<f32>,
    pub cmd: Vec<u8>,
    /// The frozen world snapshot of a 3-argument step (see [`PredictWorld`]).
    pub world: Vec<u8>,
}

impl StepScratch {
    const fn new() -> Self {
        Self {
            vals: Vec::new(),
            cmd: Vec::new(),
            world: Vec::new(),
        }
    }
}

thread_local! {
    #[doc(hidden)]
    pub static SCRATCH: RefCell<StepScratch> = const { RefCell::new(StepScratch::new()) };
}

#[doc(hidden)]
pub fn alloc_vals_ptr(len: u32) -> *mut f32 {
    SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        s.vals.resize(len as usize, 0.0);
        s.vals.as_mut_ptr()
    })
}

#[doc(hidden)]
pub fn alloc_cmd_ptr(len: u32) -> *mut u8 {
    SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        s.cmd.resize(len as usize, 0);
        s.cmd.as_mut_ptr()
    })
}

#[doc(hidden)]
pub fn alloc_world_ptr(len: u32) -> *mut u8 {
    SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        s.world.resize(len as usize, 0);
        s.world.as_mut_ptr()
    })
}

#[doc(hidden)]
pub fn run_step(
    vals_len: u32,
    cmd_len: u32,
    entity_id: i32,
    step_fn: impl FnOnce(&mut [f32], &[u8], i32),
) {
    SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        let StepScratch { vals, cmd, .. } = &mut *s;
        let vlen = (vals_len as usize).min(vals.len());
        let clen = (cmd_len as usize).min(cmd.len());
        step_fn(&mut vals[..vlen], &cmd[..clen], entity_id);
    });
}

/// A predicted entity as named `f32` fields.
///
/// The field order is the order of the `fields` array passed to `room.predictWasm(...)`
/// (see [`PredictState::FIELDS`]). Usually implemented with [`predict_state!`].
pub trait PredictState: Sized {
    /// Field names, in the order JS must list them.
    const FIELDS: &'static [&'static str];
    /// Fields that are facings in radians (`#[predict(angle)]`): reconciled the short way round.
    /// Exported as `cyg_angles`, so `room.predictWasm(entity, wasm)` needs no field list at all.
    const ANGLES: &'static [&'static str] = &[];
    /// Build the state from the flat values. Missing trailing values are `0.0`.
    fn load(vals: &[f32]) -> Self;
    /// Write the state back into the flat values (extra slots are left untouched).
    fn store(&self, vals: &mut [f32]);
}

/// A scalar a [`PredictState`] field can be: carried as one `f32` slot. Integers round (and a
/// non-finite slot reads as `0`), `bool` is `!= 0`, `f64` widens, so the simulation's own state
/// struct is the predicted state (no parallel `f32` mirror to keep in step).
pub trait PredictScalar: Copy {
    fn from_slot(v: f32) -> Self;
    fn to_slot(self) -> f32;
}

macro_rules! scalar_float {
    ($($t:ty),+) => {$(
        impl PredictScalar for $t {
            #[inline] fn from_slot(v: f32) -> Self { v as $t }
            #[inline] fn to_slot(self) -> f32 { self as f32 }
        }
    )+};
}
macro_rules! scalar_int {
    ($($t:ty),+) => {$(
        impl PredictScalar for $t {
            #[inline] fn from_slot(v: f32) -> Self { if v.is_finite() { v.round() as $t } else { 0 } }
            #[inline] fn to_slot(self) -> f32 { self as f32 }
        }
    )+};
}
scalar_float!(f32, f64);
scalar_int!(i8, i16, i32, i64, u8, u16, u32, u64);
impl PredictScalar for bool {
    #[inline] fn from_slot(v: f32) -> Self { v != 0.0 }
    #[inline] fn to_slot(self) -> f32 { if self { 1.0 } else { 0.0 } }
}

/// A command decoded from the bytes sent with `pred.command(bytes)`.
pub trait PredictInput: Sized {
    /// `None` for bytes that are not a valid command; the step is then skipped.
    fn decode(cmd: &[u8]) -> Option<Self>;
}

/// Implement [`PredictState`] for a struct of `f32` fields:
/// `predict_state!(Hero { x, y });` (field order = JS `fields` order).
#[macro_export]
macro_rules! predict_state {
    ($ty:ident { $($field:ident),+ $(,)? }) => {
        impl $crate::wasm_step::PredictState for $ty
        where
            $ty: ::core::default::Default,
        {
            const FIELDS: &'static [&'static str] = &[$(stringify!($field)),+];

            fn load(vals: &[f32]) -> Self {
                let mut state = <$ty as ::core::default::Default>::default();
                let mut i = 0usize;
                $(
                    state.$field = vals.get(i).copied().unwrap_or(0.0);
                    i += 1;
                )+
                let _ = i;
                state
            }

            fn store(&self, vals: &mut [f32]) {
                let mut i = 0usize;
                $(
                    if let Some(slot) = vals.get_mut(i) {
                        *slot = self.$field;
                    }
                    i += 1;
                )+
                let _ = i;
            }
        }
    };
}

#[doc(hidden)]
pub fn format_fields_json(fields: &[&str]) -> Vec<u8> {
    let mut out = String::from("[");
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        for ch in f.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    out.push(']');
    out.into_bytes()
}

#[doc(hidden)]
pub fn run_typed_step<S: PredictState, I: PredictInput>(
    vals_len: u32,
    cmd_len: u32,
    step_fn: fn(&mut S, &I),
) {
    run_step(vals_len, cmd_len, 0, |vals, cmd, _| {
        if let Some(input) = I::decode(cmd) {
            let mut state = S::load(vals);
            step_fn(&mut state, &input);
            state.store(vals);
        }
    });
}

/// Read cursor over a world snapshot: the shared [`cyg_wire::Reader`] (little-endian,
/// no allocation, `None` on truncation).
pub type WorldReader<'a> = cyg_wire::Reader<'a>;

/// A value of a world snapshot: a scalar, a struct deriving [`PredictWorld`], or the
/// elements of a bounded `Vec`.
pub trait WorldValue: Sized {
    fn read(r: &mut WorldReader<'_>) -> Option<Self>;
    fn write(&self, out: &mut Vec<u8>);
    /// Append the JSON type descriptor: `"f32"` or `{"fields":[...]}`.
    fn schema(out: &mut String);
}

macro_rules! world_scalar {
    ($($ty:ty),+) => {$(
        impl WorldValue for $ty {
            #[inline]
            fn read(r: &mut WorldReader<'_>) -> Option<Self> {
                r.num::<$ty>()
            }
            #[inline]
            fn write(&self, out: &mut Vec<u8>) {
                out.put_num(*self);
            }
            fn schema(out: &mut String) {
                out.push_str(concat!("\"", stringify!($ty), "\""));
            }
        }
    )+};
}
world_scalar!(f32, f64, u8, u16, u32, u64, i8, i16, i32, i64);

impl WorldValue for bool {
    #[inline]
    fn read(r: &mut WorldReader<'_>) -> Option<Self> {
        r.bool()
    }
    #[inline]
    fn write(&self, out: &mut Vec<u8>) {
        out.put_bool(*self);
    }
    fn schema(out: &mut String) {
        out.push_str("\"bool\"");
    }
}

/// `u16 count` then `count` elements; more than `max` is a malformed snapshot.
pub fn read_vec<T: WorldValue>(r: &mut WorldReader<'_>, max: usize) -> Option<Vec<T>> {
    let count = r.u16()? as usize;
    if count > max {
        return None;
    }
    let mut out = Vec::with_capacity(count.min(256));
    for _ in 0..count {
        out.push(T::read(r)?);
    }
    Some(out)
}

/// The inverse of [`read_vec`]; elements past `max` are dropped.
pub fn write_vec<T: WorldValue>(out: &mut Vec<u8>, items: &[T], max: usize) {
    let n = out.put_count_u16(items.len().min(max));
    for item in &items[..n] {
        item.write(out);
    }
}

/// The frozen, read-only context a 3-argument `#[predict_step]` sees: what the
/// client captured when the input was issued, replayed bit-for-bit on every rollback.
/// Usually derived with `#[derive(PredictWorld)]`.
///
/// ```
/// use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};
///
/// #[derive(Default, PredictState)]
/// struct Hero { x: f32 }
/// #[derive(PredictInput)]
/// enum Input { Step }
/// #[derive(Default, PredictWorld)]
/// struct World { wind: f32 }
///
/// #[predict_step]
/// fn step(hero: &mut Hero, _: &Input, world: &World) { hero.x += world.wind; }
/// # fn main() {}
/// ```
///
/// The world is read-only, and a step takes two or three parameters:
///
/// ```compile_fail
/// use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};
/// #[derive(Default, PredictState)]
/// struct Hero { x: f32 }
/// #[derive(PredictInput)]
/// enum Input { Step }
/// #[derive(Default, PredictWorld)]
/// struct World { wind: f32 }
/// #[predict_step]
/// fn step(hero: &mut Hero, _: &Input, world: &mut World) { world.wind = 1.0; }
/// ```
///
/// ```compile_fail
/// use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};
/// #[derive(Default, PredictState)]
/// struct Hero { x: f32 }
/// #[derive(PredictInput)]
/// enum Input { Step }
/// #[derive(Default, PredictWorld)]
/// struct World { wind: f32 }
/// #[predict_step]
/// fn step(hero: &mut Hero, _: &Input, _: &World, _: &World) {}
/// ```
///
/// A `Vec` needs its bound:
///
/// ```compile_fail
/// use cyg_shared_engine::PredictWorld;
/// #[derive(Default, PredictWorld)]
/// struct World { cars: Vec<u32> }
/// ```
pub trait PredictWorld: WorldValue + Default {
    /// An empty snapshot decodes to `Default` instead of skipping the step.
    const EMPTY_OK: bool = false;

    /// `None` for a truncated or malformed snapshot; the step is then skipped.
    fn decode(buf: &[u8]) -> Option<Self> {
        if buf.is_empty() && Self::EMPTY_OK {
            return Some(Self::default());
        }
        Self::read(&mut WorldReader::new(buf))
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    /// `{"fields":[{"name":..,"type":..}]}`, for the JS encoder.
    fn schema_json() -> String {
        let mut out = String::new();
        Self::schema(&mut out);
        out
    }

    /// FNV-1a of the schema: changes with any field name, type, order or `max`.
    fn schema_version() -> u32 {
        Self::schema_json()
            .bytes()
            .fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
    }
}

#[doc(hidden)]
pub fn run_typed_world_step<S: PredictState, I: PredictInput, W: PredictWorld>(
    vals_len: u32,
    cmd_len: u32,
    world_len: u32,
    step_fn: fn(&mut S, &I, &W),
) {
    SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        let StepScratch { vals, cmd, world } = &mut *s;
        let vlen = (vals_len as usize).min(vals.len());
        let clen = (cmd_len as usize).min(cmd.len());
        let wlen = (world_len as usize).min(world.len());
        let (Some(input), Some(w)) = (I::decode(&cmd[..clen]), W::decode(&world[..wlen])) else {
            return;
        };
        let mut state = S::load(&vals[..vlen]);
        step_fn(&mut state, &input, &w);
        state.store(&mut vals[..vlen]);
    });
}

#[doc(hidden)]
pub fn world_schema_bytes<W: PredictWorld>() -> Vec<u8> {
    W::schema_json().into_bytes()
}

/// `cyg_fields*`, `cyg_vals_buf` and `cyg_cmd_buf` of a typed predict module.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_predict_buffers {
    ($state:ty) => {
        static __CYG_FIELDS_BYTES: ::std::sync::OnceLock<Vec<u8>> = ::std::sync::OnceLock::new();

        fn __cyg_fields_slice() -> &'static [u8] {
            __CYG_FIELDS_BYTES
                .get_or_init(|| {
                    $crate::wasm_step::format_fields_json(
                        <$state as $crate::wasm_step::PredictState>::FIELDS,
                    )
                })
                .as_slice()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_fields_ptr() -> *const u8 {
            __cyg_fields_slice().as_ptr()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_fields_len() -> u32 {
            __cyg_fields_slice().len() as u32
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_fields() -> u64 {
            let s = __cyg_fields_slice();
            ((s.len() as u64) << 32) | (s.as_ptr() as usize as u32 as u64)
        }

        static __CYG_ANGLES_BYTES: ::std::sync::OnceLock<Vec<u8>> = ::std::sync::OnceLock::new();

        fn __cyg_angles_slice() -> &'static [u8] {
            __CYG_ANGLES_BYTES
                .get_or_init(|| {
                    $crate::wasm_step::format_fields_json(
                        <$state as $crate::wasm_step::PredictState>::ANGLES,
                    )
                })
                .as_slice()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_angles_ptr() -> *const u8 {
            __cyg_angles_slice().as_ptr()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_angles_len() -> u32 {
            __cyg_angles_slice().len() as u32
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_vals_buf(len: u32) -> *mut f32 {
            $crate::wasm_step::alloc_vals_ptr(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_cmd_buf(len: u32) -> *mut u8 {
            $crate::wasm_step::alloc_cmd_ptr(len)
        }
    };
}

/// Backing store for the `cyg_predict_events_*` exports (`#[predict_step(events = path)]`): the
/// newest events buffer, kept alive while the browser reads it.
#[doc(hidden)]
pub fn __events_ptr(bytes: Vec<u8>) -> *const u8 {
    thread_local! { static OUT: ::std::cell::RefCell<Vec<u8>> = const { ::std::cell::RefCell::new(Vec::new()) }; }
    OUT.with(|o| {
        let mut o = o.borrow_mut();
        *o = bytes;
        o.as_ptr()
    })
}

/// Exports `cyg_predict_events_ptr` / `cyg_predict_events_len` over `$events: fn() -> Vec<u8>`:
/// what the newest `cyg_predict_step*` set off beyond its state fields. Prefer
/// `#[predict_step(events = path)]` to naming this directly.
#[macro_export]
macro_rules! export_predict_events {
    ($events:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_predict_events_ptr() -> *const u8 {
            $crate::wasm_step::__events_ptr($events())
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_predict_events_len() -> u32 {
            $events().len() as u32
        }
    };
}

/// Export `cyg_vals_buf`, `cyg_cmd_buf`, `cyg_predict_step`, and `cyg_fields`
/// (`cyg_fields_ptr` / `cyg_fields_len`) from a standalone `cdylib` WASM crate so
/// `room.predictWasm(...)` can invoke your Rust `step` directly in the browser.
#[macro_export]
macro_rules! export_predict_step {
    ($state:ty, $input:ty, $step_fn:path) => {
        $crate::__export_predict_buffers!($state);

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_predict_step(vals_len: u32, cmd_len: u32, _entity_id: i32) {
            $crate::wasm_step::run_typed_step::<$state, $input>(vals_len, cmd_len, $step_fn);
        }
    };
    ($state:ty, $input:ty, $world:ty, $step_fn:path) => {
        $crate::__export_predict_buffers!($state);

        // The 2-argument entry point, for a client that does not know about worlds:
        // the step runs with an empty world, which only decodes for
        // `#[predict_world(empty_ok)]`, so it never predicts from a made-up one.
        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_predict_step(vals_len: u32, cmd_len: u32, _entity_id: i32) {
            $crate::wasm_step::run_typed_world_step::<$state, $input, $world>(
                vals_len, cmd_len, 0, $step_fn,
            );
        }

        static __CYG_WORLD_SCHEMA: ::std::sync::OnceLock<Vec<u8>> = ::std::sync::OnceLock::new();

        fn __cyg_world_schema_slice() -> &'static [u8] {
            __CYG_WORLD_SCHEMA
                .get_or_init($crate::wasm_step::world_schema_bytes::<$world>)
                .as_slice()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_world_buf(len: u32) -> *mut u8 {
            $crate::wasm_step::alloc_world_ptr(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_world_schema_ptr() -> *const u8 {
            __cyg_world_schema_slice().as_ptr()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_world_schema_len() -> u32 {
            __cyg_world_schema_slice().len() as u32
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_world_schema_version() -> u32 {
            <$world as $crate::wasm_step::PredictWorld>::schema_version()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_predict_step_world(
            vals_len: u32,
            cmd_len: u32,
            world_len: u32,
            _entity_id: i32,
        ) {
            $crate::wasm_step::run_typed_world_step::<$state, $input, $world>(
                vals_len, cmd_len, world_len, $step_fn,
            );
        }
    };
    ($step_fn:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_vals_buf(len: u32) -> *mut f32 {
            $crate::wasm_step::alloc_vals_ptr(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_cmd_buf(len: u32) -> *mut u8 {
            $crate::wasm_step::alloc_cmd_ptr(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_predict_step(vals_len: u32, cmd_len: u32, entity_id: i32) {
            $crate::wasm_step::run_step(vals_len, cmd_len, entity_id, $step_fn);
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, PartialEq)]
    struct Hero {
        x: f32,
        y: f32,
    }
    predict_state!(Hero { x, y });

    enum Input {
        Move { dx: f32 },
    }

    impl PredictInput for Input {
        fn decode(cmd: &[u8]) -> Option<Self> {
            match cmd.split_first()? {
                (0, rest) => Some(Self::Move {
                    dx: f32::from_le_bytes(rest.get(..4)?.try_into().ok()?),
                }),
                _ => None,
            }
        }
    }

    fn step(hero: &mut Hero, input: &Input) {
        let Input::Move { dx } = input;
        hero.x += dx;
        hero.y += 1.0;
    }

    fn run(vals: &[f32], cmd: &[u8]) -> Vec<f32> {
        let ptr = alloc_vals_ptr(vals.len() as u32);
        let cptr = alloc_cmd_ptr(cmd.len() as u32);
        // SAFETY: the scratch buffers were just resized to these lengths.
        unsafe {
            std::ptr::copy_nonoverlapping(vals.as_ptr(), ptr, vals.len());
            std::ptr::copy_nonoverlapping(cmd.as_ptr(), cptr, cmd.len());
        }
        run_typed_step::<Hero, Input>(vals.len() as u32, cmd.len() as u32, step);
        SCRATCH.with(|c| c.borrow().vals.clone())
    }

    #[test]
    fn predict_state_names_and_roundtrip() {
        assert_eq!(Hero::FIELDS, &["x", "y"]);
        let h = Hero::load(&[3.0, 4.0]);
        assert_eq!(h, Hero { x: 3.0, y: 4.0 });
        let mut out = [0.0; 3];
        out[2] = 9.0;
        h.store(&mut out);
        assert_eq!(out, [3.0, 4.0, 9.0]);
        assert_eq!(Hero::load(&[5.0]), Hero { x: 5.0, y: 0.0 });
    }

    #[test]
    fn typed_step_decodes_and_applies() {
        let mut cmd = vec![0u8];
        cmd.extend_from_slice(&2.5f32.to_le_bytes());
        assert_eq!(run(&[1.0, 1.0], &cmd), vec![3.5, 2.0]);
    }

    #[test]
    fn invalid_command_leaves_state_untouched() {
        assert_eq!(run(&[1.0, 1.0], &[9]), vec![1.0, 1.0]);
        assert_eq!(run(&[1.0, 1.0], &[]), vec![1.0, 1.0]);
        assert_eq!(run(&[1.0, 1.0], &[0, 1]), vec![1.0, 1.0]);
    }
}
