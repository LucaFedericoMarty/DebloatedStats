//! Breaks the safety system in every way we could think of. The load must end
//! each time. All of it uses workloads that only sleep.

#![cfg(all(target_os = "linux", debug_assertions))]

use debloatedstats::drill::{Behaviour, FakeCpu};
use debloatedstats::supervisor::{Status, Supervisor, TestRequest};
use ds_core::reading::Component;
use ds_core::safety::{Refusal, StopReason};
use ds_stress::protocol::{FromWorker, ToWorker};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const APP: &str = env!("CARGO_BIN_EXE_debloatedstats");
/// The longest a load may go on after something breaks.
const DEADLINE: Duration = Duration::from_millis(2500);

fn seconds(s: f64) -> Duration {
    Duration::from_secs_f64(s)
}

/// Whether a process still runs. One that ended but was not collected yet does
/// not count.
fn alive(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let state = stat
        .rsplit(')')
        .next()
        .unwrap_or_default()
        .trim_start()
        .chars()
        .next();
    !matches!(state, None | Some('Z' | 'X'))
}

fn gone_within(pid: u32, limit: Duration) -> bool {
    let start = Instant::now();
    while alive(pid) {
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

fn signal(pid: u32, name: &str) {
    assert!(
        Command::new("kill")
            .args([name, &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
}

fn worker(workload: &str, seconds: u64) -> Command {
    let mut command = Command::new(APP);
    command.args(["--worker", workload, "--seconds", &seconds.to_string()]);
    command
}

struct Test {
    supervisor: Supervisor,
    pid: u32,
    folder: TempDir,
}

fn request(folder: &Path, duration: f64) -> TestRequest {
    TestRequest {
        part: Component::Cpu,
        device: "cpu".into(),
        duration: seconds(duration),
        user_limit: None,
        on_battery: false,
        lock_file: folder.join("data/test.lock"),
    }
}

fn start(behaviour: Behaviour, command: Command, duration: f64) -> Test {
    let folder = tempfile::tempdir().unwrap();
    let provider = Box::new(FakeCpu::new(behaviour));
    let supervisor = Supervisor::start(request(folder.path(), duration), provider, command)
        .unwrap_or_else(|refusals| panic!("refused: {refusals:?}"));
    let pid = supervisor.worker_pid();
    Test {
        supervisor,
        pid,
        folder,
    }
}

impl Test {
    fn wait_for(&self, what: &str, limit: Duration, done: impl Fn(&Status) -> bool) -> Status {
        let start = Instant::now();
        loop {
            let status = self.supervisor.status();
            if done(&status) {
                return status;
            }
            assert!(
                start.elapsed() < limit,
                "no {what} within {limit:?}: {:?}",
                status.ended
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn working(&self) {
        self.wait_for("progress", seconds(5.0), |s| s.blocks > 0);
        assert!(alive(self.pid));
    }

    /// Waits for the end, and checks that the worker is really gone.
    fn ended(&self, limit: Duration) -> StopReason {
        let reason = self
            .wait_for("end", limit, |s| s.ended.is_some())
            .ended
            .unwrap();
        assert!(
            !alive(self.pid),
            "the worker is still running after {reason:?}"
        );
        reason
    }
}

// A worker on its own

struct Bare {
    child: Child,
    started: Instant,
}

impl Bare {
    fn start(workload: &str, seconds: u64) -> Bare {
        let child = worker(workload, seconds)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Bare {
            child,
            started: Instant::now(),
        }
    }

    fn send(&mut self, message: &ToWorker) -> bool {
        let line = serde_json::to_string(message).unwrap();
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").is_ok()
    }

    /// Waits for it to end by itself, and returns all it said and how long it ran.
    fn finish(mut self) -> (Vec<FromWorker>, Duration, bool) {
        let output = BufReader::new(self.child.stdout.take().unwrap());
        let said = output
            .lines()
            .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
            .collect();
        let success = self.child.wait().unwrap().success();
        (said, self.started.elapsed(), success)
    }
}

fn worked(said: &[FromWorker]) -> bool {
    said.iter()
        .any(|m| matches!(m, FromWorker::Progress { .. }))
}

#[test]
fn nothing_starts_before_the_first_heartbeat() {
    let (said, ran, _) = Bare::start("dummy", 60).finish();
    assert_eq!(said, [FromWorker::Ready, FromWorker::HeartbeatLost]);
    assert!(ran < DEADLINE, "{ran:?}");
}

#[test]
fn one_heartbeat_is_not_enough_to_keep_going() {
    let mut worker = Bare::start("dummy", 60);
    worker.send(&ToWorker::Heartbeat);
    let (said, ran, _) = worker.finish();
    assert!(worked(&said));
    assert_eq!(said.last(), Some(&FromWorker::HeartbeatLost));
    assert!(ran > seconds(1.5) && ran < DEADLINE, "{ran:?}");
}

#[test]
fn a_closed_pipe_ends_the_worker_at_once() {
    let mut worker = Bare::start("dummy", 60);
    worker.send(&ToWorker::Heartbeat);
    std::thread::sleep(seconds(0.3));
    drop(worker.child.stdin.take());
    let (said, ran, _) = worker.finish();
    assert!(worked(&said));
    assert!(ran < seconds(1.2), "{ran:?}");
}

#[test]
fn the_worker_keeps_its_own_time() {
    let mut worker = Bare::start("dummy", 1);
    while worker.started.elapsed() < seconds(5.0) && worker.send(&ToWorker::Heartbeat) {
        std::thread::sleep(seconds(0.1));
    }
    let (said, ran, success) = worker.finish();
    assert_eq!(said.last(), Some(&FromWorker::Done));
    assert!(success);
    assert!(ran >= seconds(1.0) && ran < seconds(2.0), "{ran:?}");
}

#[test]
fn a_test_can_never_be_longer_than_an_hour() {
    for bad in [0, 3601, u64::MAX] {
        let mut worker = Bare::start("dummy", bad);
        worker.send(&ToWorker::Heartbeat);
        let (said, ran, success) = worker.finish();
        assert!(
            said.is_empty() && !success && ran < seconds(1.0),
            "{bad}: {said:?} {ran:?}"
        );
    }
}

#[test]
fn nonsense_on_the_pipe_is_not_a_heartbeat() {
    let mut worker = Bare::start("dummy", 60);
    for _ in 0..10 {
        let _ = writeln!(worker.child.stdin.as_mut().unwrap(), "\"Heartbeats\" {{");
    }
    let (said, ran, _) = worker.finish();
    assert!(!worked(&said), "{said:?}");
    assert!(ran < DEADLINE, "{ran:?}");
}

// The app and the worker together

#[test]
fn a_normal_test_finishes() {
    let test = start(Behaviour::Safe, worker("dummy", 2), 2.0);
    test.working();
    assert_eq!(test.ended(seconds(4.0)), StopReason::Finished);
    let status = test.supervisor.status();
    assert!(
        status.samples.len() >= 6,
        "four samples a second: {}",
        status.samples.len()
    );
    assert!(status.samples.windows(2).all(|w| w[0].at < w[1].at));
}

#[test]
fn the_stop_button_works() {
    let test = start(Behaviour::Safe, worker("dummy", 60), 60.0);
    test.working();
    test.supervisor.stop();
    assert_eq!(test.ended(seconds(1.0)), StopReason::UserStopped);
}

#[test]
fn overheating_ends_the_load() {
    let test = start(Behaviour::Overheats, worker("dummy", 60), 60.0);
    let reason = test.ended(DEADLINE);
    let expected = StopReason::LimitReached {
        sensor: "Package temperature".into(),
        value: 97.0,
        limit: 95.0,
        user_lowered: false,
    };
    assert_eq!(reason, expected);
}

#[test]
fn a_lost_sensor_ends_the_load() {
    let test = start(Behaviour::Vanishes, worker("dummy", 60), 60.0);
    // One second until it vanishes, then the usual two seconds of patience.
    assert_eq!(test.ended(seconds(1.0) + DEADLINE), StopReason::SensorLost);
}

#[test]
fn a_frozen_sensor_ends_the_load() {
    let test = start(Behaviour::Freezes, worker("dummy", 60), 60.0);
    test.working();
    assert_eq!(test.ended(seconds(1.0) + DEADLINE), StopReason::SensorLost);
}

#[test]
fn the_stop_button_works_while_a_sensor_is_frozen() {
    let test = start(Behaviour::Freezes, worker("dummy", 60), 60.0);
    std::thread::sleep(seconds(1.3));
    assert!(alive(test.pid));
    test.supervisor.stop();
    assert_eq!(test.ended(seconds(0.7)), StopReason::UserStopped);
}

#[test]
fn a_hung_workload_cannot_keep_the_worker_alive() {
    let test = start(Behaviour::Safe, worker("dummy-hang", 60), 60.0);
    test.working();
    test.supervisor.stop();
    assert_eq!(test.ended(seconds(1.2)), StopReason::UserStopped);
}

#[test]
fn a_worker_that_ignores_everything_is_killed() {
    let mut deaf = Command::new("sh");
    deaf.args([
        "-c",
        "trap '' TERM INT HUP; echo '\"Ready\"'; exec sleep 60",
    ]);
    let test = start(Behaviour::Safe, deaf, 60.0);
    std::thread::sleep(seconds(0.5));
    assert!(alive(test.pid));
    test.supervisor.stop();
    assert_eq!(test.ended(seconds(1.6)), StopReason::UserStopped);
}

#[test]
fn a_worker_that_outstays_its_time_is_killed() {
    let mut deaf = Command::new("sh");
    deaf.args(["-c", "echo '\"Ready\"'; exec sleep 60"]);
    let test = start(Behaviour::Safe, deaf, 1.0);
    assert_eq!(test.ended(seconds(5.0)), StopReason::WorkerCrashed);
}

#[test]
fn a_killed_worker_is_noticed() {
    let test = start(Behaviour::Safe, worker("dummy", 60), 60.0);
    test.working();
    signal(test.pid, "-KILL");
    assert_eq!(test.ended(seconds(1.0)), StopReason::WorkerCrashed);
}

#[test]
fn a_crashing_workload_is_noticed() {
    let test = start(Behaviour::Safe, worker("dummy-crash", 60), 60.0);
    assert_eq!(test.ended(seconds(2.0)), StopReason::WorkerCrashed);
}

#[test]
fn a_wrong_result_ends_the_test() {
    let test = start(Behaviour::Safe, worker("dummy-wrong", 60), 60.0);
    assert_eq!(test.ended(seconds(2.0)), StopReason::CalculationError);
    assert!(test.supervisor.status().detail.unwrap().contains("made-up"));
}

#[test]
fn only_one_test_runs_at_a_time() {
    let test = start(Behaviour::Safe, worker("dummy", 60), 60.0);
    let second = || {
        let provider = Box::new(FakeCpu::new(Behaviour::Safe));
        Supervisor::start(
            request(test.folder.path(), 60.0),
            provider,
            worker("dummy", 60),
        )
    };
    assert_eq!(second().err(), Some(vec![Refusal::AlreadyRunning]));
    test.supervisor.stop();
    test.ended(seconds(1.0));
    assert!(second().is_ok(), "the lock is released afterwards");
}

#[test]
fn a_worker_that_cannot_start_is_a_refusal() {
    let folder = tempfile::tempdir().unwrap();
    let provider = Box::new(FakeCpu::new(Behaviour::Safe));
    let missing = Command::new("/nonexistent/worker");
    let result = Supervisor::start(request(folder.path(), 60.0), provider, missing);
    assert!(matches!(
        result.err().as_deref(),
        Some([Refusal::CannotStart(_)])
    ));
}

#[test]
fn closing_the_test_ends_the_load() {
    let test = start(Behaviour::Safe, worker("dummy", 60), 60.0);
    test.working();
    let pid = test.pid;
    drop(test);
    assert!(!alive(pid));
}

/// Starts a whole app that runs a test, and returns it with its worker's id.
fn app_with_test() -> (Child, u32) {
    let mut app = Command::new(APP)
        .arg("--drill")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(app.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    let pid = line.trim().parse().unwrap();
    std::thread::sleep(seconds(0.5));
    assert!(alive(pid));
    (app, pid)
}

#[test]
fn killing_the_app_ends_the_load() {
    let (mut app, worker) = app_with_test();
    signal(app.id(), "-KILL");
    assert!(gone_within(worker, DEADLINE));
    app.wait().unwrap();
}

#[test]
fn freezing_the_app_ends_the_load() {
    let (mut app, worker) = app_with_test();
    signal(app.id(), "-STOP");
    let gone = gone_within(worker, DEADLINE);
    signal(app.id(), "-KILL");
    app.wait().unwrap();
    assert!(gone);
}
