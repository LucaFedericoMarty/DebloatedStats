//! Turns a finished test into a verdict with reasons.

use crate::baseline::{Baseline, compare};
use crate::reading::Component;
use crate::run::RunRecord;
use crate::safety::StopReason;
use serde::{Deserialize, Serialize};

/// Most serious first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    Fail,
    Inconclusive,
    Warning,
    Pass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub level: Level,
    /// Most serious first. Never empty.
    pub reasons: Vec<String>,
}

/// Judges a finished run. The most serious finding decides the level, and every
/// finding is told.
pub fn judge(run: &RunRecord, baseline: Option<&Baseline>) -> Verdict {
    let part = match run.info.part {
        Component::Cpu => "CPU",
        Component::Gpu => "graphics card",
        Component::Ram => "memory",
        Component::Storage => "drive",
    };
    let mut findings: Vec<(Level, String)> = Vec::new();

    if run.calculation_errors > 0 && run.reason != StopReason::CalculationError {
        findings.push((Level::Fail, format!("The {part} gave a wrong result.")));
    }
    if run.device_lost && run.reason != StopReason::DeviceLost {
        let text = format!("The driver lost contact with the {part}.");
        findings.push((Level::Fail, text));
    }
    match (ending(&run.reason, part), &run.detail) {
        (Some((level, text)), Some(detail)) => {
            findings.push((level, format!("{text} Details: {detail}")));
        }
        (Some(finding), None) => findings.push(finding),
        // Something went wrong after the test itself had finished.
        (None, Some(detail)) => findings.push((Level::Inconclusive, detail.clone())),
        (None, None) if run.blocks == 0 => {
            let text = "No work was done, so this run says nothing about the hardware.";
            findings.push((Level::Inconclusive, text.into()));
        }
        (None, None) => {}
    }
    if let Some(events) = run.throttle_events().filter(|events| *events > 0.0) {
        let times = if events == 1.0 { "time" } else { "times" };
        let text = format!(
            "Heat made the {part} slow down {events:.0} {times}. \
             Better cooling or cleaning out dust may help."
        );
        findings.push((Level::Warning, text));
    }

    let comparison = baseline.and_then(|baseline| compare(run, baseline).ok());
    if let Some(comparison) = comparison.filter(|c| c.clearly_hotter() || c.clearly_slower()) {
        findings.push((Level::Warning, comparison.describe()));
    }

    findings.sort_by_key(|(level, _)| *level);
    match findings.first() {
        Some((level, _)) => Verdict {
            level: *level,
            reasons: findings.iter().map(|(_, text)| text.clone()).collect(),
        },
        None => Verdict {
            level: Level::Pass,
            reasons: vec![
                "No problems were found in this run. That is a good sign, but not proof \
                 that the hardware is perfect."
                    .into(),
            ],
        },
    }
}

/// What the way a test ended says about it. `None` if it simply finished.
fn ending(reason: &StopReason, part: &str) -> Option<(Level, String)> {
    Some(match reason {
        StopReason::Finished => return None,
        StopReason::CalculationError => {
            let text = format!(
                "The {part} gave a wrong result. A healthy one never does. \
                 If it is overclocked or undervolted, undo that first."
            );
            (Level::Fail, text)
        }
        StopReason::DeviceLost => (
            Level::Fail,
            format!("The driver lost contact with the {part} under load."),
        ),
        StopReason::LimitReached {
            sensor,
            value,
            limit,
            user_lowered,
        } => {
            let whose = if *user_lowered {
                "your own limit"
            } else {
                "the safe limit"
            };
            let text = format!(
                "{sensor} reached {value:.1} °C, so the test stopped at {whose} of {limit:.0} °C."
            );
            (
                if *user_lowered {
                    Level::Warning
                } else {
                    Level::Fail
                },
                text,
            )
        }
        StopReason::UserStopped => (Level::Inconclusive, "You stopped the test early.".into()),
        StopReason::SensorLost => (
            Level::Inconclusive,
            "A temperature could no longer be read, so the test stopped to be safe.".into(),
        ),
        StopReason::SensorStuck => (
            Level::Inconclusive,
            "The temperature never changed under load, so it cannot be trusted.".into(),
        ),
        StopReason::WorkerCrashed => (
            Level::Inconclusive,
            "The test process ended unexpectedly. This can be a bug in this program or \
             unstable hardware. Run it again to see whether it repeats."
                .into(),
        ),
        StopReason::Interrupted => (
            Level::Inconclusive,
            "The test was cut off. If the PC froze or restarted by itself, it may be \
             unstable under load."
                .into(),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::Reading;
    use crate::run::examples;

    fn ended(reason: StopReason) -> Verdict {
        judge(
            &RunRecord {
                reason,
                ..examples::run(&[40.0, 70.0])
            },
            None,
        )
    }

    fn limit(user_lowered: bool) -> StopReason {
        StopReason::LimitReached {
            sensor: "Package temperature".into(),
            value: 95.4,
            limit: 95.0,
            user_lowered,
        }
    }

    #[test]
    fn a_clean_run_passes_without_claiming_proof() {
        let verdict = ended(StopReason::Finished);
        assert_eq!(verdict.level, Level::Pass);
        assert!(verdict.reasons[0].contains("No problems were found in this run"));
        assert!(verdict.reasons[0].contains("not proof"));
    }

    #[test]
    fn errors_driver_resets_and_the_hardware_limit_fail() {
        for reason in [
            StopReason::CalculationError,
            StopReason::DeviceLost,
            limit(false),
        ] {
            assert_eq!(ended(reason.clone()).level, Level::Fail, "{reason:?}");
        }
        let text = &ended(limit(false)).reasons[0];
        assert!(
            text.contains("Package temperature") && text.contains("95 °C"),
            "{text}"
        );
    }

    #[test]
    fn runs_that_were_cut_short_are_inconclusive() {
        for reason in [
            StopReason::UserStopped,
            StopReason::SensorLost,
            StopReason::SensorStuck,
            StopReason::WorkerCrashed,
            StopReason::Interrupted,
        ] {
            assert_eq!(
                ended(reason.clone()).level,
                Level::Inconclusive,
                "{reason:?}"
            );
        }
    }

    #[test]
    fn a_limit_the_user_lowered_is_only_a_warning() {
        assert_eq!(ended(limit(true)).level, Level::Warning);
    }

    #[test]
    fn throttling_during_the_run_is_a_warning() {
        let mut run = examples::run(&[40.0, 70.0, 80.0]);
        examples::set(&mut run, 2, "throttle", Reading::Value(9.0));
        let verdict = judge(&run, None);
        assert_eq!(verdict.level, Level::Warning);
        assert!(verdict.reasons[0].contains('2'), "{:?}", verdict.reasons);
    }

    #[test]
    fn an_error_outranks_the_user_stopping() {
        let run = RunRecord {
            calculation_errors: 1,
            reason: StopReason::UserStopped,
            ..examples::run(&[40.0, 70.0])
        };
        let verdict = judge(&run, None);
        assert_eq!(verdict.level, Level::Fail);
        assert_eq!(
            verdict.reasons.len(),
            2,
            "both are told: {:?}",
            verdict.reasons
        );
    }

    #[test]
    fn stopping_early_outranks_throttling_but_both_are_told() {
        let mut run = examples::run(&[40.0, 70.0]);
        run.reason = StopReason::UserStopped;
        examples::set(&mut run, 1, "throttle", Reading::Value(8.0));
        let verdict = judge(&run, None);
        assert_eq!(
            (verdict.level, verdict.reasons.len()),
            (Level::Inconclusive, 2)
        );
    }

    #[test]
    fn a_finished_run_without_any_work_is_inconclusive() {
        let run = RunRecord {
            blocks: 0,
            ..examples::run(&[40.0, 41.0])
        };
        assert_eq!(judge(&run, None).level, Level::Inconclusive);
    }

    #[test]
    fn a_problem_noted_after_the_end_is_never_hidden() {
        let detail = Some("The test process could not be ended.".into());
        let verdict = judge(
            &RunRecord {
                detail,
                ..examples::run(&[40.0, 70.0])
            },
            None,
        );
        assert_eq!(verdict.level, Level::Inconclusive);
        assert!(
            verdict.reasons[0].contains("could not be ended"),
            "{verdict:?}"
        );
    }

    #[test]
    fn details_of_an_error_are_passed_on() {
        let run = RunRecord {
            detail: Some("thread 3".into()),
            reason: StopReason::CalculationError,
            ..examples::run(&[40.0])
        };
        assert!(judge(&run, None).reasons[0].contains("thread 3"));
    }
}
