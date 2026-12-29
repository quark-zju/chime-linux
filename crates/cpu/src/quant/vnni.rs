//! Affine Q4 and Q8 projections using unsigned weights and signed activations.
use std::arch::x86_64::{
    __m512i, _mm256_loadu_si256, _mm512_abs_ps, _mm512_add_ps, _mm512_and_si512,
    _mm512_cvtepi32_ps, _mm512_cvtepu8_epi16, _mm512_cvtps_epi32, _mm512_cvtsepi32_epi8,
    _mm512_dpbusd_epi32, _mm512_fmadd_ps, _mm512_loadu_ps, _mm512_loadu_si512, _mm512_max_ps,
    _mm512_mul_ps, _mm512_or_si512, _mm512_reduce_add_ps, _mm512_reduce_max_ps, _mm512_set1_epi8,
    _mm512_set1_ps, _mm512_setzero_ps, _mm512_setzero_si512, _mm512_slli_epi16,
};

use super::{GROUP, Matrix};

mod avx_vnni;

struct Activation {
    codes: __m512i,
    #[cfg(feature = "vnni-residual")]
    residual: __m512i,
    scale: f32,
    sum: f32,
}

#[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
fn quantize(x: &[f32; GROUP]) -> Activation {
    let mut values = [_mm512_setzero_ps(); 4];
    let mut peak = _mm512_setzero_ps();
    let mut total = peak;
    for (v, lanes) in values.iter_mut().zip(x.as_chunks::<16>().0) {
        // SAFETY: each chunk contains 16 floats, with no alignment requirement.
        *v = unsafe { _mm512_loadu_ps(lanes.as_ptr()) };
        peak = _mm512_max_ps(peak, _mm512_abs_ps(*v));
        total = _mm512_add_ps(total, *v);
    }
    let scale = _mm512_reduce_max_ps(peak) / 127.;
    let inv = _mm512_set1_ps(if scale == 0. { 0. } else { scale.recip() });
    let bytes = values.map(|v| _mm512_cvtsepi32_epi8(_mm512_cvtps_epi32(_mm512_mul_ps(v, inv))));
    // SAFETY: four consecutive 128-bit chunks hold exactly 64 signed codes.
    let codes = unsafe { _mm512_loadu_si512(bytes.as_ptr().cast()) };
    #[cfg(feature = "vnni-residual")]
    let (residual, scale) = {
        use std::arch::x86_64::_mm512_sub_ps;
        // As on ARM, encode the remaining half-step at 128x resolution.
        let low = values.map(|v| {
            let y = _mm512_mul_ps(v, inv);
            let rounded = _mm512_cvtepi32_ps(_mm512_cvtps_epi32(y));
            let fraction = _mm512_mul_ps(_mm512_sub_ps(y, rounded), _mm512_set1_ps(128.));
            _mm512_cvtsepi32_epi8(_mm512_cvtps_epi32(fraction))
        });
        // SAFETY: low has the same 64-byte layout as bytes.
        (
            unsafe { _mm512_loadu_si512(low.as_ptr().cast()) },
            scale / 128.,
        )
    };
    Activation {
        codes,
        #[cfg(feature = "vnni-residual")]
        residual,
        scale,
        sum: _mm512_reduce_add_ps(total),
    }
}

pub(super) fn project<const BITS: usize>(
    m: &Matrix<'_, BITS>,
    inputs: &[Vec<f32>],
) -> Option<Vec<Vec<f32>>> {
    let wide = is_x86_feature_detected!("avx512f")
        && is_x86_feature_detected!("avx512bw")
        && is_x86_feature_detected!("avx512vnni");
    if !(wide
        || (is_x86_feature_detected!("avxvnni")
            && is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("fma")))
    {
        return None;
    }
    let mut out = Vec::with_capacity(inputs.len());
    for chunk in inputs.chunks(6) {
        // SAFETY: all target features are checked above.
        unsafe {
            match chunk.len() {
                1 => rows::<1, BITS>(m, chunk, &mut out, wide),
                2 => rows::<2, BITS>(m, chunk, &mut out, wide),
                3 => rows::<3, BITS>(m, chunk, &mut out, wide),
                4 => rows::<4, BITS>(m, chunk, &mut out, wide),
                5 => rows::<5, BITS>(m, chunk, &mut out, wide),
                _ => rows::<6, BITS>(m, chunk, &mut out, wide),
            }
        }
    }
    Some(out)
}

unsafe fn rows<const N: usize, const BITS: usize>(
    m: &Matrix<'_, BITS>,
    inputs: &[Vec<f32>],
    out: &mut Vec<Vec<f32>>,
    wide: bool,
) {
    // SAFETY: the caller checked the features for the selected kernel.
    unsafe {
        if wide {
            avx512_rows::<N, BITS>(m, inputs, out);
        } else {
            avx_vnni::rows::<N, BITS>(m, inputs, out);
        }
    }
}

#[target_feature(enable = "avx512f,avx512bw,avx512vnni")]
fn avx512_rows<const N: usize, const BITS: usize>(
    m: &Matrix<'_, BITS>,
    inputs: &[Vec<f32>],
    out: &mut Vec<Vec<f32>>,
) {
    let groups: Vec<[Activation; N]> = (0..m.width / GROUP)
        .map(|g| std::array::from_fn(|i| quantize(&inputs[i].as_chunks::<GROUP>().0[g])))
        .collect();
    let mut result: [Vec<f32>; N] = std::array::from_fn(|_| Vec::with_capacity(m.rows));
    for r in 0..m.rows {
        let mut acc = [_mm512_setzero_ps(); N];
        let mut offsets = [0.; N];
        for ((packed, scale, bias), group) in m.groups(r).zip(&groups) {
            let weights = if BITS == 8 {
                // SAFETY: a Q8 group is 64 contiguous unsigned bytes.
                unsafe { _mm512_loadu_si512(packed.as_ptr().cast()) }
            } else {
                // SAFETY: a validated 64-element Q4 group contains 32 bytes.
                let bytes =
                    _mm512_cvtepu8_epi16(unsafe { _mm256_loadu_si256(packed.as_ptr().cast()) });
                _mm512_and_si512(
                    _mm512_or_si512(bytes, _mm512_slli_epi16::<4>(bytes)),
                    _mm512_set1_epi8(15),
                )
            };
            for i in 0..N {
                let x = &group[i];
                let dot = _mm512_dpbusd_epi32(_mm512_setzero_si512(), weights, x.codes);
                #[cfg(feature = "vnni-residual")]
                let dot = _mm512_dpbusd_epi32(
                    std::arch::x86_64::_mm512_slli_epi32::<7>(dot),
                    weights,
                    x.residual,
                );
                acc[i] = _mm512_fmadd_ps(
                    _mm512_cvtepi32_ps(dot),
                    _mm512_set1_ps(scale * x.scale),
                    acc[i],
                );
                offsets[i] += bias * x.sum;
            }
        }
        for i in 0..N {
            result[i].push(_mm512_reduce_add_ps(acc[i]) + offsets[i]);
        }
    }
    out.extend(result);
}

#[cfg(test)]
#[path = "dot_tests.rs"]
mod tests;
