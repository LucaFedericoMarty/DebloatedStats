//! Full load on every logical CPU, with every result checked.
//!
//! Each block rotates many small vectors by a fixed angle, over and over, which
//! keeps the numbers in a normal range. Rounding can make a slightly wrong number
//! right again later, so every number is also added to a checksum when it is read.
//! That finds wrong results as well as numbers that changed while stored. The
//! order matters in that sum, so errors do not cancel out.

#[cfg(target_arch = "x86_64")]
mod avx2;
mod known_answers;
mod reference;
#[cfg(target_arch = "x86_64")]
mod sse2;
mod threads;

use crate::protocol::FromWorker;
use crate::worker::Workload;
use known_answers::{FUSED, SEPARATE};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

/// Numbers per array. Both arrays of two threads fit in the smallest L1 cache of
/// any CPU with AVX2, so the cores never wait for memory.
const LENGTH: usize = 768;
/// Separate checksums, so that adding to them never holds the rotations up.
const SUMS: usize = 16;
const _: () = assert!(LENGTH.is_multiple_of(SUMS));
/// Rotations per block, a few milliseconds of work.
const PASSES: usize = 50_000;

/// Cosine and sine of half a radian, as exact bits so that no compiler or maths
/// library can change them.
const COS: f64 = f64::from_bits(0x3FEC_1528_065B_7D50);
const SIN: f64 = f64::from_bits(0x3FDE_AEE8_744B_05F0);

#[repr(C, align(64))]
#[derive(Clone)]
struct Data {
    x: [f64; LENGTH],
    y: [f64; LENGTH],
    /// Before number `i` of both arrays is used, it goes into sum `i % SUMS`, `x`
    /// first. After each addition the sum is rotated left by 8 bits.
    /// After each pass it is rotated by 13 more: the 8-bit steps of one pass add
    /// up to whole turns, so without this, errors in two passes could cancel out.
    sums: [u64; SUMS],
}

impl Data {
    /// The starting numbers for one of the prepared inputs.
    fn new(input: usize) -> Data {
        // A simple random number generator (splitmix64), so inputs use all bits.
        let mut state = input as u64;
        let mut between_one_and_two = || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            f64::from_bits(1.0_f64.to_bits() | ((z ^ (z >> 31)) >> 12))
        };
        Data {
            x: std::array::from_fn(|_| between_one_and_two()),
            y: std::array::from_fn(|_| between_one_and_two()),
            sums: [0; SUMS],
        }
    }

    /// Boils all bits down to one number. Every step can be undone, so a single
    /// difference can never cancel out.
    fn digest(&self) -> u64 {
        let numbers = self.x.iter().chain(&self.y).map(|n| n.to_bits());
        numbers.chain(self.sums).fold(0, |digest: u64, bits| {
            (digest ^ bits)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .rotate_left(29)
        })
    }
}

/// A way of doing the calculation, with the answers it must give.
#[derive(Clone, Copy)]
struct Kernel {
    name: &'static str,
    rotate: fn(&mut Data, usize),
    answers: &'static [u64; 4],
}

/// Every kernel this CPU can run, heaviest first.
fn kernels() -> Vec<Kernel> {
    let mut kernels = Vec::new();
    #[cfg(target_arch = "x86_64")]
    {
        if avx2::available() {
            kernels.push(Kernel {
                name: "AVX2 and FMA",
                rotate: avx2::rotate,
                answers: &FUSED,
            });
        }
        kernels.push(Kernel {
            name: "SSE2",
            rotate: sse2::rotate,
            answers: &SEPARATE,
        });
    }
    kernels.push(Kernel {
        name: "plain",
        rotate: reference::rotate_separate,
        answers: &SEPARATE,
    });
    kernels
}

impl Kernel {
    /// Calculates one block. Returns whether the result is right.
    fn check_block(&self, input: usize) -> bool {
        let mut data = Data::new(input);
        (self.rotate)(&mut data, PASSES);
        data.digest() == self.answers[input]
    }
}

/// Full load on every logical CPU.
pub struct CpuWorkload {
    kernel: Kernel,
}

impl CpuWorkload {
    /// Chooses the heaviest kernel this CPU can run.
    pub fn new() -> CpuWorkload {
        CpuWorkload {
            kernel: kernels()[0],
        }
    }
}

impl Default for CpuWorkload {
    fn default() -> Self {
        CpuWorkload::new()
    }
}

impl Workload for CpuWorkload {
    fn run(&mut self, stop: &AtomicBool, events: &Sender<FromWorker>) {
        let kernel = self.kernel;
        let blocks = AtomicU64::new(0);
        let wrong = AtomicBool::new(false);
        thread::scope(|scope| {
            for cpu in threads::cpus() {
                let (blocks, wrong) = (&blocks, &wrong);
                scope.spawn(move || {
                    threads::lower_priority();
                    threads::stay_on(cpu);
                    for input in (0..kernel.answers.len()).cycle() {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        if !kernel.check_block(input) {
                            wrong.store(true, Ordering::SeqCst);
                            let detail = format!(
                                "a wrong result on logical CPU {cpu}, using {}",
                                kernel.name
                            );
                            let _ = events.send(FromWorker::CalcError { detail });
                            return;
                        }
                        blocks.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
            while !stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(100));
                let blocks = blocks.load(Ordering::Relaxed);
                let _ = events.send(FromWorker::Progress { blocks });
            }
        });
        // Reached only when every thread has ended.
        if !wrong.load(Ordering::SeqCst) {
            let _ = events.send(FromWorker::Checked);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_kind_of_pc_uses_vector_instructions() {
        assert_ne!(kernels()[0].name, "plain");
    }

    #[test]
    fn stored_answers_match_the_simple_version() {
        for input in 0..4 {
            let mut data = Data::new(input);
            reference::rotate_fused(&mut data, PASSES);
            assert_eq!(data.digest(), FUSED[input], "fused, input {input}");
            let mut data = Data::new(input);
            reference::rotate_separate(&mut data, PASSES);
            assert_eq!(data.digest(), SEPARATE[input], "separate, input {input}");
        }
    }

    #[test]
    fn every_kernel_gives_the_stored_answers() {
        for kernel in kernels() {
            for input in 0..4 {
                assert!(kernel.check_block(input), "{} input {input}", kernel.name);
            }
        }
    }

    #[test]
    fn every_input_is_different() {
        for answers in [FUSED, SEPARATE] {
            for i in 0..4 {
                assert!(!answers[..i].contains(&answers[i]));
            }
        }
    }

    #[test]
    fn one_wrong_bit_anywhere_is_found() {
        // The lowest bit is the hardest: rounding can make the number right again.
        for kernel in kernels() {
            for i in 0..48 {
                let place = i * 16 % LENGTH + i % 16;
                let bit = [0, 1, 51, 62][i % 4];
                let after = PASSES / 48 * i;
                let mut data = Data::new(0);
                (kernel.rotate)(&mut data, after);
                let numbers = if i % 2 == 0 { &mut data.x } else { &mut data.y };
                numbers[place] = f64::from_bits(numbers[place].to_bits() ^ (1 << bit));
                (kernel.rotate)(&mut data, PASSES - after);
                assert_ne!(
                    data.digest(),
                    kernel.answers[0],
                    "{}: bit {bit} of number {place} after {after} passes",
                    kernel.name
                );
            }
        }
    }

    #[test]
    fn numbers_stay_in_a_normal_range() {
        // Very large, tiny or invalid numbers would be slow and prove nothing.
        let mut data = Data::new(0);
        reference::rotate_fused(&mut data, PASSES);
        for (x, y) in data.x.iter().zip(&data.y) {
            let length = x.hypot(*y);
            assert!((0.5..4.0).contains(&length), "{length}");
        }
    }

    /// Prints the answers, for when the calculation is changed on purpose.
    #[test]
    #[ignore = "only for changing the workload"]
    fn print_answers() {
        for (name, rotate) in [
            ("FUSED", reference::rotate_fused as fn(&mut Data, usize)),
            ("SEPARATE", reference::rotate_separate),
        ] {
            println!("pub const {name}: [u64; 4] = [");
            for input in 0..4 {
                let mut data = Data::new(input);
                rotate(&mut data, PASSES);
                println!("    {:#018x},", data.digest());
            }
            println!("];");
        }
    }
}
