//! Two numbers at a time, with SSE2, which every x86-64 CPU has.

use super::{COS, Data, LENGTH, SIN, SUMS};
use std::arch::x86_64::{
    __m128d, __m128i, _mm_add_epi64, _mm_add_pd, _mm_castpd_si128, _mm_load_pd, _mm_load_si128,
    _mm_mul_pd, _mm_or_si128, _mm_set1_pd, _mm_slli_epi64, _mm_srli_epi64, _mm_store_pd,
    _mm_store_si128, _mm_sub_pd,
};

const LANES: usize = 2;
/// Vectors that make up one set of checksums.
const GROUP: usize = SUMS / LANES;
const _: () = assert!(SUMS.is_multiple_of(LANES) && LENGTH.is_multiple_of(SUMS));

pub fn rotate(data: &mut Data, passes: usize) {
    // SAFETY: SSE2 is part of x86-64 itself.
    unsafe { rotate_with_features(data, passes) }
}

#[target_feature(enable = "sse2")]
fn rotate_with_features(data: &mut Data, passes: usize) {
    let (cos, sin) = (_mm_set1_pd(COS), _mm_set1_pd(SIN));
    let (xs, ys) = (data.x.as_mut_ptr(), data.y.as_mut_ptr());
    let saved = data.sums.as_mut_ptr().cast::<__m128i>();
    // SAFETY: `sums` holds exactly GROUP vectors. It starts at a multiple of 64
    // bytes, as `Data` is aligned to 64 and the arrays before it are multiples of
    // 64 bytes long.
    let mut sums: [__m128i; GROUP] =
        std::array::from_fn(|k| unsafe { _mm_load_si128(saved.add(k)) });
    for _ in 0..passes {
        for start in (0..LENGTH).step_by(SUMS) {
            for (k, sum) in sums.iter_mut().enumerate() {
                let i = start + k * LANES;
                // SAFETY: `start + SUMS <= LENGTH` and `k < GROUP`, so
                // `i + LANES <= LENGTH` and all accesses stay inside the arrays.
                // `i` is even and the arrays start at multiples of 64 bytes, so
                // every access is aligned to 16 bytes. The arrays do not overlap.
                let (x, y) = unsafe {
                    let (x, y) = (_mm_load_pd(xs.add(i)), _mm_load_pd(ys.add(i)));
                    let new_x = _mm_sub_pd(_mm_mul_pd(cos, x), _mm_mul_pd(sin, y));
                    let new_y = _mm_add_pd(_mm_mul_pd(sin, x), _mm_mul_pd(cos, y));
                    _mm_store_pd(xs.add(i), new_x);
                    _mm_store_pd(ys.add(i), new_y);
                    (x, y)
                };
                *sum = add(add(*sum, x), y);
            }
        }
        for sum in &mut sums {
            *sum = _mm_or_si128(_mm_slli_epi64::<13>(*sum), _mm_srli_epi64::<51>(*sum));
        }
    }
    for (k, sum) in sums.into_iter().enumerate() {
        // SAFETY: as for loading them above.
        unsafe { _mm_store_si128(saved.add(k), sum) }
    }
}

/// Adds the bits of the numbers, then rotates each sum left by 8 bits.
#[target_feature(enable = "sse2")]
#[inline]
fn add(sum: __m128i, numbers: __m128d) -> __m128i {
    let sum = _mm_add_epi64(sum, _mm_castpd_si128(numbers));
    _mm_or_si128(_mm_slli_epi64::<8>(sum), _mm_srli_epi64::<56>(sum))
}
