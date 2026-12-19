//! Drive temperatures and speed. Serial numbers are never read.

use super::files::{entries, failure, file_name, read_scaled, read_text};
use super::hwmon;
use ds_core::reading::{Component, Kind, Provider, Reading, SensorId, SensorInfo};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// `/proc/diskstats` always counts in units of 512 bytes.
const SECTOR: f64 = 512.0;

pub struct Storage {
    root: PathBuf,
    temperatures: Vec<(SensorId, PathBuf)>,
    disks: Vec<Disk>,
    last: Option<(Instant, HashMap<String, [f64; 2]>)>,
}

struct Disk {
    /// Name in `/proc/diskstats`, such as `nvme0n1`.
    block: String,
    read: SensorId,
    write: SensorId,
}

impl Storage {
    pub fn new(root: PathBuf) -> Self {
        Storage {
            root,
            temperatures: Vec::new(),
            disks: Vec::new(),
            last: None,
        }
    }
}

impl Provider for Storage {
    fn discover(&mut self) -> Vec<SensorInfo> {
        self.temperatures.clear();
        self.disks.clear();
        let mut found = Vec::new();

        for chip in hwmon::find(&self.root, &["nvme"]) {
            let (address, model) = nvme_identity(&self.root, &chip.device);
            for channel in chip.temperatures() {
                let label = match channel.label.as_str() {
                    "Composite" => "Temperature".to_string(),
                    other => format!("{other} temperature"),
                };
                let info = SensorInfo::new(
                    Component::Storage,
                    &address,
                    &model,
                    format!("{address}/{}", channel.label),
                )
                .primary(channel.label == "Composite")
                .critical(channel.critical)
                .measures(Kind::Temperature, label);
                self.temperatures.push((info.id.clone(), channel.input));
                found.push(info);
            }
        }

        for block in entries(&self.root.join("sys/block")) {
            let name = file_name(&block).to_string();
            let Some((address, model)) = disk_identity(&self.root, &block, &name) else {
                continue;
            };
            // Nearly every drive has a single namespace, "n1".
            let prefix = match name.strip_prefix("nvme").and_then(|n| n.split_once('n')) {
                Some((_, namespace)) if namespace != "1" => format!("{address}/n{namespace}"),
                _ => address.clone(),
            };
            let speed = |action: &str, label: &str| {
                SensorInfo::new(
                    Component::Storage,
                    &address,
                    &model,
                    format!("{prefix}/{action}"),
                )
                .measures(Kind::Throughput, label)
            };
            let (read, write) = (speed("read", "Read speed"), speed("write", "Write speed"));
            self.disks.push(Disk {
                block: name,
                read: read.id.clone(),
                write: write.id.clone(),
            });
            found.extend([read, write]);
        }
        // Keep each drive's temperatures and speeds together.
        found.sort_by(|a, b| a.device.cmp(&b.device));

        self.last = read_sectors(&self.root).ok().map(|s| (Instant::now(), s));
        found
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        let mut out: Vec<_> = self
            .temperatures
            .iter()
            .map(|(id, file)| (id.clone(), read_scaled(file, 1000.0)))
            .collect();

        let now = match read_sectors(&self.root) {
            Ok(sectors) => (Instant::now(), sectors),
            Err(e) => {
                for disk in &self.disks {
                    out.push((disk.read.clone(), failure(&e)));
                    out.push((disk.write.clone(), failure(&e)));
                }
                self.last = None;
                return out;
            }
        };
        for disk in &self.disks {
            let speeds = self.last.as_ref().map(|(at, before)| {
                let seconds = (now.0 - *at).as_secs_f64();
                (seconds, before.get(&disk.block), now.1.get(&disk.block))
            });
            for (i, id) in [&disk.read, &disk.write].into_iter().enumerate() {
                let reading = match speeds {
                    Some((seconds, Some(before), Some(now))) if seconds > 0.0 => {
                        Reading::Value((now[i] - before[i]).max(0.0) * SECTOR / seconds)
                    }
                    Some((_, _, None)) => Reading::Error("drive not found".into()),
                    _ => Reading::Error("no new data yet".into()),
                };
                out.push((id.clone(), reading));
            }
        }
        self.last = Some(now);
        out
    }
}

/// PCI address and model of a controller such as `nvme0`. The address stays the
/// same when the drives are found in a different order.
fn nvme_identity(root: &Path, controller: &str) -> (String, String) {
    let dir = root.join("sys/class/nvme").join(controller);
    let read = |file| read_text(&dir.join(file)).ok().filter(|t| !t.is_empty());
    (
        read("address").unwrap_or_else(|| controller.to_string()),
        read("model").unwrap_or_else(|| "NVMe drive".into()),
    )
}

/// `None` for anything that is not a physical NVMe or SATA/USB drive.
fn disk_identity(root: &Path, block: &Path, name: &str) -> Option<(String, String)> {
    if let Some(rest) = name.strip_prefix("nvme") {
        let (controller, _) = rest.split_once('n')?;
        return Some(nvme_identity(root, &format!("nvme{controller}")));
    }
    name.strip_prefix("sd")?;
    let device = block.join("device");
    let address = file_name(&fs::read_link(&device).ok()?).to_string();
    let model = read_text(&device.join("model")).unwrap_or_else(|_| "Drive".into());
    Some((address, model))
}

/// Sectors read and written so far, per block device.
fn read_sectors(root: &Path) -> io::Result<HashMap<String, [f64; 2]>> {
    let text = read_text(&root.join("proc/diskstats"))?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            let number = |i: usize| fields.get(i)?.parse().ok();
            Some((fields.get(2)?.to_string(), [number(5)?, number(9)?]))
        })
        .collect())
}
