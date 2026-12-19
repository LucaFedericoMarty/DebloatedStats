//! Everything known about one finished stress test.

use crate::reading::{Component, Kind, Sample, SensorId, SensorInfo};
use crate::safety::StopReason;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// What was tested and how. Holds nothing that identifies the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestInfo {
    pub part: Component,
    /// As in [`SensorInfo::device`].
    pub device: String,
    pub device_name: String,
    pub workload: String,
    /// Changes whenever the workload does, as results are not comparable then.
    pub test_version: u32,
    pub seconds: u64,
    /// Local time, such as "2026-12-19 13:45".
    pub started: String,
    pub room_temperature: Option<f64>,
    /// The limit the user asked for, if any.
    pub user_limit: Option<f64>,
    /// Operating system and kernel version.
    pub system: String,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    pub info: TestInfo,
    pub sensors: Vec<SensorInfo>,
    /// The limit that applied to each watched temperature.
    pub limits: Vec<(SensorId, f64)>,
    pub samples: Vec<Arc<Sample>>,
    pub elapsed: Duration,
    /// Blocks of work finished and checked.
    pub blocks: u64,
    pub calculation_errors: u32,
    /// The graphics driver gave up at some point, even if only while stopping.
    pub device_lost: bool,
    pub reason: StopReason,
    pub detail: Option<String>,
}

impl RunRecord {
    /// The sensors of the part that was tested.
    pub fn tested(&self) -> impl Iterator<Item = &SensorInfo> {
        self.sensors.iter().filter(|s| s.device == self.info.device)
    }

    /// The tested part's main sensor of one kind.
    pub fn main(&self, kind: Kind) -> Option<&SensorInfo> {
        self.tested().find(|s| s.kind == kind && s.primary)
    }

    /// How often heat slowed the part down, or `None` if it does not say.
    pub fn throttle_events(&self) -> Option<f64> {
        let sensor = self.main(Kind::ThrottleCount)?;
        let mut counts = self
            .samples
            .iter()
            .filter_map(|s| s.get(&sensor.id)?.value());
        let first = counts.next()?;
        Some((counts.next_back().unwrap_or(first) - first).max(0.0))
    }
}

/// Shorthand for tests across this crate.
#[cfg(test)]
pub mod examples {
    use super::*;
    use crate::reading::Reading;

    pub fn sensors() -> Vec<SensorInfo> {
        let cpu = |id: &str| SensorInfo::new(Component::Cpu, "cpu", "Core <i5>", id.into());
        vec![
            cpu("temp")
                .measures(Kind::Temperature, "Package temperature")
                .primary(true)
                .critical(Some(100.0)),
            cpu("clock")
                .measures(Kind::Clock, "Average core clock")
                .primary(true),
            cpu("throttle")
                .measures(Kind::ThrottleCount, "Thermal throttle events")
                .primary(true),
            cpu("power").measures(Kind::Power, "Power").primary(true),
            SensorInfo::new(Component::Ram, "ram", "Memory", "ram".into())
                .measures(Kind::Memory, "Used"),
        ]
    }

    /// A CPU test that finished, with one sample per temperature, a second apart.
    pub fn run(temperatures: &[f64]) -> RunRecord {
        let sample = |(i, t): (usize, &f64)| {
            Arc::new(Sample {
                at: Duration::from_secs(i as u64),
                readings: vec![
                    (SensorId("temp".into()), Reading::Value(*t)),
                    (SensorId("clock".into()), Reading::Value(3990.5)),
                    (SensorId("throttle".into()), Reading::Value(7.0)),
                    (SensorId("power".into()), Reading::NeedsPermission),
                    (SensorId("ram".into()), Reading::Value(4.0)),
                ],
            })
        };
        RunRecord {
            info: TestInfo {
                part: Component::Cpu,
                device: "cpu".into(),
                device_name: "Core <i5>".into(),
                workload: "cpu".into(),
                test_version: 1,
                seconds: 600,
                started: "2026-12-19 13:45".into(),
                room_temperature: None,
                user_limit: None,
                system: "Linux 7.1".into(),
                app_version: "0.1.0".into(),
            },
            sensors: sensors(),
            limits: vec![(SensorId("temp".into()), 95.0)],
            samples: temperatures.iter().enumerate().map(sample).collect(),
            elapsed: Duration::from_secs(600),
            blocks: 1234,
            calculation_errors: 0,
            device_lost: false,
            reason: StopReason::Finished,
            detail: None,
        }
    }

    pub fn set(run: &mut RunRecord, sample: usize, id: &str, reading: Reading) {
        let sample = Arc::make_mut(&mut run.samples[sample]);
        sample
            .readings
            .iter_mut()
            .find(|(i, _)| i.0 == id)
            .unwrap()
            .1 = reading;
    }
}
