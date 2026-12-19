//! Sensor access. One module per operating system, all behind
//! [`ds_core::reading::Provider`].

use ds_core::reading::Provider;

#[cfg(target_os = "linux")]
pub mod linux;

/// The sensors of the PC this runs on.
#[cfg(target_os = "linux")]
pub fn provider() -> Box<dyn Provider> {
    Box::new(linux::LinuxProvider::new("/".into()))
}
