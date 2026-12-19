//! Writes the report a person reads, and the summary the app reads back.

use crate::baseline::{Baseline, compare};
use crate::display::{component_name, format_duration, format_reading, format_value};
use crate::files::write_atomic;
use crate::reading::{Component, Kind, SensorId, SensorInfo};
use crate::run::{RunRecord, TestInfo};
use crate::safety::StopReason;
use crate::stats::{Summary, summarize};
use crate::verdict::{Level, Verdict};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use std::io;
use std::path::Path;
use std::time::Duration;

pub const REPORT: &str = "report.html";
pub const SUMMARY: &str = "summary.json";

/// The results in a form the app reads back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunSummary {
    pub info: TestInfo,
    pub verdict: Verdict,
    pub reason: StopReason,
    pub detail: Option<String>,
    pub elapsed_seconds: f64,
    pub blocks: u64,
    pub calculation_errors: u32,
    pub limits: Vec<(SensorId, f64)>,
    /// Readings of the tested part that had at least one value.
    pub readings: Vec<ReadingSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingSummary {
    pub id: SensorId,
    pub label: String,
    pub kind: Kind,
    pub primary: bool,
    pub summary: Summary,
}

impl RunSummary {
    pub fn new(run: &RunRecord, verdict: &Verdict) -> RunSummary {
        let readings = run.tested().filter_map(|sensor| {
            Some(ReadingSummary {
                id: sensor.id.clone(),
                label: sensor.label.clone(),
                kind: sensor.kind,
                primary: sensor.primary,
                summary: summarize(&run.samples, &sensor.id)?,
            })
        });
        RunSummary {
            info: run.info.clone(),
            verdict: verdict.clone(),
            reason: run.reason.clone(),
            detail: run.detail.clone(),
            elapsed_seconds: run.elapsed.as_secs_f64(),
            blocks: run.blocks,
            calculation_errors: run.calculation_errors,
            limits: run.limits.clone(),
            readings: readings.collect(),
        }
    }
}

/// Writes `report.html` and `summary.json` into the test's folder.
pub fn write_report(
    run: &RunRecord,
    verdict: &Verdict,
    baseline: Option<&Baseline>,
    folder: &Path,
) -> io::Result<()> {
    let summary = serde_json::to_vec_pretty(&RunSummary::new(run, verdict))?;
    write_atomic(&folder.join(SUMMARY), &summary)?;
    write_atomic(
        &folder.join(REPORT),
        html(run, verdict, baseline).as_bytes(),
    )
}

const STYLE: &str = "
:root{color-scheme:light dark;--bg:light-dark(#fafaf8,#16181d);--ink:light-dark(#1f2328,#e6e6e6);
--dim:light-dark(#5b626b,#a3a8b1);--line:light-dark(#dcdcd6,#2b2f37);--accent:light-dark(#1b7f72,#4fb3a5);
--warn:light-dark(#b44d12,#f08c4a)}
*{box-sizing:border-box}body{margin:0 auto;max-width:960px;padding:32px 20px 64px;background:var(--bg);
color:var(--ink);font:16px/1.5 system-ui,sans-serif}
h1{font-size:30px;line-height:1.15;margin:0 0 4px}h2{font-size:20px;margin:40px 0 8px}p{margin:8px 0;max-width:70ch}
.dim{color:var(--dim)}.verdict{font-size:40px;font-weight:600;line-height:1.1;margin:24px 0 4px}.bad{color:var(--warn)}
.good{color:var(--accent)}.wide{overflow-x:auto}table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums}
th,td{padding:6px 12px 6px 0;border-bottom:1px solid var(--line);text-align:right;white-space:nowrap}
th:first-child,td:first-child{text-align:left}th{font-weight:400;color:var(--dim)}td.why{text-align:left;color:var(--dim)}
svg{display:block;width:100%;height:120px;border-bottom:1px solid var(--line);margin-bottom:4px}
polyline{fill:none;stroke:var(--accent);stroke-width:1.5;vector-effect:non-scaling-stroke}
line{stroke:var(--warn);stroke-dasharray:6 4;vector-effect:non-scaling-stroke}figure{margin:20px 0}
";

fn html(run: &RunRecord, verdict: &Verdict, baseline: Option<&Baseline>) -> String {
    let info = &run.info;
    let mut out = String::new();
    let title = format!("{} stress test", component_name(info.part));
    let (word, class) = match verdict.level {
        Level::Fail => ("Fail", "bad"),
        Level::Inconclusive => ("Inconclusive", "bad"),
        Level::Warning => ("Warning", "bad"),
        Level::Pass => ("Pass", "good"),
    };
    // Writing to a string cannot go wrong.
    let _ = write!(
        out,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title>\
         <style>{STYLE}</style></head><body><h1>{title}</h1>\
         <div class=\"dim\">{}, {}</div><div class=\"verdict {class}\">{word}</div>",
        escape(&info.device_name),
        escape(&info.started),
    );
    for reason in &verdict.reasons {
        let _ = write!(out, "<p>{}</p>", escape(reason));
    }
    readings(&mut out, run);
    graphs(&mut out, run);
    healthy(&mut out, run, baseline);
    details(&mut out, run);
    out.push_str("</body></html>\n");
    out
}

/// The tested part's sensors, main ones first.
fn ordered(run: &RunRecord) -> Vec<&SensorInfo> {
    let mut sensors: Vec<_> = run.tested().collect();
    sensors.sort_by_key(|s| !s.primary);
    sensors
}

fn limit(run: &RunRecord, sensor: &SensorInfo) -> Option<f64> {
    run.limits
        .iter()
        .find(|(id, _)| *id == sensor.id)
        .map(|(_, limit)| *limit)
}

fn readings(out: &mut String, run: &RunRecord) {
    out.push_str(
        "<h2>Readings</h2><div class=\"wide\"><table><tr><th>Reading</th><th>Lowest</th>\
         <th>Average</th><th>Highest</th><th>Settled average</th><th>Stop limit</th></tr>",
    );
    // Throttle counts run since the PC started, so they are told in words below.
    for sensor in ordered(run)
        .into_iter()
        .filter(|s| s.kind != Kind::ThrottleCount)
    {
        let _ = write!(out, "<tr><td>{}</td>", escape(&sensor.label));
        match summarize(&run.samples, &sensor.id) {
            Some(s) => {
                for value in [s.min, s.avg, s.max, s.settled_avg] {
                    let _ = write!(out, "<td>{}</td>", format_value(sensor.kind, value));
                }
                let limit = limit(run, sensor)
                    .map(|l| format!("{l:.0} °C"))
                    .unwrap_or_default();
                let _ = write!(out, "<td>{limit}</td>");
            }
            None => {
                let why = run.samples.last().and_then(|s| s.get(&sensor.id));
                let why = why.map_or("no data".into(), |r| format_reading(sensor.kind, r));
                let _ = write!(out, "<td class=\"why\" colspan=\"5\">{}</td>", escape(&why));
            }
        }
        out.push_str("</tr>");
    }
    out.push_str(
        "</table></div><p class=\"dim\">The settled average covers the second half of the test, \
         once temperatures have levelled off.</p>",
    );
}

fn graphs(out: &mut String, run: &RunRecord) {
    let graphed = [
        Kind::Temperature,
        Kind::Clock,
        Kind::Usage,
        Kind::Power,
        Kind::Fan,
    ];
    let mut any = false;
    for sensor in ordered(run) {
        if !sensor.primary || !graphed.contains(&sensor.kind) {
            continue;
        }
        let Some(summary) = summarize(&run.samples, &sensor.id) else {
            continue;
        };
        if !any {
            out.push_str("<h2>Over time</h2>");
            any = true;
        }
        let (bottom, top) = match sensor.kind {
            Kind::Temperature => (20.0, sensor.critical.unwrap_or(100.0)),
            Kind::Usage => (0.0, 100.0),
            _ => (0.0, summary.max.max(1.0) * 1.1),
        };
        let y = |value: f64| (1.0 - (value - bottom) / (top - bottom)).clamp(0.0, 1.0) * 100.0;
        let name = escape(&sensor.label);
        let limit = limit(run, sensor);
        let stops = limit
            .map(|l| format!(", stops at {l:.0} °C"))
            .unwrap_or_default();
        let _ = write!(
            out,
            "<figure><figcaption>{name} <span class=\"dim\">from {} to {}{stops}</span></figcaption>\
             <svg viewBox=\"0 0 600 100\" preserveAspectRatio=\"none\" role=\"img\" \
             aria-label=\"{name} over time\">",
            format_value(sensor.kind, bottom),
            format_value(sensor.kind, top),
        );
        if let Some(limit) = limit {
            let y = y(limit);
            let _ = write!(
                out,
                "<line x1=\"0\" x2=\"600\" y1=\"{y:.1}\" y2=\"{y:.1}\"/>"
            );
        }
        out.push_str("<polyline points=\"");
        for (x, value) in points(run, &sensor.id) {
            let _ = write!(out, "{:.1},{:.1} ", x * 600.0, y(value));
        }
        out.push_str("\"/></svg></figure>");
    }
}

/// The readings of one sensor, thinned out for drawing. Every slice of time keeps
/// its lowest and highest value, so short peaks stay visible.
fn points(run: &RunRecord, id: &SensorId) -> Vec<(f64, f64)> {
    const SLICES: usize = 250;
    let end = run
        .samples
        .last()
        .map_or(0.0, |s| s.at.as_secs_f64())
        .max(f64::MIN_POSITIVE);
    let all: Vec<(f64, f64)> = run
        .samples
        .iter()
        .filter_map(|s| Some((s.at.as_secs_f64() / end, s.get(id)?.value()?)))
        .collect();
    let size = all.len().div_ceil(SLICES).max(1);
    if size <= 2 {
        return all;
    }
    all.chunks(size)
        .flat_map(|slice| {
            let by_value = |a: &&(f64, f64), b: &&(f64, f64)| a.1.total_cmp(&b.1);
            let low = slice.iter().min_by(by_value).copied();
            let high = slice.iter().max_by(by_value).copied();
            let mut pair: Vec<_> = low.into_iter().chain(high).collect();
            pair.sort_by(|a, b| a.0.total_cmp(&b.0));
            pair
        })
        .collect()
}

fn healthy(out: &mut String, run: &RunRecord, baseline: Option<&Baseline>) {
    out.push_str("<h2>Compared with a healthy PC</h2>");

    out.push_str("<p><strong>Limits reported by your hardware.</strong> ");
    let critical: Vec<String> = ordered(run)
        .iter()
        .filter(|s| s.kind == Kind::Temperature && s.primary)
        .filter_map(|s| {
            Some(format!(
                "{} is critical at {:.0} °C.",
                escape(&s.label),
                s.critical?
            ))
        })
        .collect();
    match critical.is_empty() {
        true => out.push_str("This part does not report a critical temperature."),
        false => out.push_str(&critical.join(" ")),
    }
    out.push(' ');
    out.push_str(&match run.throttle_events() {
        None => "It does not report whether heat slowed it down.".to_string(),
        Some(0.0) => "Heat did not slow it down.".to_string(),
        Some(events) => format!("Heat slowed it down {events:.0} times."),
    });
    out.push_str("</p>");

    let own = match baseline.map(|baseline| (baseline, compare(run, baseline))) {
        None => "There is no saved run to compare with yet.".to_string(),
        Some((_, Err(mismatch))) => mismatch.describe().to_string(),
        Some((baseline, Ok(comparison))) => format!(
            "It settled at {:.1} °C. {}",
            baseline.temperature,
            comparison.describe()
        )
        .replacen("It settled", "That run settled", 1)
        .replacen(". It settled", ". This one settled", 1),
    };
    let _ = write!(
        out,
        "<p><strong>Your own baseline.</strong> {}</p>",
        escape(&own)
    );

    let guidance = match run.info.part {
        Component::Cpu => {
            "Desktop CPUs often settle between 60 and 85 °C under a full load. Small coolers \
             and laptops run hotter. A clock below the advertised maximum is normal when all \
             cores work at once."
        }
        Component::Gpu => {
            "Graphics cards often settle between 60 and 80 °C at the edge and 70 to 95 °C at \
             the junction, their hottest point. A clock that moves up and down is normal."
        }
        Component::Ram | Component::Storage => "None for this part.",
    };
    let _ = write!(
        out,
        "<p><strong>General guidance, approximate.</strong> {guidance} This depends on the \
         case, the cooler and the room, and does not affect the verdict.</p>"
    );
}

fn details(out: &mut String, run: &RunRecord) {
    let info = &run.info;
    let mut rows = vec![
        ("Part", info.device_name.clone()),
        (
            "Duration",
            format!(
                "{} of {}",
                format_duration(run.elapsed),
                format_duration(Duration::from_secs(info.seconds))
            ),
        ),
        ("Blocks of work checked", run.blocks.to_string()),
        ("Calculation errors", run.calculation_errors.to_string()),
        ("Test version", info.test_version.to_string()),
        ("System", info.system.clone()),
        ("DebloatedStats", info.app_version.clone()),
    ];
    if let Some(room) = info.room_temperature {
        rows.insert(2, ("Room temperature", format!("{room:.1} °C")));
    }
    out.push_str("<h2>Details</h2><div class=\"wide\"><table>");
    for (name, value) in rows {
        let _ = write!(out, "<tr><td>{name}</td><td>{}</td></tr>", escape(&value));
    }
    out.push_str("</table></div>");
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::examples;
    use crate::verdict::judge;
    use std::fs;

    fn report(run: &RunRecord) -> (String, serde_json::Value) {
        let dir = tempfile::tempdir().unwrap();
        write_report(run, &judge(run, None), None, dir.path()).unwrap();
        let summary = fs::read_to_string(dir.path().join("summary.json")).unwrap();
        let html = fs::read_to_string(dir.path().join("report.html")).unwrap();
        (html, serde_json::from_str(&summary).unwrap())
    }

    #[test]
    fn the_report_has_the_verdict_statistics_and_limits() {
        let (html, _) = report(&examples::run(&[40.0, 60.0, 80.0, 84.0]));
        for text in [
            "Pass",
            "No problems were found",
            "Package temperature",
            "40.0 °C",
            "66.0 °C",
            "84.0 °C",
            "82.0 °C",
            "95 °C",
            "2026-12-19 13:45",
            "Linux 7.1",
            "1234",
        ] {
            assert!(html.contains(text), "{text} is missing");
        }
        assert!(html.contains("<svg"), "graphs");
        assert!(
            html.contains("stops at 95 °C"),
            "the limit line is explained"
        );
        assert!(
            !html.contains("Thermal throttle events"),
            "a count since the PC started"
        );
    }

    #[test]
    fn the_baseline_comparison_is_told_in_full() {
        let earlier = examples::run(&[40.0, 70.0, 70.0, 70.0]);
        let baseline = Baseline::from_run(&earlier, &judge(&earlier, None)).unwrap();
        let text = |run: &RunRecord| {
            let dir = tempfile::tempdir().unwrap();
            let verdict = judge(run, Some(&baseline));
            write_report(run, &verdict, Some(&baseline), dir.path()).unwrap();
            fs::read_to_string(dir.path().join(REPORT)).unwrap()
        };
        let hotter = text(&examples::run(&[40.0, 79.0, 79.0, 79.0]));
        for part in [
            "That run settled at 70.0 °C",
            "This one settled 9.0 °C hotter",
            "Warning",
        ] {
            assert!(hotter.contains(part), "{part}");
        }
        let mut other = examples::run(&[40.0, 79.0]);
        other.info.seconds = 120;
        assert!(text(&other).contains("another duration"));
    }

    #[test]
    fn guidance_is_marked_as_approximate() {
        let (html, _) = report(&examples::run(&[40.0]));
        assert!(html.to_lowercase().contains("approximate"));
    }

    #[test]
    fn names_from_the_hardware_cannot_become_markup() {
        let (html, _) = report(&examples::run(&[40.0]));
        assert!(html.contains("Core &lt;i5&gt;"));
        assert!(!html.contains("<i5>"));
    }

    #[test]
    fn the_report_works_offline_and_names_nobody() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join("home-of-somebody");
        let run = examples::run(&[40.0, 60.0]);
        write_report(&run, &judge(&run, None), None, &folder).unwrap();
        for file in ["report.html", "summary.json"] {
            let text = fs::read_to_string(folder.join(file)).unwrap();
            for forbidden in ["http:", "https:", "//", "<script", "home-of-somebody"] {
                assert!(!text.contains(forbidden), "{file} contains {forbidden}");
            }
        }
    }

    #[test]
    fn a_test_stopped_at_once_says_no_data() {
        let (html, summary) = report(&examples::run(&[]));
        assert!(html.contains("no data"));
        for nonsense in ["NaN", "inf", "nan"] {
            assert!(!html.contains(nonsense), "{nonsense}");
        }
        assert_eq!(summary["readings"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn missing_readings_say_why() {
        let (html, _) = report(&examples::run(&[40.0, 50.0]));
        assert!(html.contains("needs permission"));
    }

    #[test]
    fn the_summary_can_be_read_back() {
        let (_, summary) = report(&examples::run(&[40.0, 60.0, 80.0, 84.0]));
        assert_eq!(summary["verdict"]["level"], "Pass");
        assert_eq!(summary["info"]["seconds"], 600);
        let temperature = &summary["readings"][0];
        assert_eq!(temperature["id"], "temp");
        assert_eq!(temperature["summary"]["settled_avg"], 82.0);
    }

    #[test]
    fn a_long_test_still_makes_a_small_report() {
        // One hour at four samples a second.
        let temperatures: Vec<f64> = (0..14_400).map(|i| 60.0 + f64::from(i % 7)).collect();
        let (html, _) = report(&examples::run(&temperatures));
        assert!(html.len() < 300_000, "{} bytes", html.len());
    }

    #[test]
    fn graphs_keep_short_peaks() {
        let mut temperatures = vec![60.0; 14_400];
        temperatures[7777] = 94.0;
        let (html, _) = report(&examples::run(&temperatures));
        // Temperature graphs run from 20 to 100 degrees on a height of 100.
        assert!(html.contains(",7.5 "), "94 °C must be drawn");
    }

    /// Writes an example, to look at it. Run it with `DS_REPORT=<folder> cargo
    /// test -p ds-core example_report -- --ignored`.
    #[test]
    #[ignore = "only for looking at the result"]
    fn example_report() {
        let temperatures: Vec<f64> = (0..2400)
            .map(|i| {
                let t = f64::from(i) / 4.0;
                78.0 - 45.0 * (-t / 40.0).exp() + f64::from(i * 7 % 5) * 0.4
            })
            .collect();
        let mut run = examples::run(&temperatures);
        for (i, sample) in run.samples.iter_mut().enumerate() {
            std::sync::Arc::make_mut(sample).at = Duration::from_millis(250 * i as u64);
        }
        examples::set(
            &mut run,
            2399,
            "throttle",
            crate::reading::Reading::Value(9.0),
        );
        let folder = std::env::var("DS_REPORT").unwrap();
        write_report(&run, &judge(&run, None), None, Path::new(&folder)).unwrap();
    }
}
