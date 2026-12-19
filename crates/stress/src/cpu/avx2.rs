//! Four numbers at a time, with AVX2 and FMA.

use super::{COS, Data, LENGTH, SIN, SUMS};
use std::arch::x86_64::{
    __m256d, __m256i, _mm256_add_epi64, _mm256_castpd_si256, _mm256_fmadd_pd, _mm256_fmsub_pd,
    _mm256_load_pd, _mm256_load_si256, _mm256_mul_pd, _mm256_or_si256, _mm256_set_epi64x,
    _mm256_set1_pd, _mm256_shuffle_epi8, _mm256_slli_epi64, _mm256_srli_epi64, _mm256_store_pd,
    _mm256_store_si256,
};

const LANES: usize = 4;
/// Vectors that make up one set of checksums.
const GROUP: usize = SUMS / LANES;
const _: () = assert!(SUMS.is_multiple_of(LANES) && LENGTH.is_multiple_of(SUMS));

pub fn available() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")
}

pub fn rotate(data: &mut Data, passes: usize) {
    assert!(available());
    // SAFETY: the line above made sure that this CPU has both features.
    unsafe { rotate_with_features(data, passes) }
}

#[target_feature(enable = "avx2,fma")]
fn rotate_with_features(data: &mut Data, passes: usize) {
    let (cos, sin) = (_mm256_set1_pd(COS), _mm256_set1_pd(SIN));
    let (xs, ys) = (data.x.as_mut_ptr(), data.y.as_mut_ptr());
    let saved = data.sums.as_mut_ptr().cast::<__m256i>();
    // SAFETY: `sums` holds exactly GROUP vectors. It starts at a multiple of 64
    // bytes, as `Data` is aligned to 64 and the arrays before it are multiples of
    // 64 bytes long.
    let mut sums: [__m256i; GROUP] =
        std::array::from_fn(|k| unsafe { _mm256_load_si256(saved.add(k)) });
    for _ in 0..passes {
        for start in (0..LENGTH).step_by(SUMS) {
            for (k, sum) in sums.iter_mut().enumerate() {
                let i = start + k * LANES;
                // SAFETY: `start + SUMS <= LENGTH` and `k < GROUP`, so
                // `i + LANES <= LENGTH` and all accesses stay inside the arrays.
                // `i` is a multiple of 4 and the arrays start at multiples of 64
                // bytes, so every access is aligned to 32 bytes. The arrays do
                // not overlap.
                let (x, y) = unsafe {
                    let (x, y) = (_mm256_load_pd(xs.add(i)), _mm256_load_pd(ys.add(i)));
                    let new_x = _mm256_fmsub_pd(cos, x, _mm256_mul_pd(sin, y));
                    let new_y = _mm256_fmadd_pd(sin, x, _mm256_mul_pd(cos, y));
                    _mm256_store_pd(xs.add(i), new_x);
                    _mm256_store_pd(ys.add(i), new_y);
                    (x, y)
                };
                *sum = add(add(*sum, x), y);
            }
        }
        for sum in &mut sums {
            let (high, low) = (_mm256_slli_epi64::<13>(*sum), _mm256_srli_epi64::<51>(*sum));
            *sum = _mm256_or_si256(high, low);
        }
    }
    for (k, sum) in sums.into_iter().enumerate() {
        // SAFETY: as for loading them above.
        unsafe { _mm256_store_si256(saved.add(k), sum) }
    }
}

/// Adds the bits of the numbers, then rotates each sum left by 8 bits.
#[target_feature(enable = "avx2,fma")]
#[inline]
fn add(sum: __m256i, numbers: __m256d) -> __m256i {
    // Moves every byte up by one place, and the highest byte to the bottom.
    let rotation = _mm256_set_epi64x(
        0x0E0D_0C0B_0A09_080F,
        0x0605_0403_0201_0007,
        0x0E0D_0C0B_0A09_080F,
        0x0605_0403_0201_0007,
    );
    _mm256_shuffle_epi8(
        _mm256_add_epi64(sum, _mm256_castpd_si256(numbers)),
        rotation,
    )
}
