//! Graphics cards. Only AMD cards can be read for now; others are listed as
//! not supported.

use super::files::{entries, failure, numbered, read_scaled, read_text};
use super::gpu_metrics::throttled_by_heat;
use super::hwmon::{self, Hwmon};
use ds_core::reading::{Component, Kind, Provider, Reading, SensorId, SensorInfo};
use std::fs;
use std::path::{Path, PathBuf};

const AMD: &str = "1002";

pub struct Gpus {
    root: PathBuf,
    files: Vec<(SensorId, PathBuf, f64)>,
    throttles: Vec<Throttle>,
    unsupported: Vec<SensorId>,
}

struct Throttle {
    id: SensorId,
    metrics: PathBuf,
    /// How many samples found the card slowed down by heat.
    seen: u32,
}

impl Gpus {
    pub fn new(root: PathBuf) -> Self {
        Gpus {
            root,
            files: Vec::new(),
            throttles: Vec::new(),
            unsupported: Vec::new(),
        }
    }

    fn discover_amd(&mut self, address: &str, name: &str, dir: &Path) -> Vec<SensorInfo> {
        let sensor =
            |id: &str| SensorInfo::new(Component::Gpu, address, name, format!("{address}/{id}"));
        // Each entry: sensor, file, and what to divide the file's number by.
        let mut found = vec![
            (
                sensor("usage").measures(Kind::Usage, "Usage").primary(true),
                dir.join("gpu_busy_percent"),
                1.0,
            ),
            (
                sensor("vram used")
                    .measures(Kind::Memory, "VRAM used")
                    .primary(true),
                dir.join("mem_info_vram_used"),
                1.0,
            ),
            (
                sensor("vram total").measures(Kind::Memory, "VRAM total"),
                dir.join("mem_info_vram_total"),
                1.0,
            ),
        ];

        let chip = hwmon::find(&self.root, &["amdgpu"])
            .into_iter()
            .find(|h| h.device == address);
        if let Some(chip) = chip {
            let channels = chip.temperatures();
            // The junction is the hottest point. Older cards only have "edge".
            let main = ["junction", "edge"]
                .into_iter()
                .find(|want| channels.iter().any(|c| c.label == *want));
            for channel in channels {
                let label = match channel.label.as_str() {
                    "edge" => "Edge temperature",
                    "junction" => "Junction temperature",
                    "mem" => "Memory temperature",
                    other => other,
                };
                let info = sensor(&channel.label)
                    .measures(Kind::Temperature, label)
                    .primary(main == Some(channel.label.as_str()))
                    .critical(channel.critical);
                found.push((info, channel.input, 1000.0));
            }
            found.extend(other_channels(&chip, sensor));
        }

        found.retain(|(_, file, _)| file.exists());
        let mut sensors = Vec::new();
        for (info, file, divisor) in found {
            self.files.push((info.id.clone(), file, divisor));
            sensors.push(info);
        }

        let throttle = sensor("throttle")
            .measures(Kind::ThrottleCount, "Thermal throttle events")
            .primary(true);
        self.throttles.push(Throttle {
            id: throttle.id.clone(),
            metrics: dir.join("gpu_metrics"),
            seen: 0,
        });
        sensors.push(throttle);
        sensors
    }
}

fn other_channels(
    chip: &Hwmon,
    sensor: impl Fn(&str) -> SensorInfo,
) -> Vec<(SensorInfo, PathBuf, f64)> {
    let file = |name: &str| chip.dir.join(name);
    let labelled = |name: &str, label: &str| {
        read_text(&file(&format!("{name}_label"))).is_ok_and(|l| l == label)
    };
    let mut found = Vec::new();
    for n in 1..=2 {
        let input = file(&format!("freq{n}_input"));
        if labelled(&format!("freq{n}"), "sclk") {
            let info = sensor("core clock")
                .measures(Kind::Clock, "Core clock")
                .primary(true);
            found.push((info, input, 1e6));
        } else if labelled(&format!("freq{n}"), "mclk") {
            let info = sensor("memory clock").measures(Kind::Clock, "Memory clock");
            found.push((info, input, 1e6));
        }
    }
    // Which of the two exists depends on the card.
    let power = ["power1_average", "power1_input"]
        .map(file)
        .into_iter()
        .find(|f| f.exists());
    if let Some(power) = power {
        found.push((
            sensor("power").measures(Kind::Power, "Power").primary(true),
            power,
            1e6,
        ));
    }
    found.push((
        sensor("fan").measures(Kind::Fan, "Fan").primary(true),
        file("fan1_input"),
        1.0,
    ));
    if labelled("in0", "vddgfx") {
        let info = sensor("voltage")
            .measures(Kind::Voltage, "Core voltage")
            .primary(true);
        found.push((info, file("in0_input"), 1000.0));
    }
    found
}

impl Provider for Gpus {
    fn discover(&mut self) -> Vec<SensorInfo> {
        self.files.clear();
        self.throttles.clear();
        self.unsupported.clear();

        let mut sensors = Vec::new();
        for card in entries(&self.root.join("sys/class/drm")) {
            // Skips display outputs such as `card1-DP-1`.
            if numbered(&card, "card").is_none() {
                continue;
            }
            let dir = card.join("device");
            let Some(address) = fs::read_link(&dir)
                .ok()
                .and_then(|target| Some(target.file_name()?.to_str()?.to_string()))
            else {
                continue;
            };
            let id = |file| {
                read_text(&dir.join(file))
                    .map(|t| t.trim_start_matches("0x").to_string())
                    .ok()
            };
            let (Some(vendor), Some(model)) = (id("vendor"), id("device")) else {
                continue;
            };
            let name = card_name(&self.root, &vendor, &model);
            if vendor == AMD {
                sensors.extend(self.discover_amd(&address, &name, &dir));
            } else {
                let info = SensorInfo::new(
                    Component::Gpu,
                    &address,
                    &name,
                    format!("{address}/unsupported"),
                )
                .measures(Kind::Usage, "This brand");
                self.unsupported.push(info.id.clone());
                sensors.push(info);
            }
        }
        sensors
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        let mut out: Vec<_> = self
            .files
            .iter()
            .map(|(id, file, divisor)| (id.clone(), read_scaled(file, *divisor)))
            .collect();
        for throttle in &mut self.throttles {
            out.push((throttle.id.clone(), throttle.sample()));
        }
        out.extend(
            self.unsupported
                .iter()
                .map(|id| (id.clone(), Reading::NotSupported)),
        );
        out
    }
}

impl Throttle {
    fn sample(&mut self) -> Reading {
        let table = match fs::read(&self.metrics) {
            Ok(table) => table,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Reading::NotSupported,
            Err(e) => return failure(&e),
        };
        match throttled_by_heat(&table) {
            Some(throttled) => {
                self.seen += u32::from(throttled);
                Reading::Value(f64::from(self.seen))
            }
            None => Reading::NotSupported,
        }
    }
}

/// A readable card name, such as "AMD Radeon RX 6600".
fn card_name(root: &Path, vendor: &str, model: &str) -> String {
    let brand = match vendor {
        AMD => "AMD",
        "10de" => "NVIDIA",
        "8086" => "Intel",
        _ => "Unknown",
    };
    let database = fs::read(root.join("usr/share/hwdata/pci.ids")).unwrap_or_default();
    match pci_model(&String::from_utf8_lossy(&database), vendor, model) {
        Some(name) => format!("{brand} {name}"),
        None => format!("{brand} GPU {model}"),
    }
}

/// Looks a device up in the `pci.ids` text. Vendors start a line; their devices
/// follow, indented by one tab.
fn pci_model<'a>(database: &'a str, vendor: &str, model: &str) -> Option<&'a str> {
    let full = database
        .lines()
        .skip_while(|l| {
            !l.strip_prefix(vendor)
                .is_some_and(|rest| rest.starts_with(' '))
        })
        .skip(1)
        .take_while(|l| l.starts_with('\t') || l.starts_with('#') || l.is_empty())
        .find_map(|l| {
            l.strip_prefix('\t')?
                .strip_prefix(model)?
                .strip_prefix("  ")
        })?;
    // "Navi 23 [Radeon RX 6600]" holds the name people know in brackets.
    let marketing = full
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'));
    Some(marketing.map_or(full, |(name, _)| name))
}
