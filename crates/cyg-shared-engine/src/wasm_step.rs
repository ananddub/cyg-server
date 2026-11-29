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

#[doc(hidden)]
pub struct StepScratch {
    pub vals: Vec<f32>,
    pub cmd: Vec<u8>,
}

impl StepScratch {
    const fn new() -> Self {
        Self {
            vals: Vec::new(),
            cmd: Vec::new(),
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
pub fn run_step(
    vals_len: u32,
    cmd_len: u32,
    entity_id: i32,
    step_fn: impl FnOnce(&mut [f32], &[u8], i32),
) {
    SCRATCH.with(|cell| {
        let mut s = cell.borrow_mut();
        let StepScratch { vals, cmd } = &mut *s;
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
    /// Build the state from the flat values. Missing trailing values are `0.0`.
    fn load(vals: &[f32]) -> Self;
    /// Write the state back into the flat values (extra slots are left untouched).
    fn store(&self, vals: &mut [f32]);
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

/// Export `cyg_vals_buf`, `cyg_cmd_buf`, `cyg_predict_step`, and `cyg_fields`
/// (`cyg_fields_ptr` / `cyg_fields_len`) from a standalone `cdylib` WASM crate so
/// `room.predictWasm(...)` can invoke your Rust `step` directly in the browser.
#[macro_export]
macro_rules! export_predict_step {
    ($state:ty, $input:ty, $step_fn:path) => {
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

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_vals_buf(len: u32) -> *mut f32 {
            $crate::wasm_step::alloc_vals_ptr(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_cmd_buf(len: u32) -> *mut u8 {
            $crate::wasm_step::alloc_cmd_ptr(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn cyg_predict_step(vals_len: u32, cmd_len: u32, _entity_id: i32) {
            $crate::wasm_step::run_typed_step::<$state, $input>(vals_len, cmd_len, $step_fn);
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
