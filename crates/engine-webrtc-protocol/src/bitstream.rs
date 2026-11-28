//! Fractional bit-packed stream serialization (Quake 3 / Gaffer model).
//! Enables sub-byte bit packing, bounded float quantization, and compact entity deltas.

/// Fractional bit writer packing arbitrary bit lengths into a contiguous byte vector.
#[derive(Debug, Clone, Default)]
pub struct BitWriter {
    buffer: Vec<u8>,
    scratch: u64,
    scratch_bits: usize,
    total_bits: usize,
}

impl BitWriter {
    /// Create a new bit writer with default capacity.
    pub fn new() -> Self {
        Self::with_capacity(64)
    }

    /// Create a new bit writer with pre-allocated byte capacity.
    pub fn with_capacity(capacity_bytes: usize) -> Self {
        Self {
            buffer: Vec::with_capacity(capacity_bytes),
            scratch: 0,
            scratch_bits: 0,
            total_bits: 0,
        }
    }

    /// Total number of bits written so far.
    #[inline]
    pub fn total_bits(&self) -> usize {
        self.total_bits
    }

    /// Number of flushed bytes currently in the buffer (excluding un-flushed partial scratch bits).
    #[inline]
    pub fn flushed_bytes(&self) -> usize {
        self.buffer.len()
    }

    /// Total size in bytes when padded to the next byte boundary.
    #[inline]
    pub fn total_bytes(&self) -> usize {
        (self.total_bits + 7) / 8
    }

    /// Reset the bit writer for reuse without releasing its allocated capacity.
    #[inline]
    pub fn clear(&mut self) {
        self.buffer.clear();
        self.scratch = 0;
        self.scratch_bits = 0;
        self.total_bits = 0;
    }

    /// Write a single boolean bit (`1` or `0`).
    #[inline]
    pub fn write_bit(&mut self, bit: bool) {
        self.write_bits(if bit { 1 } else { 0 }, 1);
    }

    /// Write an unsigned integer using `num_bits` (1 to 64 bits).
    pub fn write_bits(&mut self, value: u64, num_bits: usize) {
        if num_bits == 0 {
            return;
        }
        assert!(num_bits <= 64, "cannot write more than 64 bits in one call");

        let mask = if num_bits == 64 {
            u64::MAX
        } else {
            (1u64 << num_bits) - 1
        };
        let val = value & mask;

        if self.scratch_bits + num_bits <= 64 {
            self.scratch |= val << self.scratch_bits;
            self.scratch_bits += num_bits;
            while self.scratch_bits >= 8 {
                self.buffer.push(self.scratch as u8);
                self.scratch >>= 8;
                self.scratch_bits -= 8;
            }
        } else {
            // Fill remainder of 64-bit scratch accumulator
            let bits_to_fill = 64 - self.scratch_bits;
            let fill_mask = (1u64 << bits_to_fill) - 1;
            self.scratch |= (val & fill_mask) << self.scratch_bits;
            for _ in 0..8 {
                self.buffer.push(self.scratch as u8);
                self.scratch >>= 8;
            }
            // Put remaining bits into the freshly flushed accumulator
            let remaining_bits = num_bits - bits_to_fill;
            self.scratch = val >> bits_to_fill;
            self.scratch_bits = remaining_bits;
            while self.scratch_bits >= 8 {
                self.buffer.push(self.scratch as u8);
                self.scratch >>= 8;
                self.scratch_bits -= 8;
            }
        }
        self.total_bits += num_bits;
    }

    /// Write a signed two's complement integer using `num_bits` (1 to 64 bits).
    pub fn write_signed_bits(&mut self, value: i64, num_bits: usize) {
        let mask = if num_bits == 64 {
            u64::MAX
        } else {
            (1u64 << num_bits) - 1
        };
        let unsigned = (value as u64) & mask;
        self.write_bits(unsigned, num_bits);
    }

    /// Write an 8-bit unsigned byte.
    #[inline]
    pub fn write_u8(&mut self, val: u8) {
        self.write_bits(val as u64, 8);
    }

    /// Write an unsigned 16-bit integer using `bits` (1..=16).
    #[inline]
    pub fn write_u16(&mut self, val: u16, bits: usize) {
        debug_assert!(bits <= 16);
        self.write_bits(val as u64, bits);
    }

    /// Write an unsigned 32-bit integer using `bits` (1..=32).
    #[inline]
    pub fn write_u32(&mut self, val: u32, bits: usize) {
        debug_assert!(bits <= 32);
        self.write_bits(val as u64, bits);
    }

    /// Write an unaligned byte slice directly into the bitstream.
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u8(b);
        }
    }

    /// Quantize a bounded `f32` within `[min, max]` into `bits` (Gaffer on Games model).
    pub fn write_float_quantized(&mut self, val: f32, min: f32, max: f32, bits: usize) {
        assert!(bits >= 1 && bits <= 32, "quantized float bits must be between 1 and 32");
        assert!(max > min, "max must be strictly greater than min");
        let max_int = ((1u64 << bits) - 1) as f32;
        let clamped = val.clamp(min, max);
        let norm = (clamped - min) / (max - min);
        let quant = (norm * max_int).round() as u64;
        self.write_bits(quant, bits);
    }

    /// Quantize a 3D vector `[f32; 3]` using `bits_per_axis` (e.g. 14 bits * 3 = 42 bits = ~5.25 bytes).
    pub fn write_vec3_quantized(&mut self, vec: [f32; 3], min: f32, max: f32, bits_per_axis: usize) {
        for &axis in &vec {
            self.write_float_quantized(axis, min, max, bits_per_axis);
        }
    }

    /// Flush any remaining partial bits into the buffer, padded with zeros to the next byte boundary.
    pub fn flush(&mut self) -> &[u8] {
        if self.scratch_bits > 0 {
            self.buffer.push(self.scratch as u8);
            self.scratch = 0;
            self.scratch_bits = 0;
        }
        &self.buffer
    }

    /// Consume the writer and return the completed byte buffer.
    pub fn finish(mut self) -> Vec<u8> {
        self.flush();
        self.buffer
    }
}

/// Fractional bit reader reading arbitrary bit lengths from a byte slice.
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    buffer: &'a [u8],
    cursor: usize,
    scratch: u128,
    scratch_bits: usize,
    total_bits_read: usize,
}

impl<'a> BitReader<'a> {
    /// Create a new bit reader reading from `buffer`.
    pub fn new(buffer: &'a [u8]) -> Self {
        Self {
            buffer,
            cursor: 0,
            scratch: 0,
            scratch_bits: 0,
            total_bits_read: 0,
        }
    }

    /// Total number of bits read so far.
    #[inline]
    pub fn total_bits_read(&self) -> usize {
        self.total_bits_read
    }

    /// Approximate number of bits remaining in the buffer.
    #[inline]
    pub fn bits_remaining(&self) -> usize {
        let unread_bytes = self.buffer.len().saturating_sub(self.cursor);
        self.scratch_bits + unread_bytes * 8
    }

    /// Read an unsigned integer of `num_bits` (1 to 64 bits). Returns `None` if EOF.
    pub fn read_bits(&mut self, num_bits: usize) -> Option<u64> {
        if num_bits == 0 {
            return Some(0);
        }
        if num_bits > 64 {
            return None;
        }

        // Pull bytes from buffer into 128-bit scratch until we have at least num_bits or hit EOF.
        // Using u128 prevents bit loss when scratch_bits (up to 63) + 8 exceeds 64 bits.
        while self.scratch_bits < num_bits && self.cursor < self.buffer.len() {
            self.scratch |= (self.buffer[self.cursor] as u128) << self.scratch_bits;
            self.cursor += 1;
            self.scratch_bits += 8;
        }

        if self.scratch_bits < num_bits {
            return None;
        }

        let mask = if num_bits == 64 {
            u64::MAX
        } else {
            (1u64 << num_bits) - 1
        };
        let val = (self.scratch & (mask as u128)) as u64;
        self.scratch >>= num_bits;
        self.scratch_bits -= num_bits;
        self.total_bits_read += num_bits;
        Some(val)
    }

    /// Read a single boolean bit.
    #[inline]
    pub fn read_bit(&mut self) -> Option<bool> {
        self.read_bits(1).map(|v| v != 0)
    }

    /// Read a signed two's complement integer of `num_bits` (1 to 64 bits).
    pub fn read_signed_bits(&mut self, num_bits: usize) -> Option<i64> {
        assert!(num_bits >= 1 && num_bits <= 64);
        let raw = self.read_bits(num_bits)?;
        let sign_bit = 1u64 << (num_bits - 1);
        if (raw & sign_bit) != 0 {
            // Sign extend negative number
            if num_bits == 64 {
                Some(raw as i64)
            } else {
                Some((raw | (!0u64 << num_bits)) as i64)
            }
        } else {
            Some(raw as i64)
        }
    }

    /// Read an 8-bit unsigned byte.
    #[inline]
    pub fn read_u8(&mut self) -> Option<u8> {
        self.read_bits(8).map(|v| v as u8)
    }

    /// Read an unsigned 16-bit integer using `bits` (1..=16).
    #[inline]
    pub fn read_u16(&mut self, bits: usize) -> Option<u16> {
        debug_assert!(bits <= 16);
        self.read_bits(bits).map(|v| v as u16)
    }

    /// Read an unsigned 32-bit integer using `bits` (1..=32).
    #[inline]
    pub fn read_u32(&mut self, bits: usize) -> Option<u32> {
        debug_assert!(bits <= 32);
        self.read_bits(bits).map(|v| v as u32)
    }

    /// Read `len` unaligned bytes from the bitstream.
    pub fn read_bytes(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.read_u8()?);
        }
        Some(out)
    }

    /// Dequantize a bounded `f32` within `[min, max]` from `bits`.
    pub fn read_float_quantized(&mut self, min: f32, max: f32, bits: usize) -> Option<f32> {
        if bits < 1 || bits > 32 || max <= min {
            return None;
        }
        let quant = self.read_bits(bits)?;
        let max_int = ((1u64 << bits) - 1) as f32;
        let norm = (quant as f32) / max_int;
        Some(min + norm * (max - min))
    }

    /// Dequantize a 3D vector `[f32; 3]` using `bits_per_axis`.
    pub fn read_vec3_quantized(&mut self, min: f32, max: f32, bits_per_axis: usize) -> Option<[f32; 3]> {
        let x = self.read_float_quantized(min, max, bits_per_axis)?;
        let y = self.read_float_quantized(min, max, bits_per_axis)?;
        let z = self.read_float_quantized(min, max, bits_per_axis)?;
        Some([x, y, z])
    }
}
