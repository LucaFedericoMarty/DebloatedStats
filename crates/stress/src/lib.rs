//! Stress workloads, and the worker process that runs them.

pub mod cpu;
#[cfg(debug_assertions)]
pub mod dummy;
pub mod gpu;
pub mod protocol;
pub mod worker;

/// Increases whenever a workload changes, as results are not comparable then.
pub const TEST_VERSION: u32 = 1;
