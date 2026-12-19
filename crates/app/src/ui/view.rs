//! Works out what each row shows. No drawing here, so it can be tested.

use ds_core::display::{component_name, format_reading, format_value};
use ds_core::reading::{Kind, Reading, Sample, SensorId, SensorInfo};
use ds_core::safety::hardware_limit;
use ds_core::settings::Settings;
use std::sync::Arc;

/// The readings of one device.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub title: &'static str,
    pub device_name: String,
    /// Title for narrow places. Includes the device if the title alone would
    /// leave open which one is meant.
    pub short_title: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: SensorId,
    pub label: String,
    /// The latest value, or why there is none.
    pub value: String,
    /// Lowest and highest value in the history.
    pub range: String,
    /// Lines of the graph, as x and y from 0 to 1 with y upwards. A missing
    /// reading leaves a gap between two lines.
    pub lines: Vec<Vec<[f32; 2]>>,
    /// Whether there is a value right now.
    pub measured: bool,
    /// How full a bar is, from 0 to 1. Only for readings with a real maximum:
    /// a full bar must never suggest a limit that does not exist.
    pub fill: Option<f32>,
    /// Close to the critical value the hardware reports.
    pub hot: bool,
}

pub fn groups(settings: &Settings, sensors: &[SensorInfo], history: &[Arc<Sample>]) -> Vec<Group> {
    let mut groups: Vec<(&str, Group)> = Vec::new();
    for sensor in settings.visible(sensors) {
        let row = row(sensor, sensors, history);
        match groups
            .iter_mut()
            .find(|(device, _)| *device == sensor.device)
        {
            Some((_, group)) => group.rows.push(row),
            None => groups.push((
                &sensor.device,
                Group {
                    title: component_name(sensor.component),
                    device_name: sensor.device_name.clone(),
                    short_title: String::new(),
                    rows: vec![row],
                },
            )),
        }
    }
    let mut groups: Vec<Group> = groups.into_iter().map(|(_, group)| group).collect();
    for i in 0..groups.len() {
        let title = groups[i].title;
        let alone = groups.iter().filter(|g| g.title == title).count() == 1;
        groups[i].short_title = match alone {
            true => title.into(),
            false => format!("{title}: {}", groups[i].device_name),
        };
    }
    groups
}

fn row(sensor: &SensorInfo, sensors: &[SensorInfo], history: &[Arc<Sample>]) -> Row {
    let series = series(&sensor.id, history);
    let latest = series.last().and_then(|(_, reading)| *reading);
    let now = latest.and_then(Reading::value);

    let values = || {
        series
            .iter()
            .filter_map(|(_, r)| r.and_then(Reading::value))
    };
    let lowest = values().reduce(f64::min);
    let highest = values().reduce(f64::max);

    let total = total(sensor, sensors, history);
    let bounded = matches!(sensor.kind, Kind::Usage | Kind::Temperature) || total.is_some();
    let (bottom, top) = match sensor.kind {
        Kind::Temperature => (20.0, sensor.critical.unwrap_or(100.0)),
        Kind::Usage => (0.0, 100.0),
        Kind::Memory => (0.0, total.or(highest).unwrap_or(1.0)),
        _ => (0.0, highest.unwrap_or(1.0)),
    };
    let share = |value: f64, from: f64| {
        let span = top - from;
        if span > 0.0 {
            ((value - from) / span).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    };

    Row {
        id: sensor.id.clone(),
        label: sensor.label.clone(),
        value: latest.map_or("waiting".into(), |r| format_reading(sensor.kind, r)),
        range: range(sensor.kind, lowest, highest),
        lines: lines(&series, |value| share(value, bottom)),
        measured: now.is_some(),
        fill: now.filter(|_| bounded).map(|value| share(value, 0.0)),
        hot: sensor.kind == Kind::Temperature
            && now.is_some_and(|now| now >= hardware_limit(sensor.critical)),
    }
}

/// One sensor's reading in every sample, with its place in time from 0 to 1.
fn series<'a>(id: &SensorId, history: &'a [Arc<Sample>]) -> Vec<(f32, Option<&'a Reading>)> {
    let (Some(first), Some(last)) = (history.first(), history.last()) else {
        return Vec::new();
    };
    let span = (last.at - first.at).as_secs_f32();
    // Samples list their sensors in the same order, so look there first.
    let usual = last.readings.iter().position(|(i, _)| i == id).unwrap_or(0);
    history
        .iter()
        .map(|sample| {
            let x = if span > 0.0 {
                (sample.at - first.at).as_secs_f32() / span
            } else {
                0.0
            };
            let reading = match sample.readings.get(usual) {
                Some((i, reading)) if i == id => Some(reading),
                _ => sample.get(id),
            };
            (x, reading)
        })
        .collect()
}

fn lines(series: &[(f32, Option<&Reading>)], height: impl Fn(f64) -> f32) -> Vec<Vec<[f32; 2]>> {
    series
        .split(|(_, reading)| reading.and_then(Reading::value).is_none())
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.iter()
                .filter_map(|(x, reading)| Some([*x, height((*reading)?.value()?)]))
                .collect()
        })
        .collect()
}

fn range(kind: Kind, lowest: Option<f64>, highest: Option<f64>) -> String {
    let (Some(lowest), Some(highest)) = (lowest, highest) else {
        return String::new();
    };
    let (low, high) = (format_value(kind, lowest), format_value(kind, highest));
    if low == high {
        return String::new();
    }
    // Say the unit once when both share it.
    match (low.split_once(' '), high.split_once(' ')) {
        (Some((number, unit)), Some((_, same))) if unit == same => format!("{number} to {high}"),
        _ => format!("{low} to {high}"),
    }
}

/// The total that a "used" amount of memory belongs to.
fn total(sensor: &SensorInfo, sensors: &[SensorInfo], history: &[Arc<Sample>]) -> Option<f64> {
    let id = SensorId(format!("{}total", sensor.id.0.strip_suffix("used")?));
    sensors.iter().find(|s| s.id == id)?;
    history.last()?.get(&id)?.value()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ds_core::reading::Component;
    use std::time::Duration;

    fn sensors() -> Vec<SensorInfo> {
        vec![
            SensorInfo::new(Component::Cpu, "cpu", "Core i5", "cpu/usage".into())
                .measures(Kind::Usage, "Usage")
                .primary(true),
            SensorInfo::new(Component::Cpu, "cpu", "Core i5", "cpu/temp".into())
                .measures(Kind::Temperature, "Package")
                .primary(true)
                .critical(Some(100.0)),
            SensorInfo::new(Component::Ram, "ram", "Memory", "ram/used".into())
                .measures(Kind::Memory, "Used")
                .primary(true),
            SensorInfo::new(Component::Ram, "ram", "Memory", "ram/total".into())
                .measures(Kind::Memory, "Total"),
        ]
    }

    fn history(of: &str, readings: &[Reading]) -> Vec<Arc<Sample>> {
        let sample = |(i, r): (usize, &Reading)| {
            Arc::new(Sample {
                at: Duration::from_secs(i as u64),
                readings: vec![(SensorId(of.into()), r.clone())],
            })
        };
        readings.iter().enumerate().map(sample).collect()
    }

    fn values(numbers: &[f64]) -> Vec<Reading> {
        numbers.iter().copied().map(Reading::Value).collect()
    }

    fn row(of: &str, readings: &[Reading]) -> Row {
        let shown = Some(vec![SensorId(of.into())]);
        let settings = Settings {
            shown,
            ..Settings::default()
        };
        groups(&settings, &sensors(), &history(of, readings))
            .remove(0)
            .rows
            .remove(0)
    }

    #[test]
    fn rows_are_grouped_by_device_in_the_chosen_order() {
        let shown = ["ram/used", "cpu/temp", "ram/total", "cpu/usage"];
        let shown = Some(shown.iter().map(|s| SensorId(s.to_string())).collect());
        let settings = Settings {
            shown,
            ..Settings::default()
        };
        let groups = groups(&settings, &sensors(), &[]);
        let summary: Vec<_> = groups
            .iter()
            .map(|g| {
                (
                    g.title,
                    g.rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("Memory", vec!["Used", "Total"]),
                ("CPU", vec!["Package", "Usage"])
            ]
        );
        assert_eq!(groups[1].device_name, "Core i5");
    }

    #[test]
    fn two_devices_of_a_kind_are_told_apart_in_narrow_places() {
        let drive = |device: &str, name: &str| {
            SensorInfo::new(Component::Storage, device, name, device.into()).primary(true)
        };
        let mut sensors = sensors();
        sensors.extend([drive("a", "Kingston"), drive("b", "Samsung")]);
        let titles: Vec<_> = groups(&Settings::default(), &sensors, &[])
            .into_iter()
            .map(|g| g.short_title)
            .collect();
        assert_eq!(
            titles,
            ["CPU", "Memory", "Storage: Kingston", "Storage: Samsung"]
        );
    }

    #[test]
    fn shows_the_latest_value_and_the_range_so_far() {
        let row = row("cpu/temp", &values(&[41.0, 33.0, 58.0, 40.0]));
        assert_eq!(row.value, "40.0 °C");
        assert_eq!(row.range, "33.0 to 58.0 °C");
    }

    #[test]
    fn missing_data_has_no_range_graph_or_bar() {
        let row = row(
            "cpu/usage",
            &[Reading::NeedsPermission, Reading::NeedsPermission],
        );
        assert_eq!(row.value, "needs permission");
        assert_eq!(
            (row.range.as_str(), row.lines.len(), row.fill),
            ("", 0, None)
        );
    }

    #[test]
    fn before_the_first_sample_it_says_it_is_waiting() {
        let settings = Settings::default();
        assert_eq!(
            groups(&settings, &sensors(), &[])[0].rows[0].value,
            "waiting"
        );
    }

    #[test]
    fn a_lost_reading_leaves_a_gap_in_the_graph() {
        let mut readings = values(&[0.0, 50.0, 0.0, 100.0, 100.0]);
        readings[2] = Reading::Error("gone".into());
        let row = row("cpu/usage", &readings);
        assert_eq!(
            row.lines,
            [vec![[0.0, 0.0], [0.25, 0.5]], vec![[0.75, 1.0], [1.0, 1.0]]]
        );
    }

    #[test]
    fn temperature_graphs_run_from_20_degrees_to_critical() {
        let row = row("cpu/temp", &values(&[60.0, 5.0, 130.0]));
        assert_eq!(row.lines, [vec![[0.0, 0.5], [0.5, 0.0], [1.0, 1.0]]]);
    }

    #[test]
    fn bars_show_usage_of_100_and_temperature_of_critical() {
        assert_eq!(row("cpu/usage", &values(&[25.0])).fill, Some(0.25));
        assert_eq!(row("cpu/temp", &values(&[80.0])).fill, Some(0.8));
    }

    #[test]
    fn readings_without_a_real_maximum_have_no_bar() {
        let sensors = [
            SensorInfo::new(Component::Cpu, "cpu", "Core i5", "cpu/power".into())
                .measures(Kind::Power, "Power")
                .primary(true),
        ];
        let history = history("cpu/power", &values(&[10.0, 20.0]));
        let row = groups(&Settings::default(), &sensors, &history)
            .remove(0)
            .rows
            .remove(0);
        assert_eq!(row.fill, None);
        assert!(row.measured);
        assert_eq!(row.lines, [vec![[0.0, 0.5], [1.0, 1.0]]]);
    }

    #[test]
    fn used_memory_is_measured_against_the_total() {
        let sample = Arc::new(Sample {
            at: Duration::ZERO,
            readings: vec![
                (SensorId("ram/used".into()), Reading::Value(4.0)),
                (SensorId("ram/total".into()), Reading::Value(16.0)),
            ],
        });
        let settings = Settings {
            shown: Some(vec![SensorId("ram/used".into())]),
            ..Settings::default()
        };
        let row = groups(&settings, &sensors(), &[sample])
            .remove(0)
            .rows
            .remove(0);
        assert_eq!(row.fill, Some(0.25));
        assert_eq!(row.lines, [vec![[0.0, 0.25]]]);
    }

    #[test]
    fn a_temperature_near_critical_is_marked_hot() {
        assert!(!row("cpu/temp", &values(&[94.9])).hot);
        assert!(row("cpu/temp", &values(&[95.0])).hot);
        assert!(!row("cpu/usage", &values(&[99.0])).hot);
    }
}
