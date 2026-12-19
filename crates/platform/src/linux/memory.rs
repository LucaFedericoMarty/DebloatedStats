//! RAM and swap use.

use super::files::{failure, read_text};
use ds_core::reading::{Component, Kind, Provider, Reading, SensorId, SensorInfo};
use std::path::PathBuf;

const SENSORS: [(&str, &str); 4] = [
    ("ram/used", "Used"),
    ("ram/available", "Available"),
    ("ram/total", "Total"),
    ("ram/swap used", "Swap used"),
];

pub struct Memory {
    meminfo: PathBuf,
}

impl Memory {
    pub fn new(root: PathBuf) -> Self {
        Memory {
            meminfo: root.join("proc/meminfo"),
        }
    }
}

impl Provider for Memory {
    fn discover(&mut self) -> Vec<SensorInfo> {
        SENSORS
            .iter()
            .map(|(id, label)| {
                SensorInfo::new(Component::Ram, "ram", "Memory", id.to_string())
                    .measures(Kind::Memory, *label)
                    .primary(*id == "ram/used")
            })
            .collect()
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        let text = read_text(&self.meminfo);
        let bytes = |name: &str| -> Option<f64> {
            let line = text.as_ref().ok()?.lines().find(|l| l.starts_with(name))?;
            let kib: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
            Some(kib * 1024.0)
        };
        let values = [
            bytes("MemTotal:")
                .zip(bytes("MemAvailable:"))
                .map(|(total, free)| total - free),
            bytes("MemAvailable:"),
            bytes("MemTotal:"),
            bytes("SwapTotal:")
                .zip(bytes("SwapFree:"))
                .map(|(total, free)| total - free),
        ];
        SENSORS
            .iter()
            .zip(values)
            .map(|((id, _), value)| {
                let reading = match (&text, value) {
                    (_, Some(v)) => Reading::Value(v),
                    (Err(e), None) => failure(e),
                    (Ok(_), None) => Reading::Error("missing from /proc/meminfo".into()),
                };
                (SensorId(id.to_string()), reading)
            })
            .collect()
    }
}
