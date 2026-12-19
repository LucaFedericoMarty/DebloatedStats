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

/// Whether this PC runs on battery right now.
#[cfg(target_os = "linux")]
pub fn on_battery() -> bool {
    linux::on_battery(std::path::Path::new("/"))
}

/// Operating system and kernel version. Leaves out the computer's name.
#[cfg(target_os = "linux")]
pub fn system() -> String {
    let version = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    format!("Linux {}", version.trim()).trim_end().to_string()
}
