//! VEX-encoded 256-bit dot products for CPUs with AVX-VNNI.
use std::arch::x86_64::{
    __m128i, __m256, __m256i, _mm_add_ps, _mm_add_ss, _mm_cvtss_f32, _mm_max_ps, _mm_max_ss,
    _mm_movehl_ps, _mm_packs_epi16, _mm_setr_epi8, _mm_shuffle_epi8, _mm_shuffle_ps,
    _mm_unpackhi_epi64, _mm_unpacklo_epi64, _mm256_add_ps, _mm256_and_si256, _mm256_andnot_ps,
    _mm256_castps256_ps128, _mm256_castsi256_si128, _mm256_cvtepi32_ps, _mm256_cvtps_epi32,
    _mm256_dpbusd_avx_epi32, _mm256_extractf128_ps, _mm256_extracti128_si256, _mm256_fmadd_ps,
    _mm256_loadu_ps, _mm256_loadu_si256, _mm256_max_ps, _mm256_mul_ps, _mm256_packs_epi32,
    _mm256_permute4x64_epi64, _mm256_set_m128i, _mm256_set1_epi8, _mm256_set1_ps,
    _mm256_setzero_ps, _mm256_setzero_si256, _mm256_srli_epi16,
};
#[cfg(feature = "vnni-residual")]
use std::arch::x86_64::{_mm256_slli_epi32, _mm256_sub_ps};

use super::{GROUP, Matrix};

struct Activation {
    codes: [__m256i; 2],
    #[cfg(feature = "vnni-residual")]
    residual: [__m256i; 2],
    scale: f32,
    sum: f32,
}

#[target_feature(enable = "avx2")]
fn pack16(a: __m256i, b: __m256i) -> __m128i {
    // Packs operate within 128-bit lanes. Put all of a before b.
    let words = _mm256_permute4x64_epi64::<0xd8>(_mm256_packs_epi32(a, b));
    _mm_packs_epi16(
        _mm256_castsi256_si128(words),
        _mm256_extracti128_si256::<1>(words),
    )
}

#[target_feature(enable = "avx2")]
fn pack<const BITS: usize>([a, b, c, d]: [__m128i; 4]) -> [__m256i; 2] {
    if BITS == 8 {
        return [_mm256_set_m128i(b, a), _mm256_set_m128i(d, c)];
    }
    // Match the low and high nibbles without interleaving weights in each row.
    let order = _mm_setr_epi8(0, 2, 4, 6, 8, 10, 12, 14, 1, 3, 5, 7, 9, 11, 13, 15);
    let [a, b, c, d] = [a, b, c, d].map(|v| _mm_shuffle_epi8(v, order));
    [
        _mm256_set_m128i(_mm_unpacklo_epi64(c, d), _mm_unpacklo_epi64(a, b)),
        _mm256_set_m128i(_mm_unpackhi_epi64(c, d), _mm_unpackhi_epi64(a, b)),
    ]
}

#[target_feature(enable = "avx2")]
fn sum(v: __m256) -> f32 {
    let halves = _mm_add_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps::<1>(v));
    let pairs = _mm_add_ps(halves, _mm_movehl_ps(halves, halves));
    _mm_cvtss_f32(_mm_add_ss(pairs, _mm_shuffle_ps::<1>(pairs, pairs)))
}

#[target_feature(enable = "avx2")]
fn quantize<const BITS: usize>(x: &[f32; GROUP]) -> Activation {
    let mut values = [_mm256_setzero_ps(); 8];
    let mut peak = _mm256_setzero_ps();
    let mut total = peak;
    let sign = _mm256_set1_ps(-0.);
    for (v, lanes) in values.iter_mut().zip(x.as_chunks::<8>().0) {
        // SAFETY: each chunk contains eight floats.
        *v = unsafe { _mm256_loadu_ps(lanes.as_ptr()) };
        peak = _mm256_max_ps(peak, _mm256_andnot_ps(sign, *v));
        total = _mm256_add_ps(total, *v);
    }
    let max = _mm_max_ps(
        _mm256_castps256_ps128(peak),
        _mm256_extractf128_ps::<1>(peak),
    );
    let max = _mm_max_ps(max, _mm_movehl_ps(max, max));
    let scale = _mm_cvtss_f32(_mm_max_ss(max, _mm_shuffle_ps::<1>(max, max))) / 127.;
    let inv = _mm256_set1_ps(if scale == 0. { 0. } else { scale.recip() });
    let normalized = values.map(|v| _mm256_mul_ps(v, inv));
    let rounded = normalized.map(|v| _mm256_cvtps_epi32(v));
    let codes = pack::<BITS>(std::array::from_fn(|i| {
        pack16(rounded[2 * i], rounded[2 * i + 1])
    }));
    #[cfg(feature = "vnni-residual")]
    let (residual, scale) = {
        let low: [_; 8] = std::array::from_fn(|i| {
            let fraction = _mm256_sub_ps(normalized[i], _mm256_cvtepi32_ps(rounded[i]));
            _mm256_cvtps_epi32(_mm256_mul_ps(fraction, _mm256_set1_ps(128.)))
        });
        (
            pack::<BITS>(std::array::from_fn(|i| pack16(low[2 * i], low[2 * i + 1]))),
            scale / 128.,
        )
    };
    Activation {
        codes,
        #[cfg(feature = "vnni-residual")]
        residual,
        scale,
        sum: sum(total),
    }
}

#[target_feature(enable = "avx2,avxvnni,fma")]
pub(super) fn rows<const N: usize, const BITS: usize>(
    m: &Matrix<'_, BITS>,
    inputs: &[Vec<f32>],
    out: &mut Vec<Vec<f32>>,
) {
    let groups: Vec<[Activation; N]> = (0..m.width / GROUP)
        .map(|g| std::array::from_fn(|i| quantize::<BITS>(&inputs[i].as_chunks::<GROUP>().0[g])))
        .collect();
    let mut result: [Vec<f32>; N] = std::array::from_fn(|_| Vec::with_capacity(m.rows));
    for r in 0..m.rows {
        let mut acc = [_mm256_setzero_ps(); N];
        let mut offsets = [0.; N];
        for ((packed, scale, bias), group) in m.groups(r).zip(&groups) {
            // SAFETY: both layouts contain at least 32 bytes and Q8 has 64.
            let first = unsafe { _mm256_loadu_si256(packed.as_ptr().cast()) };
            let (lo, hi) = if BITS == 8 {
                (first, unsafe {
                    _mm256_loadu_si256(packed[32..].as_ptr().cast())
                })
            } else {
                let mask = _mm256_set1_epi8(15);
                (
                    _mm256_and_si256(first, mask),
                    _mm256_and_si256(_mm256_srli_epi16::<4>(first), mask),
                )
            };
            for i in 0..N {
                let x = &group[i];
                let dot = _mm256_dpbusd_avx_epi32(_mm256_setzero_si256(), lo, x.codes[0]);
                let dot = _mm256_dpbusd_avx_epi32(dot, hi, x.codes[1]);
                #[cfg(feature = "vnni-residual")]
                let dot = {
                    let dot =
                        _mm256_dpbusd_avx_epi32(_mm256_slli_epi32::<7>(dot), lo, x.residual[0]);
                    _mm256_dpbusd_avx_epi32(dot, hi, x.residual[1])
                };
                acc[i] = _mm256_fmadd_ps(
                    _mm256_cvtepi32_ps(dot),
                    _mm256_set1_ps(scale * x.scale),
                    acc[i],
                );
                offsets[i] += bias * x.sum;
            }
        }
        for i in 0..N {
            result[i].push(sum(acc[i]) + offsets[i]);
        }
    }
    out.extend(result);
}
