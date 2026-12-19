//! The kernel's `hwmon` sensor folders.

use super::files::{entries, file_name, read_number, read_text};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Hwmon {
    pub dir: PathBuf,
    /// Name of the device it belongs to. Unlike `hwmonN`, it does not depend
    /// on the order drivers were loaded in.
    pub device: String,
}

pub struct Channel {
    pub input: PathBuf,
    pub label: String,
    pub critical: Option<f64>,
}

pub fn find(root: &Path, drivers: &[&str]) -> Vec<Hwmon> {
    entries(&root.join("sys/class/hwmon"))
        .into_iter()
        .filter_map(|dir| {
            let driver = read_text(&dir.join("name")).ok()?;
            let target = fs::read_link(dir.join("device")).ok()?;
            let device = file_name(&target).to_string();
            drivers
                .contains(&driver.as_str())
                .then_some(Hwmon { dir, device })
        })
        .collect()
}

impl Hwmon {
    /// Temperature channels in numeric order, with critical values in °C.
    pub fn temperatures(&self) -> Vec<Channel> {
        let mut numbers: Vec<u32> = entries(&self.dir)
            .iter()
            .filter_map(|p| {
                file_name(p)
                    .strip_prefix("temp")?
                    .strip_suffix("_input")?
                    .parse()
                    .ok()
            })
            .collect();
        numbers.sort_unstable();
        numbers
            .into_iter()
            .map(|n| {
                let file = |suffix| self.dir.join(format!("temp{n}_{suffix}"));
                Channel {
                    input: file("input"),
                    label: read_text(&file("label")).unwrap_or_else(|_| format!("Sensor {n}")),
                    critical: read_number(&file("crit")).ok().map(|v| v / 1000.0),
                }
            })
            .collect()
    }
}
