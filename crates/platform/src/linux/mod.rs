//! Linux sensors, read from `/proc` and `/sys` as a normal user.

mod cpu;
mod files;
mod gpu;
mod gpu_metrics;
mod hwmon;
mod memory;
mod storage;

use ds_core::reading::{Provider, Reading, SensorId, SensorInfo};
use std::path::{Path, PathBuf};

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

/// Whether the PC itself runs on battery. Batteries of mice, headsets and other
/// accessories do not count.
pub fn on_battery(root: &Path) -> bool {
    files::entries(&root.join("sys/class/power_supply"))
        .iter()
        .any(|supply| {
            let is = |file, wanted: &[&str]| {
                files::read_text(&supply.join(file))
                    .is_ok_and(|text| wanted.contains(&text.as_str()))
            };
            is("type", &["Battery", "UPS"])
                && !is("scope", &["Device"])
                && is("status", &["Discharging"])
        })
}

/// Free memory in bytes of the graphics card at a PCI address, if it says.
pub fn free_graphics_memory(root: &Path, pci_address: &str) -> Option<u64> {
    let mut gpus = gpu::Gpus::new(root.to_path_buf());
    gpus.discover();
    let readings = gpus.sample();
    let bytes = |name: &str| {
        let id = SensorId(format!("{pci_address}/{name}"));
        readings.iter().find(|(i, _)| *i == id)?.1.value()
    };
    Some((bytes("vram total")? - bytes("vram used")?).max(0.0) as u64)
}
