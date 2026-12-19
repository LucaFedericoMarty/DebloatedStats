//! A saved good run that later runs are compared with.

use crate::files::write_atomic;
use crate::reading::Kind;
use crate::run::{RunRecord, TestInfo};
use crate::safety::StopReason;
use crate::stats::summarize;
use crate::verdict::{Level, Verdict};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// This much hotter than the baseline, in °C, is clearly worse.
const HOTTER: f64 = 8.0;
/// This much slower than the baseline, in percent, is clearly worse.
const SLOWER: f64 = 5.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    pub info: TestInfo,
    /// Settled average of the main temperature.
    pub temperature: f64,
    /// Settled average of the main clock, if the part reports one.
    pub clock: Option<f64>,
}

/// Only a run that passed can be a baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAPass;

/// Why a run cannot be compared with a baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    Part,
    Workload,
    TestVersion,
    Duration,
    /// The run did not last its full time.
    NotFinished,
    NoData,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// How much hotter than the baseline in °C. Negative if cooler.
    pub hotter_by: f64,
    /// Whether both runs were measured against their room temperature.
    pub room_adjusted: bool,
    /// How much slower in percent. Negative if faster.
    pub slower_by: Option<f64>,
    /// When the baseline was made.
    pub since: String,
}

impl Comparison {
    // The tiny allowance keeps rounding in the averages from hiding a full step.
    pub fn clearly_hotter(&self) -> bool {
        self.hotter_by >= HOTTER - 1e-9
    }

    pub fn clearly_slower(&self) -> bool {
        self.slower_by
            .is_some_and(|percent| percent >= SLOWER - 1e-9)
    }

    /// A few plain sentences.
    pub fn describe(&self) -> String {
        let heat = match self.hotter_by {
            d if d >= 0.05 => format!("{d:.1} °C hotter than"),
            d if d <= -0.05 => format!("{:.1} °C cooler than", -d),
            _ => "as hot as".into(),
        };
        let mut text = format!("It settled {heat} your baseline from {}", self.since);
        match self.slower_by {
            Some(p) if p >= 0.05 => text += &format!(" and ran {p:.1} % slower."),
            Some(p) if p <= -0.05 => text += &format!(" and ran {:.1} % faster.", -p),
            Some(_) => text += " and ran at the same speed.",
            None => text += ".",
        }
        if self.clearly_hotter() {
            text += " Dust, a failing fan or old thermal paste can cause this.";
        }
        if self.room_adjusted {
            text += " The room temperature is taken into account.";
        } else if self.hotter_by >= 0.05 {
            text += " A warmer room could explain part of the difference.";
        }
        text
    }
}

impl Mismatch {
    pub fn describe(self) -> &'static str {
        match self {
            Mismatch::Part => "The saved run is from another part.",
            Mismatch::Workload => "The saved run is from another kind of test.",
            Mismatch::TestVersion => "The saved run is from another version of the test.",
            Mismatch::Duration => "The saved run had another duration.",
            Mismatch::NotFinished => {
                "This run ended early, so it cannot be compared with your baseline fairly."
            }
            Mismatch::NoData => "There are no temperatures to compare.",
        }
    }
}

/// Settled averages of the main temperature and clock.
fn settled(run: &RunRecord) -> Option<(f64, Option<f64>)> {
    let average = |kind| Some(summarize(&run.samples, &run.main(kind)?.id)?.settled_avg);
    Some((average(Kind::Temperature)?, average(Kind::Clock)))
}

impl Baseline {
    pub fn from_run(run: &RunRecord, verdict: &Verdict) -> Result<Baseline, NotAPass> {
        if verdict.level != Level::Pass || run.reason != StopReason::Finished {
            return Err(NotAPass);
        }
        let (temperature, clock) = settled(run).ok_or(NotAPass)?;
        Ok(Baseline {
            info: run.info.clone(),
            temperature,
            clock,
        })
    }

    /// Loads the baseline for this kind of test, if there is a usable one.
    pub fn load(folder: &Path, info: &TestInfo) -> Option<Baseline> {
        serde_json::from_slice(&fs::read(file(folder, info)).ok()?).ok()
    }

    /// Saves this baseline in place of an earlier one for the same kind of test.
    pub fn save(&self, folder: &Path) -> io::Result<()> {
        write_atomic(&file(folder, &self.info), &serde_json::to_vec_pretty(self)?)
    }
}

/// One file per workload, duration and device.
fn file(folder: &Path, info: &TestInfo) -> PathBuf {
    let plain: String = format!("{} {} s {}", info.workload, info.seconds, info.device)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == ' ' {
                c
            } else {
                '-'
            }
        })
        .collect();
    folder.join(format!("{plain}.json"))
}

pub fn compare(run: &RunRecord, baseline: &Baseline) -> Result<Comparison, Mismatch> {
    let (now, then) = (&run.info, &baseline.info);
    if (&now.device, &now.device_name) != (&then.device, &then.device_name) {
        return Err(Mismatch::Part);
    }
    if now.workload != then.workload {
        return Err(Mismatch::Workload);
    }
    if now.test_version != then.test_version {
        return Err(Mismatch::TestVersion);
    }
    if now.seconds != then.seconds {
        return Err(Mismatch::Duration);
    }
    if run.reason != StopReason::Finished {
        return Err(Mismatch::NotFinished);
    }
    let (temperature, clock) = settled(run).ok_or(Mismatch::NoData)?;
    let rooms = now.room_temperature.zip(then.room_temperature);
    let warmer_room = rooms.map_or(0.0, |(now, then)| now - then);
    Ok(Comparison {
        hotter_by: temperature - baseline.temperature - warmer_room,
        room_adjusted: rooms.is_some(),
        slower_by: clock
            .zip(baseline.clock)
            .filter(|(_, then)| *then > 0.0)
            .map(|(now, then)| (then - now) / then * 100.0),
        since: then.started.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::Reading;
    use crate::run::examples;
    use crate::verdict::judge;

    /// A finished run that settled at this temperature and clock.
    fn run(temperature: f64, clock: f64) -> RunRecord {
        let mut run = examples::run(&[40.0, temperature, temperature, temperature]);
        for i in 0..4 {
            examples::set(&mut run, i, "clock", Reading::Value(clock));
        }
        run
    }

    fn baseline() -> Baseline {
        let run = run(70.0, 4000.0);
        Baseline::from_run(&run, &judge(&run, None)).unwrap()
    }

    #[test]
    fn only_a_pass_can_become_a_baseline() {
        let good = run(70.0, 4000.0);
        let baseline = Baseline::from_run(&good, &judge(&good, None)).unwrap();
        assert_eq!((baseline.temperature, baseline.clock), (70.0, Some(4000.0)));
        for level in [Level::Fail, Level::Inconclusive, Level::Warning] {
            let verdict = Verdict {
                level,
                reasons: vec!["because".into()],
            };
            assert_eq!(Baseline::from_run(&good, &verdict), Err(NotAPass));
        }
    }

    #[test]
    fn eight_degrees_or_five_percent_is_clearly_worse() {
        for (temperature, clock, hotter, slower) in [
            (70.0, 4000.0, false, false),
            (77.9, 4000.0, false, false),
            (78.0, 4000.0, true, false),
            (70.0, 3804.0, false, false),
            (70.0, 3800.0, false, true),
            (90.0, 3000.0, true, true),
            (50.0, 5000.0, false, false),
        ] {
            let c = compare(&run(temperature, clock), &baseline()).unwrap();
            assert_eq!(
                (c.clearly_hotter(), c.clearly_slower()),
                (hotter, slower),
                "{temperature} °C at {clock} MHz"
            );
        }
    }

    #[test]
    fn a_clearly_worse_run_gets_a_warning_with_the_reason() {
        let verdict = judge(&run(79.0, 4000.0), Some(&baseline()));
        assert_eq!(verdict.level, Level::Warning);
        let reason = &verdict.reasons[0];
        assert!(
            reason.contains("9.0 °C hotter") && reason.contains("2026-12-19"),
            "{reason}"
        );
        let verdict = judge(&run(70.0, 3600.0), Some(&baseline()));
        assert_eq!(verdict.level, Level::Warning);
        assert!(
            verdict.reasons[0].contains("10.0 % slower"),
            "{:?}",
            verdict.reasons
        );
        assert_eq!(
            judge(&run(71.0, 3990.0), Some(&baseline())).level,
            Level::Pass
        );
    }

    #[test]
    fn only_the_same_kind_of_test_is_compared() {
        let changed = |change: fn(&mut TestInfo)| {
            let mut run = run(95.0, 1000.0);
            change(&mut run.info);
            assert_eq!(
                judge(&run, Some(&baseline())).level,
                Level::Pass,
                "no unfair warning"
            );
            compare(&run, &baseline()).unwrap_err()
        };
        assert_eq!(
            changed(|i| i.device_name = "Another CPU".into()),
            Mismatch::Part
        );
        assert_eq!(changed(|i| i.workload = "other".into()), Mismatch::Workload);
        assert_eq!(changed(|i| i.test_version = 2), Mismatch::TestVersion);
        assert_eq!(changed(|i| i.seconds = 120), Mismatch::Duration);
    }

    #[test]
    fn a_run_that_ended_early_is_not_compared() {
        let early = RunRecord {
            reason: StopReason::UserStopped,
            ..run(70.0, 4000.0)
        };
        assert_eq!(compare(&early, &baseline()), Err(Mismatch::NotFinished));
    }

    #[test]
    fn a_hot_room_is_taken_into_account_if_both_are_known() {
        let mut cool = baseline();
        cool.info.room_temperature = Some(18.0);
        let mut summer = run(80.0, 4000.0);
        summer.info.room_temperature = Some(30.0);
        let c = compare(&summer, &cool).unwrap();
        assert_eq!((c.hotter_by, c.room_adjusted), (-2.0, true));
        assert!(!c.describe().contains("warmer room"));
        assert_eq!(judge(&summer, Some(&cool)).level, Level::Pass);
    }

    #[test]
    fn without_room_temperatures_the_room_is_named_as_a_possible_cause() {
        let mut one_known = baseline();
        one_known.info.room_temperature = Some(18.0);
        for baseline in [baseline(), one_known] {
            let c = compare(&run(80.0, 4000.0), &baseline).unwrap();
            assert_eq!((c.hotter_by, c.room_adjusted), (10.0, false));
            assert!(c.describe().contains("warmer room"), "{}", c.describe());
        }
    }

    #[test]
    fn baselines_are_kept_per_kind_of_test() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("baselines");
        let ten_minutes = baseline();
        assert_eq!(Baseline::load(&folder, &ten_minutes.info), None);
        ten_minutes.save(&folder).unwrap();
        let mut two_minutes = baseline();
        two_minutes.info.seconds = 120;
        two_minutes.temperature = 65.0;
        // As for a graphics card, whose address has characters Windows refuses.
        two_minutes.info.device = "0000:03:00.0/..".into();
        two_minutes.save(&folder).unwrap();

        assert_eq!(
            Baseline::load(&folder, &ten_minutes.info),
            Some(ten_minutes.clone())
        );
        assert_eq!(
            Baseline::load(&folder, &two_minutes.info),
            Some(two_minutes)
        );
        let newer = Baseline {
            temperature: 71.0,
            ..ten_minutes
        };
        newer.save(&folder).unwrap();
        assert_eq!(Baseline::load(&folder, &newer.info), Some(newer));
        let names: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.iter().all(|n| !n.to_str().unwrap().contains(':')));
    }

    #[test]
    fn a_damaged_baseline_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        baseline().save(dir.path()).unwrap();
        let file = fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        fs::write(file, "{").unwrap();
        assert_eq!(Baseline::load(dir.path(), &baseline().info), None);
    }
}
