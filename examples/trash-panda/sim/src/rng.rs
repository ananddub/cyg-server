//! Seeded random numbers (`mulberry32` from `town.ts`).

/// `mulberry32(seed)`: a closure-free generator yielding `[0, 1)`.
#[derive(Debug, Clone)]
pub struct Mulberry32 {
    a: u32,
}

impl Mulberry32 {
    pub fn new(seed: u32) -> Self {
        Self { a: seed }
    }

    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        self.a = self.a.wrapping_add(0x6d2b79f5);
        let mut t = self.a;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4294967296.0
    }
}

/// `mulberry32(seed)` as a function value.
pub fn mulberry32(seed: u32) -> Mulberry32 {
    Mulberry32::new(seed)
}
