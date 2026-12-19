//! The window, and supervision of stress tests.

#[cfg(debug_assertions)]
pub mod drill;
pub mod paths;
pub mod results;
pub mod sampler;
pub mod supervisor;
#[cfg(debug_assertions)]
pub mod trial;
pub mod ui;
