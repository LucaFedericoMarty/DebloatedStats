//! The calculation in its simplest form, one number at a time. The stored
//! answers come from here.

use super::{COS, Data, SIN, SUMS};

/// Rounds once per multiply-and-add, like FMA instructions. Only used to check
/// the stored answers: without FMA instructions this is very slow.
#[cfg(test)]
pub fn rotate_fused(data: &mut Data, passes: usize) {
    rotate(data, passes, |x, y| {
        (COS.mul_add(x, -(SIN * y)), SIN.mul_add(x, COS * y))
    });
}

/// Rounds after every step, like CPUs without FMA.
pub fn rotate_separate(data: &mut Data, passes: usize) {
    rotate(data, passes, |x, y| (COS * x - SIN * y, SIN * x + COS * y));
}

fn rotate(data: &mut Data, passes: usize, step: impl Fn(f64, f64) -> (f64, f64)) {
    for _ in 0..passes {
        for (i, (x, y)) in data.x.iter_mut().zip(&mut data.y).enumerate() {
            let sum = &mut data.sums[i % SUMS];
            for number in [*x, *y] {
                *sum = sum.wrapping_add(number.to_bits()).rotate_left(8);
            }
            (*x, *y) = step(*x, *y);
        }
        for sum in &mut data.sums {
            *sum = sum.rotate_left(13);
        }
    }
}
