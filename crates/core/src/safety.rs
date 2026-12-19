//! The rules that decide whether a stress test may start and must stop.
//!
//! Nothing here reads a clock or a sensor. Everything is passed in, so every
//! dangerous situation can be tested without heating anything.

use crate::reading::{Component, Kind, Reading, SensorId, SensorInfo};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{Duration, SystemTime};

/// Distance kept from the temperature the hardware calls critical.
const MARGIN: f64 = 5.0;
/// Limit when the hardware reports no believable critical temperature.
const FALLBACK_LIMIT: f64 = 90.0;
/// How far below its limit a part must be before a test starts.
const HEADROOM: f64 = 15.0;
/// How long a test may run without a good set of readings. The worker uses the
/// same time for missing heartbeats.
pub const PATIENCE: Duration = Duration::from_secs(2);
/// A temperature that has not moved after this long under load is not real.
const STUCK_AFTER: Duration = Duration::from_secs(30);
/// How far the wall clock may run ahead before the PC must have slept.
const SLEPT: Duration = Duration::from_secs(5);

/// The highest limit allowed for a sensor with this critical temperature.
pub fn hardware_limit(critical: Option<f64>) -> f64 {
    match critical {
        Some(critical) if (60.0..=120.0).contains(&critical) => critical - MARGIN,
        _ => FALLBACK_LIMIT,
    }
}

/// The limit in use. The user can lower it but never raise it.
pub fn effective_limit(critical: Option<f64>, user: Option<f64>) -> f64 {
    // `min` ignores NaN, so a nonsense user limit changes nothing.
    hardware_limit(critical).min(user.unwrap_or(f64::INFINITY))
}

/// A temperature in °C, if the reading holds a believable one.
fn believable(reading: Option<&Reading>) -> Option<f64> {
    reading?
        .value()
        .filter(|degrees| (1.0..=150.0).contains(degrees))
}

fn find<'a>(readings: &'a [(SensorId, Reading)], id: &SensorId) -> Option<&'a Reading> {
    readings
        .iter()
        .find(|(i, _)| i == id)
        .map(|(_, reading)| reading)
}

/// A temperature that is watched during a test.
#[derive(Debug, Clone, PartialEq)]
pub struct Guard {
    pub id: SensorId,
    pub label: String,
    pub primary: bool,
    pub limit: f64,
    pub hardware_limit: f64,
}

pub struct PreflightInput<'a> {
    pub part: Component,
    /// The device to test, as in [`SensorInfo::device`].
    pub device: &'a str,
    pub sensors: &'a [SensorInfo],
    pub readings: &'a [(SensorId, Reading)],
    pub user_limit: Option<f64>,
    pub on_battery: bool,
    pub test_running: bool,
}

/// Why a test may not start.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    NoTemperature,
    TooWarm {
        label: String,
        value: f64,
        limit: f64,
    },
    OnBattery,
    AlreadyRunning,
    /// Results could not be saved.
    CannotSave(String),
    CannotStart(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NoTemperature => {
                write!(
                    f,
                    "Its temperature cannot be read, so the test could not be stopped in time."
                )
            }
            Refusal::TooWarm {
                label,
                value,
                limit,
            } => write!(
                f,
                "{label} is {value:.0} °C. It must be at least {HEADROOM:.0} °C below the \
                 {limit:.0} °C limit before starting."
            ),
            Refusal::OnBattery => write!(f, "The PC is running on battery. Plug it in first."),
            Refusal::AlreadyRunning => write!(f, "Another test is already running."),
            Refusal::CannotSave(why) => write!(f, "The results could not be saved: {why}."),
            Refusal::CannotStart(why) => write!(f, "The test could not be started: {why}."),
        }
    }
}

/// Checks everything that must be true before a test starts, and returns the
/// temperatures to watch.
pub fn preflight(input: &PreflightInput) -> Result<Vec<Guard>, Vec<Refusal>> {
    let mut guards = Vec::new();
    let mut refusals = Vec::new();
    for sensor in input.sensors.iter().filter(|s| {
        s.component == input.part && s.device == input.device && s.kind == Kind::Temperature
    }) {
        // A sensor that does not work now cannot guard anything later.
        let Some(value) = believable(find(input.readings, &sensor.id)) else {
            continue;
        };
        let limit = effective_limit(sensor.critical, input.user_limit);
        if value > limit - HEADROOM {
            refusals.push(Refusal::TooWarm {
                label: sensor.label.clone(),
                value,
                limit,
            });
        }
        guards.push(Guard {
            id: sensor.id.clone(),
            label: sensor.label.clone(),
            primary: sensor.primary,
            limit,
            hardware_limit: hardware_limit(sensor.critical),
        });
    }
    if !guards.iter().any(|g| g.primary) {
        refusals.insert(0, Refusal::NoTemperature);
    }
    if input.on_battery {
        refusals.push(Refusal::OnBattery);
    }
    if input.test_running {
        refusals.push(Refusal::AlreadyRunning);
    }
    if refusals.is_empty() {
        Ok(guards)
    } else {
        Err(refusals)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StopReason {
    Finished,
    UserStopped,
    LimitReached {
        sensor: String,
        value: f64,
        limit: f64,
        /// The user's own lower limit was reached, not the hardware-based one.
        user_lowered: bool,
    },
    SensorLost,
    SensorStuck,
    CalculationError,
    DeviceLost,
    WorkerCrashed,
    /// The PC slept, froze or restarted during the test.
    Interrupted,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// All temperatures are fresh and safe: let the worker continue.
    Heartbeat,
    /// Something could not be read: send nothing, and look again soon.
    Hold,
    Stop(StopReason),
}

/// Judges every set of readings taken during a test.
pub struct Watchdog {
    guards: Vec<Guard>,
    start: Duration,
    /// When every temperature was last readable and safe.
    last_good: Duration,
    /// Both clocks at the previous look, to notice that the PC slept.
    last_look: (Duration, SystemTime),
    /// First main temperature seen, and whether it has changed since.
    first: Option<f64>,
    moved: bool,
}

impl Watchdog {
    /// `mono` is time since any fixed moment, from a clock that stands still
    /// while the PC sleeps. `wall` is the time of day, which does not.
    pub fn new(guards: Vec<Guard>, mono: Duration, wall: SystemTime) -> Watchdog {
        Watchdog {
            guards,
            start: mono,
            last_good: mono,
            last_look: (mono, wall),
            first: None,
            moved: false,
        }
    }

    pub fn observe(
        &mut self,
        mono: Duration,
        wall: SystemTime,
        readings: &[(SensorId, Reading)],
    ) -> Action {
        let slept = self.slept(mono, wall);
        self.last_look = (mono, wall);

        let temperatures: Vec<_> = self
            .guards
            .iter()
            .map(|g| (g, believable(find(readings, &g.id))))
            .collect();

        // Heat comes first: nothing else may hide it.
        for (guard, value) in &temperatures {
            if let Some(value) = value.filter(|v| *v >= guard.limit) {
                let user_lowered = value < guard.hardware_limit;
                return Action::Stop(StopReason::LimitReached {
                    sensor: guard.label.clone(),
                    value,
                    limit: if user_lowered {
                        guard.limit
                    } else {
                        guard.hardware_limit
                    },
                    user_lowered,
                });
            }
        }
        if slept {
            return Action::Stop(StopReason::Interrupted);
        }
        if mono.saturating_sub(self.last_good) >= PATIENCE {
            return Action::Stop(StopReason::SensorLost);
        }
        // Having nothing to watch is never safe.
        if temperatures.is_empty() || temperatures.iter().any(|(_, value)| value.is_none()) {
            return Action::Hold;
        }

        let main = temperatures
            .iter()
            .find(|(guard, _)| guard.primary)
            .and_then(|(_, v)| *v);
        self.moved |= self.first.is_some() && main != self.first;
        self.first = self.first.or(main);
        if !self.moved && mono.saturating_sub(self.start) >= STUCK_AFTER {
            return Action::Stop(StopReason::SensorStuck);
        }

        self.last_good = mono;
        Action::Heartbeat
    }

    /// Whether the time of day moved much further than the clock that stands
    /// still during sleep. Setting the clock back is harmless.
    fn slept(&self, mono: Duration, wall: SystemTime) -> bool {
        let (last_mono, last_wall) = self.last_look;
        let passed = wall.duration_since(last_wall).unwrap_or_default();
        passed.saturating_sub(mono.saturating_sub(last_mono)) > SLEPT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Limits

    #[test]
    fn the_limit_is_five_degrees_below_critical() {
        assert_eq!(hardware_limit(Some(100.0)), 95.0);
        assert_eq!(hardware_limit(Some(110.0)), 105.0);
        assert_eq!(hardware_limit(Some(60.0)), 55.0);
        assert_eq!(hardware_limit(Some(120.0)), 115.0);
    }

    #[test]
    fn a_missing_or_unbelievable_critical_value_means_90() {
        for critical in [
            None,
            Some(50.0),
            Some(130.0),
            Some(0.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            assert_eq!(hardware_limit(critical), 90.0, "{critical:?}");
        }
    }

    #[test]
    fn the_user_can_lower_the_limit_but_never_raise_it() {
        assert_eq!(effective_limit(Some(100.0), None), 95.0);
        assert_eq!(effective_limit(Some(100.0), Some(80.0)), 80.0);
        assert_eq!(effective_limit(Some(100.0), Some(99.0)), 95.0);
        assert_eq!(effective_limit(None, Some(95.0)), 90.0);
        assert_eq!(effective_limit(Some(100.0), Some(f64::NAN)), 95.0);
    }

    // Before a test

    fn sensors() -> Vec<SensorInfo> {
        let gpu = |id: &str| {
            SensorInfo::new(Component::Gpu, "0000:03:00.0", "RX 6600", id.into())
                .measures(Kind::Temperature, id)
        };
        vec![
            gpu("junction").primary(true).critical(Some(110.0)),
            gpu("mem").critical(Some(100.0)),
            gpu("usage").measures(Kind::Usage, "Usage").primary(true),
            SensorInfo::new(Component::Cpu, "cpu", "i5", "package".into())
                .measures(Kind::Temperature, "package")
                .primary(true)
                .critical(Some(100.0)),
        ]
    }

    fn readings(list: &[(&str, f64)]) -> Vec<(SensorId, Reading)> {
        list.iter()
            .map(|(id, v)| (SensorId(id.to_string()), Reading::Value(*v)))
            .collect()
    }

    const COOL: &[(&str, f64)] = &[("junction", 58.0), ("mem", 60.0), ("package", 35.0)];

    fn check(
        readings: &[(SensorId, Reading)],
        change: impl FnOnce(&mut PreflightInput),
    ) -> Result<Vec<Guard>, Vec<Refusal>> {
        let sensors = sensors();
        let mut input = PreflightInput {
            part: Component::Gpu,
            device: "0000:03:00.0",
            sensors: &sensors,
            readings,
            user_limit: None,
            on_battery: false,
            test_running: false,
        };
        change(&mut input);
        preflight(&input)
    }

    #[test]
    fn a_safe_start_watches_every_temperature_of_that_part_only() {
        let guards = check(&readings(COOL), |_| {}).unwrap();
        let summary: Vec<_> = guards
            .iter()
            .map(|g| (g.label.as_str(), g.primary, g.limit))
            .collect();
        assert_eq!(summary, [("junction", true, 105.0), ("mem", false, 95.0)]);
    }

    #[test]
    fn a_lowered_limit_applies_to_every_temperature() {
        let guards = check(&readings(COOL), |i| i.user_limit = Some(98.0)).unwrap();
        let limits: Vec<_> = guards.iter().map(|g| (g.limit, g.hardware_limit)).collect();
        assert_eq!(limits, [(98.0, 105.0), (95.0, 95.0)]);
    }

    #[test]
    fn refuses_without_a_believable_main_temperature() {
        for bad in [
            Reading::Error("gone".into()),
            Reading::NotSupported,
            Reading::NeedsPermission,
            Reading::Value(f64::NAN),
            Reading::Value(-273.0),
            Reading::Value(0.0),
            Reading::Value(900.0),
        ] {
            let mut now = readings(COOL);
            now[0].1 = bad.clone();
            assert_eq!(
                check(&now, |_| {}),
                Err(vec![Refusal::NoTemperature]),
                "{bad:?}"
            );
        }
        assert_eq!(check(&[], |_| {}), Err(vec![Refusal::NoTemperature]));
        assert_eq!(
            check(&readings(COOL), |i| i.device = "other"),
            Err(vec![Refusal::NoTemperature])
        );
    }

    #[test]
    fn a_secondary_sensor_that_never_worked_is_not_watched() {
        let mut now = readings(COOL);
        now[1].1 = Reading::NotSupported;
        assert_eq!(check(&now, |_| {}).unwrap().len(), 1);
    }

    #[test]
    fn refuses_within_15_degrees_of_any_limit() {
        assert!(check(&readings(&[("junction", 90.0), ("mem", 80.0)]), |_| {}).is_ok());
        let too_warm = |label: &str, value, limit| {
            Err(vec![Refusal::TooWarm {
                label: label.into(),
                value,
                limit,
            }])
        };
        let hot = readings(&[("junction", 90.5), ("mem", 60.0)]);
        assert_eq!(check(&hot, |_| {}), too_warm("junction", 90.5, 105.0));
        let hot = readings(&[("junction", 60.0), ("mem", 80.5)]);
        assert_eq!(check(&hot, |_| {}), too_warm("mem", 80.5, 95.0));
    }

    #[test]
    fn refuses_on_battery_or_during_another_test_and_gives_every_reason() {
        let refused = check(&[], |i| (i.on_battery, i.test_running) = (true, true)).unwrap_err();
        assert_eq!(
            refused,
            [
                Refusal::NoTemperature,
                Refusal::OnBattery,
                Refusal::AlreadyRunning
            ]
        );
    }

    // During a test

    struct Run {
        dog: Watchdog,
        wall: SystemTime,
    }

    const START: Duration = Duration::from_secs(1000);

    impl Run {
        fn start() -> Run {
            Run::with_limit(None)
        }

        fn with_limit(user_limit: Option<f64>) -> Run {
            let guards = check(&readings(COOL), |i| i.user_limit = user_limit).unwrap();
            let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
            Run {
                dog: Watchdog::new(guards, START, wall),
                wall,
            }
        }

        /// Observes `readings` this many seconds into the test.
        fn at(&mut self, seconds: f64, readings: &[(SensorId, Reading)]) -> Action {
            let elapsed = Duration::from_secs_f64(seconds);
            self.dog
                .observe(START + elapsed, self.wall + elapsed, readings)
        }
    }

    #[test]
    fn safe_readings_allow_a_heartbeat() {
        let mut run = Run::start();
        assert_eq!(run.at(0.25, &readings(COOL)), Action::Heartbeat);
        assert_eq!(
            run.at(0.5, &readings(&[("junction", 104.9), ("mem", 94.9)])),
            Action::Heartbeat
        );
    }

    #[test]
    fn reaching_any_limit_stops_at_once() {
        for (hot, label, value, limit) in [
            (
                [("junction", 105.0), ("mem", 60.0)],
                "junction",
                105.0,
                105.0,
            ),
            ([("junction", 60.0), ("mem", 97.0)], "mem", 97.0, 95.0),
        ] {
            let expected = StopReason::LimitReached {
                sensor: label.into(),
                value,
                limit,
                user_lowered: false,
            };
            assert_eq!(
                Run::start().at(0.25, &readings(&hot)),
                Action::Stop(expected)
            );
        }
    }

    #[test]
    fn a_lowered_limit_is_told_apart_from_the_hardware_one() {
        let user_lowered = |value: f64| {
            let mut run = Run::with_limit(Some(80.0));
            match run.at(0.25, &readings(&[("junction", value), ("mem", 60.0)])) {
                Action::Stop(StopReason::LimitReached { user_lowered, .. }) => user_lowered,
                other => panic!("{other:?}"),
            }
        };
        assert!(user_lowered(80.0));
        assert!(!user_lowered(106.0), "a sudden jump past the real limit");
    }

    #[test]
    fn overheating_stops_the_test_even_if_another_sensor_is_lost() {
        let mut now = readings(&[("junction", 60.0), ("mem", 99.0)]);
        now[0].1 = Reading::Error("gone".into());
        let action = Run::start().at(0.25, &now);
        assert!(
            matches!(action, Action::Stop(StopReason::LimitReached { .. })),
            "{action:?}"
        );
    }

    #[test]
    fn a_bad_reading_holds_and_two_seconds_of_them_stops() {
        let mut lost = readings(COOL);
        lost[0].1 = Reading::Error("gone".into());
        let mut run = Run::start();
        assert_eq!(run.at(1.0, &readings(COOL)), Action::Heartbeat);
        assert_eq!(run.at(1.25, &lost), Action::Hold);
        assert_eq!(run.at(2.75, &lost), Action::Hold);
        assert_eq!(run.at(3.0, &lost), Action::Stop(StopReason::SensorLost));
    }

    #[test]
    fn a_short_gap_is_forgiven() {
        let mut run = Run::start();
        assert_eq!(run.at(1.0, &[]), Action::Hold);
        assert_eq!(run.at(1.5, &readings(COOL)), Action::Heartbeat);
        assert_eq!(run.at(3.0, &[]), Action::Hold);
    }

    #[test]
    fn nonsense_values_never_count_as_safe() {
        for nonsense in [f64::NAN, -5.0, 0.0, 900.0] {
            let now = readings(&[("junction", nonsense), ("mem", 60.0)]);
            assert_eq!(Run::start().at(0.25, &now), Action::Hold, "{nonsense}");
        }
    }

    #[test]
    fn having_nothing_to_watch_is_never_safe() {
        let mut dog = Watchdog::new(Vec::new(), START, SystemTime::UNIX_EPOCH);
        assert_eq!(
            dog.observe(START, SystemTime::UNIX_EPOCH, &readings(COOL)),
            Action::Hold
        );
    }

    #[test]
    fn losing_a_secondary_sensor_also_stops_the_test() {
        let mut run = Run::start();
        let only_main = readings(&[("junction", 60.0)]);
        assert_eq!(run.at(0.25, &only_main), Action::Hold);
        assert_eq!(
            run.at(2.0, &only_main),
            Action::Stop(StopReason::SensorLost)
        );
    }

    #[test]
    fn readings_that_arrive_too_late_stop_the_test() {
        let mut run = Run::start();
        assert_eq!(run.at(0.25, &readings(COOL)), Action::Heartbeat);
        assert_eq!(
            run.at(4.0, &readings(COOL)),
            Action::Stop(StopReason::SensorLost)
        );
    }

    /// Feeds the same main temperature four times a second.
    fn steady(run: &mut Run, seconds: std::ops::Range<u32>, value: f64) -> Vec<Action> {
        (seconds.start * 4..seconds.end * 4)
            .map(|i| {
                run.at(
                    f64::from(i) / 4.0,
                    &readings(&[("junction", value), ("mem", 60.0)]),
                )
            })
            .collect()
    }

    #[test]
    fn a_temperature_that_never_moves_is_stuck() {
        let mut run = Run::start();
        assert!(
            steady(&mut run, 0..30, 58.0)
                .iter()
                .all(|a| *a == Action::Heartbeat)
        );
        let now = readings(&[("junction", 58.0), ("mem", 75.0)]);
        assert_eq!(run.at(30.0, &now), Action::Stop(StopReason::SensorStuck));
    }

    #[test]
    fn a_temperature_that_rose_and_settled_is_fine() {
        let mut run = Run::start();
        steady(&mut run, 0..5, 58.0);
        assert!(
            steady(&mut run, 5..120, 78.0)
                .iter()
                .all(|a| *a == Action::Heartbeat)
        );
    }

    #[test]
    fn waking_from_sleep_ends_the_test() {
        let mut run = Run::start();
        assert_eq!(run.at(1.0, &readings(COOL)), Action::Heartbeat);
        run.wall += Duration::from_secs(10);
        assert_eq!(
            run.at(1.25, &readings(COOL)),
            Action::Stop(StopReason::Interrupted)
        );
    }

    #[test]
    fn small_or_backward_clock_corrections_are_ignored() {
        let mut run = Run::start();
        assert_eq!(run.at(1.0, &readings(COOL)), Action::Heartbeat);
        run.wall += Duration::from_secs(1);
        assert_eq!(run.at(1.25, &readings(COOL)), Action::Heartbeat);
        run.wall -= Duration::from_secs(3600);
        assert_eq!(run.at(1.5, &readings(COOL)), Action::Heartbeat);
        assert_eq!(run.at(1.75, &readings(COOL)), Action::Heartbeat);
    }

    #[test]
    fn every_refusal_explains_itself() {
        let warm = Refusal::TooWarm {
            label: "Junction".into(),
            value: 91.2,
            limit: 105.0,
        };
        assert_eq!(
            warm.to_string(),
            "Junction is 91 °C. It must be at least 15 °C below the 105 °C limit before starting."
        );
    }
}
