//! Pure, import-free deterministic simulation shared verbatim by the native
//! test (via `#[path]`) and the wasm32 guest. Only IEEE-exact float ops are
//! used (`+ - * /`, `sqrt`, `abs`, `min`, `max`); no libm transcendentals.

pub const N: usize = 16;

#[derive(Clone)]
pub struct Sim {
    rng: u64,
    pos: [[f32; 2]; N],
    vel: [[f32; 2]; N],
    tick: u64,
}

fn canon(x: f32) -> u32 {
    if x.is_nan() { 0x7fc0_0000 } else { x.to_bits() }
}

fn fnv(h: &mut u64, v: u64) {
    for b in v.to_le_bytes() {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

impl Sim {
    pub fn new(seed: u64) -> Self {
        let mut s = Sim { rng: seed | 1, pos: [[0.0; 2]; N], vel: [[0.0; 2]; N], tick: 0 };
        for i in 0..N {
            s.pos[i] = [i as f32, (i * i) as f32 * 0.5];
            s.vel[i] = [s.unit(), s.unit()];
        }
        s
    }

    fn next(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 - 0.5
    }

    /// One fixed-order simulation tick driven by an arbitrary-bit-pattern input.
    pub fn step(&mut self, kind: u32, a: f32, b: f32) {
        let target = (self.next() % N as u64) as usize;
        match kind % 5 {
            0 => {
                self.vel[target][0] += a;
                self.vel[target][1] += b;
            }
            1 => {
                // Division and sqrt of arbitrary input: inf / NaN producers.
                self.vel[target][0] = a / b;
                self.vel[target][1] = (a * b).sqrt();
            }
            2 => {
                for i in 0..N {
                    let d = self.pos[i][0] - a;
                    self.vel[i][1] += d * b;
                }
            }
            3 => self.rng ^= u64::from(a.to_bits()) << 32 | u64::from(b.to_bits()),
            _ => {
                for i in (0..N).rev() {
                    self.pos[i][0] = self.pos[i][0].min(a).max(-b.abs());
                }
            }
        }
        let dt = 1.0 / 60.0;
        for i in 0..N {
            for k in 0..2 {
                self.pos[i][k] += self.vel[i][k] * dt;
                self.vel[i][k] *= 0.999;
            }
        }
        self.tick += 1;
    }

    /// FNV-1a over canonicalised state, in index order.
    pub fn hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        fnv(&mut h, self.tick);
        fnv(&mut h, self.rng);
        for i in 0..N {
            for k in 0..2 {
                fnv(&mut h, u64::from(canon(self.pos[i][k])));
                fnv(&mut h, u64::from(canon(self.vel[i][k])));
            }
        }
        h
    }
}
