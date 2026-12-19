//! What a sensor is and what it can report.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Stable identity of one reading. Built from the device and sensor label, so
/// it survives reboots that renumber system files.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SensorId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Component {
    Cpu,
    Gpu,
    Ram,
    Storage,
}

/// The quantity being measured. Each kind has exactly one unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Usage,
    Temperature,
    Clock,
    Power,
    Fan,
    Voltage,
    Memory,
    Throughput,
    ThrottleCount,
}

impl Kind {
    /// Unit of every value of this kind. `Memory` is in bytes and
    /// `Throughput` in bytes per second; the display layer scales them.
    pub fn unit(self) -> &'static str {
        match self {
            Kind::Usage => "%",
            Kind::Temperature => "°C",
            Kind::Clock => "MHz",
            Kind::Power => "W",
            Kind::Fan => "RPM",
            Kind::Voltage => "V",
            Kind::Memory => "B",
            Kind::Throughput => "B/s",
            Kind::ThrottleCount => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorInfo {
    pub id: SensorId,
    pub component: Component,
    /// The device the sensor belongs to. For GPUs this is the PCI address.
    pub device: String,
    /// Readable name of that device, such as its model.
    pub device_name: String,
    pub label: String,
    pub kind: Kind,
    /// Whether this is the main sensor of its kind for the device, such as the
    /// package temperature or total usage of a CPU.
    pub primary: bool,
    /// Critical value reported by the hardware itself, if any.
    pub critical: Option<f64>,
}

impl SensorInfo {
    pub fn new(component: Component, device: &str, device_name: &str, id: String) -> Self {
        SensorInfo {
            id: SensorId(id),
            component,
            device: device.into(),
            device_name: device_name.into(),
            label: String::new(),
            kind: Kind::Usage,
            primary: false,
            critical: None,
        }
    }

    pub fn measures(mut self, kind: Kind, label: impl Into<String>) -> Self {
        self.kind = kind;
        self.label = label.into();
        self
    }

    pub fn primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }

    pub fn critical(mut self, critical: Option<f64>) -> Self {
        self.critical = critical;
        self
    }
}

/// The outcome of reading one sensor. Missing data is never a zero.
#[derive(Debug, Clone, PartialEq)]
pub enum Reading {
    Value(f64),
    NeedsPermission,
    NotSupported,
    Error(String),
}

impl Reading {
    /// The measured value, if there is a usable one.
    pub fn value(&self) -> Option<f64> {
        match self {
            Reading::Value(v) if v.is_finite() => Some(*v),
            _ => None,
        }
    }
}

/// All readings taken at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// Time since sampling started.
    pub at: Duration,
    pub readings: Vec<(SensorId, Reading)>,
}

impl Sample {
    pub fn get(&self, id: &SensorId) -> Option<&Reading> {
        self.readings.iter().find(|(i, _)| i == id).map(|(_, r)| r)
    }
}

/// A source of readings. Each operating system provides one.
pub trait Provider: Send {
    fn discover(&mut self) -> Vec<SensorInfo>;
    fn sample(&mut self) -> Vec<(SensorId, Reading)>;
}
