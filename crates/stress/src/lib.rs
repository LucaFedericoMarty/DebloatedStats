//! Stress workloads, and the worker process that runs them.

#[cfg(debug_assertions)]
pub mod dummy;
pub mod protocol;
pub mod worker;
