//! Heap-allocation checks for prediction/reconcile hot paths.

use cyg_shared_engine::{InputBuffer, ReconcileOutcome, reconcile};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn add(s: &mut i64, i: &i64, _dt: f32) {
    *s += *i;
}

#[test]
fn reconcile_and_buffer_are_alloc_free_in_steady_state() {
    let _p = dhat::Profiler::builder().testing().build();
    let mut buf = InputBuffer::new(64);
    let mut cur = 0i64;
    for s in 0..64u32 {
        buf.push(s, 0.0, 1i64);
    }
    let before = dhat::HeapStats::get();
    for s in 64..2000u32 {
        buf.push(s, 0.016, 1);
        cur += 1;
        let o = reconcile(&mut cur, i64::from(s) - 10, s.saturating_sub(10), &mut buf, &add, |_, _| true);
        assert!(matches!(o, ReconcileOutcome::Matched { .. }));
    }
    let after = dhat::HeapStats::get();
    dhat::assert_eq!(after.total_blocks, before.total_blocks);
}
