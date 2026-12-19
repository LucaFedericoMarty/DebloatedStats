//! CPU usage, clocks, temperatures, throttling and power.

use super::files::{entries, failure, numbered, read_number, read_scaled, read_text};
use super::hwmon;
use ds_core::reading::{Component, Kind, Provider, Reading, SensorId, SensorInfo};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

const DEVICE: &str = "cpu";

pub struct Cpu {
    root: PathBuf,
    /// Sensor and the name of its line in `/proc/stat`.
    usage: Vec<(SensorId, String)>,
    ticks: HashMap<String, Ticks>,
    /// Sensor and the clock files of every thread on that core.
    clocks: Vec<(SensorId, Vec<PathBuf>)>,
    temperatures: Vec<(SensorId, PathBuf)>,
    throttle_counters: Vec<PathBuf>,
    energy: Option<Energy>,
}

#[derive(Clone, Copy)]
struct Ticks {
    busy: u64,
    total: u64,
}

struct Energy {
    counter: PathBuf,
    /// Value in microjoules at which the counter restarts from zero.
    wraps_at: f64,
    last: Option<(Instant, f64)>,
}

impl Cpu {
    pub fn new(root: PathBuf) -> Self {
        Cpu {
            root,
            usage: Vec::new(),
            ticks: HashMap::new(),
            clocks: Vec::new(),
            temperatures: Vec::new(),
            throttle_counters: Vec::new(),
            energy: None,
        }
    }

    fn model(&self) -> String {
        read_text(&self.root.join("proc/cpuinfo"))
            .ok()
            .and_then(|text| {
                let line = text.lines().find(|l| l.starts_with("model name"))?;
                let name = line.split_once(':')?.1.trim();
                Some(name.replace("(R)", "").replace("(TM)", ""))
            })
            .unwrap_or_else(|| "CPU".into())
    }
}

impl Provider for Cpu {
    fn discover(&mut self) -> Vec<SensorInfo> {
        let mut model = self.model();
        if !hwmon::find(&self.root, &["k10temp"]).is_empty() {
            // Written from documentation, without an AMD CPU to try it on.
            model += " (AMD support is untested)";
        }
        let sensor = |id: String| SensorInfo::new(Component::Cpu, DEVICE, &model, id);
        let mut found = Vec::new();

        self.ticks = read_ticks(&self.root).unwrap_or_default();
        self.usage = vec![(SensorId("cpu/usage".into()), "cpu".into())];
        found.push(
            sensor("cpu/usage".into())
                .measures(Kind::Usage, "Usage")
                .primary(true),
        );

        let mut threads: Vec<(u32, PathBuf)> = entries(&self.root.join("sys/devices/system/cpu"))
            .into_iter()
            .filter_map(|p| Some((numbered(&p, "cpu")?, p)))
            .collect();
        threads.sort();

        // Threads grouped by the physical core they share.
        let mut cores: BTreeMap<(u32, u32), Vec<PathBuf>> = BTreeMap::new();
        for (n, dir) in &threads {
            let topology = |file| read_number(&dir.join("topology").join(file)).ok();
            // Switched-off threads have no topology.
            let (Some(core), Some(package)) =
                (topology("core_id"), topology("physical_package_id"))
            else {
                continue;
            };
            cores
                .entry((package as u32, core as u32))
                .or_default()
                .push(dir.clone());

            let info = sensor(format!("cpu/thread{n}/usage"))
                .measures(Kind::Usage, format!("Thread {n} usage"));
            self.usage.push((info.id.clone(), format!("cpu{n}")));
            found.push(info);
        }

        found.push(
            sensor("cpu/clock".into())
                .measures(Kind::Clock, "Average core clock")
                .primary(true),
        );
        self.clocks.clear();
        for ((package, core), dirs) in &cores {
            let files: Vec<_> = dirs
                .iter()
                .map(|d| d.join("cpufreq/scaling_cur_freq"))
                .filter(|f| f.exists())
                .collect();
            if files.is_empty() {
                continue;
            }
            let (prefix, name) = match package {
                0 => ("cpu".to_string(), format!("Core {core} clock")),
                p => (
                    format!("cpu/package{p}"),
                    format!("CPU {p} core {core} clock"),
                ),
            };
            let info = sensor(format!("{prefix}/core{core}/clock")).measures(Kind::Clock, name);
            self.clocks.push((info.id.clone(), files));
            found.push(info);
        }

        self.temperatures.clear();
        let mut has_main = false;
        for chip in hwmon::find(&self.root, &["coretemp", "k10temp"]) {
            for channel in chip.temperatures() {
                let main = !has_main
                    && (channel.label.starts_with("Package id") || channel.label == "Tctl");
                has_main |= main;
                let label = match channel.label.as_str() {
                    _ if main => "Package temperature".to_string(),
                    other => format!("{other} temperature"),
                };
                let info = sensor(format!("{}/{}", chip.device, channel.label))
                    .measures(Kind::Temperature, label)
                    .primary(main)
                    .critical(channel.critical);
                self.temperatures.push((info.id.clone(), channel.input));
                found.push(info);
            }
        }

        // Threads of a core share its counter, and all cores share the
        // package's, so each is read from one thread only.
        let mut counters = Vec::new();
        let mut packages = Vec::new();
        for ((package, _), dirs) in &cores {
            let dir = dirs[0].join("thermal_throttle");
            counters.push(dir.join("core_throttle_count"));
            if !packages.contains(package) {
                packages.push(*package);
                counters.push(dir.join("package_throttle_count"));
            }
        }
        counters.retain(|c| c.exists());
        self.throttle_counters = counters;
        found.push(
            sensor("cpu/throttle".into())
                .measures(Kind::ThrottleCount, "Thermal throttle events")
                .primary(true),
        );

        self.energy = find_energy(&self.root);
        if let Some(energy) = &mut self.energy {
            energy.watts();
        }
        found.push(
            sensor("cpu/power".into())
                .measures(Kind::Power, "Power")
                .primary(true),
        );
        found
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        let mut out = Vec::new();

        match read_ticks(&self.root) {
            Ok(now) => {
                for (id, line) in &self.usage {
                    out.push((id.clone(), usage(self.ticks.get(line), now.get(line))));
                }
                self.ticks = now;
            }
            Err(e) => out.extend(self.usage.iter().map(|(id, _)| (id.clone(), failure(&e)))),
        }

        let clocks: Vec<_> = self
            .clocks
            .iter()
            .map(|(id, files)| (id.clone(), fastest(files)))
            .collect();
        out.push((SensorId("cpu/clock".into()), average(&clocks)));
        out.extend(clocks);

        for (id, file) in &self.temperatures {
            out.push((id.clone(), read_scaled(file, 1000.0)));
        }
        out.push((
            SensorId("cpu/throttle".into()),
            total(&self.throttle_counters),
        ));

        let power = self
            .energy
            .as_mut()
            .map_or(Reading::NotSupported, Energy::watts);
        out.push((SensorId("cpu/power".into()), power));
        out
    }
}

/// Busy and total time of every `cpu` line in `/proc/stat`.
fn read_ticks(root: &Path) -> std::io::Result<HashMap<String, Ticks>> {
    let text = read_text(&root.join("proc/stat"))?;
    let lines = text.lines().filter(|l| l.starts_with("cpu"));
    Ok(lines
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?.to_string();
            // user nice system idle iowait irq softirq steal. The guest fields
            // after these are already counted in user and nice.
            let times: Vec<u64> = fields.take(8).filter_map(|f| f.parse().ok()).collect();
            let total = times.iter().sum();
            let idle: u64 = times.get(3)? + times.get(4)?;
            Some((
                name,
                Ticks {
                    busy: total - idle,
                    total,
                },
            ))
        })
        .collect())
}

fn usage(before: Option<&Ticks>, now: Option<&Ticks>) -> Reading {
    let (Some(before), Some(now)) = (before, now) else {
        return Reading::Error("no data for this thread".into());
    };
    let total = now.total.saturating_sub(before.total);
    if total == 0 {
        return Reading::Error("no new data yet".into());
    }
    // The kernel's idle counters can step back slightly, so limit the result.
    let busy = now.busy.saturating_sub(before.busy).min(total);
    Reading::Value(busy as f64 / total as f64 * 100.0)
}

/// The highest clock among a core's threads: an idle thread can report an old,
/// lower value.
fn fastest(files: &[PathBuf]) -> Reading {
    files
        .iter()
        .map(|f| read_scaled(f, 1000.0))
        .reduce(|a, b| match (a.value(), b.value()) {
            (Some(x), Some(y)) if y > x => b,
            (None, Some(_)) => b,
            _ => a,
        })
        .unwrap_or(Reading::NotSupported)
}

fn average(clocks: &[(SensorId, Reading)]) -> Reading {
    if clocks.is_empty() {
        return Reading::NotSupported;
    }
    let values: Vec<f64> = clocks.iter().filter_map(|(_, r)| r.value()).collect();
    if values.is_empty() {
        return clocks[0].1.clone();
    }
    Reading::Value(values.iter().sum::<f64>() / values.len() as f64)
}

fn total(counters: &[PathBuf]) -> Reading {
    if counters.is_empty() {
        return Reading::NotSupported;
    }
    let mut sum = 0.0;
    for counter in counters {
        match read_number(counter) {
            Ok(n) => sum += n,
            Err(e) => return failure(&e),
        }
    }
    Reading::Value(sum)
}

fn find_energy(root: &Path) -> Option<Energy> {
    entries(&root.join("sys/class/powercap"))
        .into_iter()
        .find_map(|zone| {
            read_text(&zone.join("name"))
                .ok()?
                .strip_prefix("package-")?;
            Some(Energy {
                counter: zone.join("energy_uj"),
                wraps_at: read_number(&zone.join("max_energy_range_uj")).ok()?,
                last: None,
            })
        })
}

impl Energy {
    /// Average power since the previous call.
    fn watts(&mut self) -> Reading {
        let now = match read_number(&self.counter) {
            Ok(energy) => (Instant::now(), energy),
            Err(e) => {
                self.last = None;
                return failure(&e);
            }
        };
        let Some(before) = self.last.replace(now) else {
            return Reading::Error("no new data yet".into());
        };
        let mut microjoules = now.1 - before.1;
        if microjoules < 0.0 {
            microjoules += self.wraps_at;
        }
        Reading::Value(microjoules / 1e6 / (now.0 - before.0).as_secs_f64())
    }
}
