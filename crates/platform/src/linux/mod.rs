//! Linux sensors, read from `/proc` and `/sys` as a normal user.

mod cpu;
mod files;
mod gpu;
mod gpu_metrics;
mod hwmon;
mod memory;
mod storage;

use ds_core::reading::{Provider, Reading, SensorId, SensorInfo};
use std::path::PathBuf;

/// Every Linux sensor this program knows about.
pub struct LinuxProvider {
    parts: Vec<Box<dyn Provider>>,
}

impl LinuxProvider {
    /// `root` is `/`, or a folder holding a saved copy of the system files.
    pub fn new(root: PathBuf) -> Self {
        LinuxProvider {
            parts: vec![
                Box::new(cpu::Cpu::new(root.clone())),
                Box::new(gpu::Gpus::new(root.clone())),
                Box::new(memory::Memory::new(root.clone())),
                Box::new(storage::Storage::new(root)),
            ],
        }
    }
}

impl Provider for LinuxProvider {
    fn discover(&mut self) -> Vec<SensorInfo> {
        self.parts.iter_mut().flat_map(|p| p.discover()).collect()
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        self.parts.iter_mut().flat_map(|p| p.sample()).collect()
    }
}
