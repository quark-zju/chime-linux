//! Signed dot products with symmetric activation quantization.
use std::arch::aarch64::{
    vaddvq_f32, vandq_u8, vcvtq_f32_s32, vdotq_s32, vdupq_n_f32, vdupq_n_s32, vdupq_n_u8,
    vfmaq_n_f32, vld1q_s8, vld1q_u8, vreinterpretq_s8_u8, vshrq_n_u8,
};

use super::{GROUP, Matrix};

struct Activation {
    #[cfg(feature = "sdot-residual")]
    residual: [[i8; 16]; 4],
    codes: [[i8; 16]; 4],
    scale: f32,
    sum: f32,
    correction: i32,
}

fn quantize<const BITS: usize>(x: &[f32; GROUP]) -> Activation {
    let scale = x.iter().map(|v| v.abs()).fold(0., f32::max) / 127.;
    let inv = if scale == 0. { 0. } else { scale.recip() };
    let mut codes = [[0; 16]; 4];
    #[cfg(feature = "sdot-residual")]
    let mut residual = [[0; 16]; 4];
    let mut correction = 0;
    // Match low and high nibbles without shuffling weights in each row.
    for (i, v) in x.iter().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        let code = (v * inv).round_ties_even() as i8;
        let (lane, j) = if BITS == 8 {
            (i / 16, i % 16)
        } else {
            (i / 32 * 2 + i % 2, i % 32 / 2)
        };
        codes[lane][j] = code;
        if BITS == 8 {
            correction += i32::from(code)
                * if cfg!(feature = "sdot-residual") {
                    128
                } else {
                    1
                };
        }
        #[cfg(feature = "sdot-residual")]
        {
            // The rounding remainder is in [-0.5,0.5], so 128x fits in i8.
            #[allow(clippy::cast_possible_truncation)]
            let low = ((v * inv - f32::from(code)) * 128.).round_ties_even() as i8;
            residual[lane][j] = low;
            if BITS == 8 {
                correction += i32::from(low);
            }
        }
    }
    Activation {
        codes,
        #[cfg(feature = "sdot-residual")]
        residual,
        scale: if cfg!(feature = "sdot-residual") {
            scale / 128.
        } else {
            scale
        },
        sum: x.iter().sum(),
        // Undo subtracting 128 from unsigned weights across four accumulator lanes.
        correction: correction * 32,
    }
}

pub(super) fn project<const BITS: usize>(
    m: &Matrix<'_, BITS>,
    inputs: &[Vec<f32>],
) -> Option<Vec<Vec<f32>>> {
    if !std::arch::is_aarch64_feature_detected!("dotprod") {
        return None;
    }
    let mut out = Vec::with_capacity(inputs.len());
    for chunk in inputs.chunks(4) {
        // SAFETY: the runtime check above covers every specialization.
        unsafe {
            match chunk.len() {
                1 => rows::<1, BITS>(m, chunk, &mut out),
                2 => rows::<2, BITS>(m, chunk, &mut out),
                3 => rows::<3, BITS>(m, chunk, &mut out),
                _ => rows::<4, BITS>(m, chunk, &mut out),
            }
        }
    }
    Some(out)
}

#[inline]
#[target_feature(enable = "dotprod")]
fn dot4(
    weights: &[std::arch::aarch64::uint8x16_t; 4],
    input: &[[i8; 16]; 4],
) -> std::arch::aarch64::int32x4_t {
    let mut dot = vdupq_n_s32(0);
    for (w, codes) in weights.iter().zip(input) {
        // SAFETY: codes is a full 16-byte array.
        let activation = unsafe { vld1q_s8(codes.as_ptr()) };
        dot = vdotq_s32(dot, vreinterpretq_s8_u8(*w), activation);
    }
    dot
}

#[target_feature(enable = "dotprod")]
fn rows<const N: usize, const BITS: usize>(
    m: &Matrix<'_, BITS>,
    inputs: &[Vec<f32>],
    out: &mut Vec<Vec<f32>>,
) {
    let groups = m.width / GROUP;
    let activations: Vec<[Activation; N]> = (0..groups)
        .map(|g| std::array::from_fn(|i| quantize::<BITS>(&inputs[i].as_chunks::<GROUP>().0[g])))
        .collect();
    let mut result: [Vec<f32>; N] = std::array::from_fn(|_| Vec::with_capacity(m.rows));
    for r in 0..m.rows {
        let mut acc = [vdupq_n_f32(0.); N];
        let mut offsets = [0.; N];
        for ((packed, scale, bias), group) in m.groups(r).zip(&activations) {
            let bytes = packed.as_chunks::<16>().0;
            // SAFETY: each indexed chunk contains exactly 16 readable bytes.
            let (low, high) = unsafe { (vld1q_u8(bytes[0].as_ptr()), vld1q_u8(bytes[1].as_ptr())) };
            let weights = if BITS == 8 {
                use std::arch::aarch64::veorq_u8;
                // SAFETY: a Q8 group contains four complete 16-byte chunks.
                let (third, fourth) =
                    unsafe { (vld1q_u8(bytes[2].as_ptr()), vld1q_u8(bytes[3].as_ptr())) };
                [low, high, third, fourth].map(|v| veorq_u8(v, vdupq_n_u8(128)))
            } else {
                let mask = vdupq_n_u8(15);
                [
                    vandq_u8(low, mask),
                    vshrq_n_u8::<4>(low),
                    vandq_u8(high, mask),
                    vshrq_n_u8::<4>(high),
                ]
            };
            for i in 0..N {
                let x = &group[i];
                let dot = dot4(&weights, &x.codes);
                #[cfg(feature = "sdot-residual")]
                let dot = std::arch::aarch64::vaddq_s32(
                    std::arch::aarch64::vshlq_n_s32::<7>(dot),
                    dot4(&weights, &x.residual),
                );
                let dot = if BITS == 8 {
                    std::arch::aarch64::vaddq_s32(dot, vdupq_n_s32(x.correction))
                } else {
                    dot
                };
                acc[i] = vfmaq_n_f32(acc[i], vcvtq_f32_s32(dot), scale * x.scale);
                offsets[i] += bias * x.sum;
            }
        }
        for i in 0..N {
            result[i].push(vaddvq_f32(acc[i]) + offsets[i]);
        }
    }
    out.extend(result);
}

#[cfg(test)]
#[path = "dot_tests.rs"]
mod tests;
