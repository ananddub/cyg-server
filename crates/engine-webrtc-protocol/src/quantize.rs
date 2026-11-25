//! Fast fixed-point `f32` <-> `i16` quantization for positions and angles.

pub const LEN_SCALE: f32 = 16.0;
pub const ANGLE_SCALE: f32 = 32768.0;

#[inline]
pub fn quantize_len(value: f32) -> i16 {
    (value * LEN_SCALE)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

#[inline]
pub fn dequantize_len(raw: i16) -> f32 {
    raw as f32 / LEN_SCALE
}

#[inline]
pub fn quantize_angle(value: f32) -> i16 {
    const TAU: f32 = std::f32::consts::TAU;
    let mut a = value % TAU;
    if a > std::f32::consts::PI {
        a -= TAU;
    } else if a < -std::f32::consts::PI {
        a += TAU;
    }
    ((a / TAU) * 2.0 * ANGLE_SCALE)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

#[inline]
pub fn dequantize_angle(raw: i16) -> f32 {
    raw as f32 * (std::f32::consts::TAU / (2.0 * ANGLE_SCALE))
}
