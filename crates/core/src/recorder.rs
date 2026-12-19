//! Saves readings while a test runs, so that a crash of the whole PC leaves a
//! trace.

use crate::display::component_name;
use crate::files::write_atomic;
use crate::reading::{Reading, Sample, SensorId, SensorInfo};
use crate::run::{RunRecord, TestInfo};
use crate::safety::StopReason;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How often readings are forced onto the disk.
pub const FLUSH: Duration = Duration::from_secs(2);
const SAMPLES: &str = "samples.csv";
/// Exists only while a test runs. Finding one later means the test was cut off.
const MARKER: &str = "running.json";

/// Everything needed to rebuild a run from its table of samples.
#[derive(Serialize, Deserialize)]
struct Marker {
    info: TestInfo,
    sensors: Vec<SensorInfo>,
    limits: Vec<(SensorId, f64)>,
}

pub struct Recorder {
    table: BufWriter<File>,
    columns: Vec<SensorId>,
    flushed: Duration,
}

impl Recorder {
    /// Creates the folder for a test, with a marker saying that it is running.
    pub fn create(
        folder: &Path,
        info: &TestInfo,
        sensors: &[SensorInfo],
        limits: &[(SensorId, f64)],
    ) -> io::Result<Recorder> {
        fs::create_dir_all(folder)?;
        let mut table = BufWriter::new(File::create_new(folder.join(SAMPLES))?);
        write!(table, "seconds")?;
        for sensor in sensors {
            write!(table, ",{}", column_name(sensor, sensors))?;
        }
        writeln!(table)?;
        table.flush()?;

        let marker = Marker {
            info: info.clone(),
            sensors: sensors.to_vec(),
            limits: limits.to_vec(),
        };
        write_atomic(&folder.join(MARKER), &serde_json::to_vec(&marker)?)?;
        let columns = sensors.iter().map(|s| s.id.clone()).collect();
        Ok(Recorder {
            table,
            columns,
            flushed: Duration::ZERO,
        })
    }

    pub fn add(&mut self, sample: &Sample) -> io::Result<()> {
        write!(self.table, "{:.3}", sample.at.as_secs_f64())?;
        for id in &self.columns {
            match sample.get(id).and_then(Reading::value) {
                // Three decimals are plenty, and Rust always writes a point.
                Some(value) => write!(self.table, ",{}", (value * 1000.0).round() / 1000.0)?,
                None => write!(self.table, ",")?,
            }
        }
        writeln!(self.table)?;
        if sample.at.saturating_sub(self.flushed) >= FLUSH {
            self.flushed = sample.at;
            self.sync()?;
        }
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        self.table.flush()?;
        self.table.get_ref().sync_data()
    }

    /// Writes what is left. The marker stays until [`clear_marker`].
    pub fn finish(mut self) -> io::Result<()> {
        self.sync()
    }
}

fn column_name(sensor: &SensorInfo, all: &[SensorInfo]) -> String {
    let component = component_name(sensor.component);
    // With two drives or cards, the component alone does not say which.
    let alone = all
        .iter()
        .all(|s| s.component != sensor.component || s.device == sensor.device);
    let mut name = match alone {
        true => format!("{component} {}", sensor.label),
        false => format!("{component} {} {}", sensor.device_name, sensor.label),
    };
    if !sensor.kind.unit().is_empty() {
        name = format!("{name} ({})", sensor.kind.unit());
    }
    let name = name.replace(['\n', '\r'], " ");
    if name.contains([',', '"']) {
        format!("\"{}\"", name.replace('"', "\"\""))
    } else {
        name
    }
}

/// Says that the test in this folder has been dealt with.
pub fn clear_marker(folder: &Path) -> io::Result<()> {
    fs::remove_file(folder.join(MARKER))
}

/// Finds a test that never ended because the PC or the app went down.
pub fn recover(reports: &Path) -> Option<(PathBuf, RunRecord)> {
    let folders = fs::read_dir(reports)
        .ok()?
        .flatten()
        .map(|entry| entry.path());
    for folder in folders {
        let marker = folder.join(MARKER);
        let Ok(text) = fs::read(&marker) else {
            continue;
        };
        match serde_json::from_slice::<Marker>(&text) {
            Ok(marker) => {
                let run = rebuild(&folder, marker);
                return Some((folder, run));
            }
            // Keep it for a curious person, but never trip over it again.
            Err(_) => {
                let _ = fs::rename(&marker, folder.join("running.damaged"));
            }
        }
    }
    None
}

fn rebuild(folder: &Path, marker: Marker) -> RunRecord {
    let table = fs::read(folder.join(SAMPLES)).unwrap_or_default();
    let table = String::from_utf8_lossy(&table);
    // Without a line break at its end, a line was still being written.
    let complete = table.rfind('\n').map_or("", |end| &table[..end]);
    let samples: Vec<Arc<Sample>> = complete
        .lines()
        .skip(1)
        .filter_map(|line| sample(line, &marker.sensors))
        .collect();
    RunRecord {
        elapsed: samples.last().map(|s| s.at).unwrap_or_default(),
        info: marker.info,
        sensors: marker.sensors,
        limits: marker.limits,
        samples,
        blocks: 0,
        calculation_errors: 0,
        device_lost: false,
        reason: StopReason::Interrupted,
        detail: None,
    }
}

fn sample(line: &str, sensors: &[SensorInfo]) -> Option<Arc<Sample>> {
    let mut fields = line.split(',');
    let at = Duration::try_from_secs_f64(fields.next()?.parse().ok()?).ok()?;
    let values: Vec<&str> = fields.collect();
    if values.len() != sensors.len() {
        return None;
    }
    let readings = sensors
        .iter()
        .zip(values)
        .map(|(sensor, value)| {
            let reading = match value.parse() {
                Ok(value) => Reading::Value(value),
                Err(_) => Reading::Error("no value was saved".into()),
            };
            (sensor.id.clone(), reading)
        })
        .collect();
    Some(Arc::new(Sample { at, readings }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::{Component, Kind};
    use crate::run::examples;

    fn record(folder: &Path, temperatures: &[f64]) -> RunRecord {
        let run = examples::run(temperatures);
        let mut recorder = Recorder::create(folder, &run.info, &run.sensors, &run.limits).unwrap();
        for sample in &run.samples {
            recorder.add(sample).unwrap();
        }
        recorder.finish().unwrap();
        run
    }

    #[test]
    fn samples_are_saved_as_a_table_with_decimal_points() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("run");
        record(&folder, &[33.5, 78.0]);
        let csv = fs::read_to_string(folder.join("samples.csv")).unwrap();
        assert_eq!(
            csv,
            "seconds,CPU Package temperature (°C),CPU Average core clock (MHz),\
             CPU Thermal throttle events,CPU Power (W),Memory Used (B)\n\
             0.000,33.5,3990.5,7,,4\n\
             1.000,78,3990.5,7,,4\n"
        );
    }

    #[test]
    fn devices_of_the_same_kind_have_their_own_columns() {
        let dir = tempfile::tempdir().unwrap();
        let run = examples::run(&[]);
        let drive = |device: &str, name: &str| {
            SensorInfo::new(Component::Storage, device, name, device.into())
                .measures(Kind::Temperature, "Temperature")
        };
        let sensors = [drive("a", "Kingston"), drive("b", "Samsung")];
        Recorder::create(&dir.path().join("run"), &run.info, &sensors, &[]).unwrap();
        let csv = fs::read_to_string(dir.path().join("run/samples.csv")).unwrap();
        let expected =
            "seconds,Storage Kingston Temperature (°C),Storage Samsung Temperature (°C)\n";
        assert_eq!(csv, expected);
    }

    #[test]
    fn labels_cannot_break_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let mut run = examples::run(&[]);
        run.sensors.truncate(1);
        run.sensors[0].label = "odd, \"label\"\n".into();
        Recorder::create(
            &dir.path().join("run"),
            &run.info,
            &run.sensors,
            &run.limits,
        )
        .unwrap();
        let csv = fs::read_to_string(dir.path().join("run/samples.csv")).unwrap();
        assert_eq!(csv, "seconds,\"CPU odd, \"\"label\"\"  (°C)\"\n");
    }

    #[test]
    fn a_test_cut_off_by_a_crash_is_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("run");
        let original = record(&folder, &[33.5, 78.0]);
        // The PC went down in the middle of writing a line.
        let mut csv = fs::OpenOptions::new()
            .append(true)
            .open(folder.join("samples.csv"))
            .unwrap();
        csv.write_all(b"2.000,79,39").unwrap();

        let (found, run) = recover(dir.path()).unwrap();
        assert_eq!(found, folder);
        assert_eq!(run.reason, StopReason::Interrupted);
        assert_eq!(
            (&run.info, &run.sensors, &run.limits),
            (&original.info, &original.sensors, &original.limits)
        );
        assert_eq!(run.elapsed, Duration::from_secs(1));
        let temperatures: Vec<_> = run
            .samples
            .iter()
            .map(|s| s.get(&SensorId("temp".into())).unwrap().value())
            .collect();
        assert_eq!(temperatures, [Some(33.5), Some(78.0)]);
        assert_eq!(
            run.samples[0]
                .get(&SensorId("power".into()))
                .unwrap()
                .value(),
            None
        );

        clear_marker(&folder).unwrap();
        assert!(recover(dir.path()).is_none(), "only once");
    }

    #[test]
    fn a_damaged_marker_is_skipped_and_does_not_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("run");
        record(&folder, &[33.5]);
        let marker = fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "json"))
            .unwrap();
        fs::write(&marker, "{").unwrap();
        assert!(recover(dir.path()).is_none());
        assert!(!marker.exists());
        assert!(folder.join("samples.csv").exists(), "the readings are kept");
    }

    #[test]
    fn nothing_to_recover_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recover(dir.path()).is_none());
        assert!(recover(&dir.path().join("missing")).is_none());
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the folder should go.
        fs::write(dir.path().join("reports"), "").unwrap();
        let run = examples::run(&[]);
        let folder = dir.path().join("reports/run");
        assert!(Recorder::create(&folder, &run.info, &run.sensors, &run.limits).is_err());
    }
}
