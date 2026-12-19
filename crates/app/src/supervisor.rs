//! Runs a stress test: starts the worker, watches the temperatures and stops
//! the worker when anything is wrong.
//!
//! The supervising thread never reads a sensor or writes to a pipe itself, so
//! nothing that hangs can stop it from ending the test.

use crate::results::{Saver, TestResult, baselines, lock};
use ds_core::baseline::Baseline;
use ds_core::reading::{Component, Provider, Reading, Sample, SensorId, SensorInfo};
use ds_core::run::{RunRecord, TestInfo};
use ds_core::safety::{Action, PATIENCE, PreflightInput, Refusal, StopReason, Watchdog, preflight};
use ds_stress::protocol::{FromWorker, ToWorker};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// Time between looks at the sensors.
pub const INTERVAL: Duration = Duration::from_millis(250);
/// How long the worker has to leave after being told to stop.
const FAREWELL: Duration = Duration::from_secs(1);
/// How far past its time a test may run before the worker counts as broken.
const OVERTIME: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub struct TestRequest {
    pub part: Component,
    /// The device to test, as in [`SensorInfo::device`].
    pub device: String,
    pub duration: Duration,
    pub user_limit: Option<f64>,
    pub on_battery: bool,
    /// Name of the workload, as the worker knows it.
    pub workload: String,
    pub test_version: u32,
    pub room_temperature: Option<f64>,
    /// Folder for reports, and for the lock that allows one test at a time.
    pub data: PathBuf,
}

/// What is known about a test so far.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub elapsed: Duration,
    pub blocks: u64,
    pub samples: Vec<Arc<Sample>>,
    /// Details of an error, if there was one.
    pub detail: Option<String>,
    pub calculation_errors: u32,
    pub device_lost: bool,
    /// Set once the worker is gone and the results are saved.
    pub ended: Option<StopReason>,
    /// Set together with `ended`.
    pub result: Option<TestResult>,
}

pub struct Supervisor {
    status: Arc<Mutex<Status>>,
    sensors: Vec<SensorInfo>,
    worker_pid: u32,
    events: Sender<Event>,
    /// Closes when the worker is gone.
    over: Receiver<()>,
}

enum Event {
    Readings(Duration, Vec<(SensorId, Reading)>),
    Worker(FromWorker),
    /// The worker closed its side, so it is gone or going.
    WorkerGone,
    UserStop,
}

impl Supervisor {
    /// Checks that it is safe to start, then starts `worker`.
    pub fn start(
        request: TestRequest,
        mut provider: Box<dyn Provider>,
        mut worker: Command,
    ) -> Result<Supervisor, Vec<Refusal>> {
        let cannot_save = |e: io::Error| vec![Refusal::CannotSave(e.to_string())];
        let lock = lock(&request.data).map_err(cannot_save)?;
        let sensors = provider.discover();
        let guards = preflight(&PreflightInput {
            part: request.part,
            device: &request.device,
            sensors: &sensors,
            readings: &provider.sample(),
            user_limit: request.user_limit,
            on_battery: request.on_battery,
            test_running: lock.is_none(),
        })?;

        let limits: Vec<_> = guards.iter().map(|g| (g.id.clone(), g.limit)).collect();
        let info = info(&request, &sensors);
        let saver = Saver::start(&request.data, &info, &sensors, &limits).map_err(cannot_save)?;

        let started = worker.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = match started {
            Ok(child) => child,
            Err(e) => {
                saver.discard();
                return Err(vec![Refusal::CannotStart(e.to_string())]);
            }
        };
        let worker_pid = child.id();

        let (events, inbox) = mpsc::channel();
        let start = Instant::now();
        // Both pipes were asked for above, so they are there.
        let orders = child.stdin.take().map(give_orders);
        if let Some(output) = child.stdout.take() {
            listen(output, events.clone());
        }
        sample(provider, start, events.clone());

        let status = Arc::new(Mutex::new(Status::default()));
        let (over_sender, over) = mpsc::channel();
        let supervision = Supervision {
            watchdog: Watchdog::new(guards, Duration::ZERO, SystemTime::now()),
            start,
            duration: request.duration,
            inbox,
            orders,
            child,
            status: status.clone(),
            saver,
            baselines: baselines(&request.data),
            info,
            sensors: sensors.clone(),
            limits,
            last_held: false,
            worker_gone: false,
        };
        thread::spawn(move || {
            let _over = over_sender;
            supervision.run(lock);
        });
        Ok(Supervisor {
            status,
            sensors,
            worker_pid,
            events,
            over,
        })
    }

    /// Asks for the test to end. Returns immediately.
    pub fn stop(&self) {
        let _ = self.events.send(Event::UserStop);
    }

    pub fn status(&self) -> Status {
        lock_status(&self.status).clone()
    }

    pub fn sensors(&self) -> &[SensorInfo] {
        &self.sensors
    }

    pub fn worker_pid(&self) -> u32 {
        self.worker_pid
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
        // Returns as soon as the worker is gone.
        let _ = self.over.recv_timeout(FAREWELL * 3);
    }
}

struct Supervision {
    watchdog: Watchdog,
    start: Instant,
    duration: Duration,
    inbox: Receiver<Event>,
    orders: Option<Sender<ToWorker>>,
    child: Child,
    status: Arc<Mutex<Status>>,
    saver: Saver,
    /// Folder of the saved baselines.
    baselines: PathBuf,
    info: TestInfo,
    sensors: Vec<SensorInfo>,
    limits: Vec<(SensorId, f64)>,
    /// Whether the latest look at the sensors was not good enough.
    last_held: bool,
    /// Whether the worker's side of the pipe has closed.
    worker_gone: bool,
}

impl Supervision {
    fn run(mut self, lock: Option<File>) {
        let reason = self.watch();
        self.end_worker();
        self.hear_last_words();

        let status = lock_status(&self.status).clone();
        let record = RunRecord {
            info: self.info,
            sensors: self.sensors,
            limits: self.limits,
            samples: status.samples,
            elapsed: status.elapsed,
            blocks: status.blocks,
            calculation_errors: status.calculation_errors,
            device_lost: status.device_lost,
            reason: reason.clone(),
            detail: status.detail,
        };
        let baseline = Baseline::load(&self.baselines, &record.info);
        let result = self.saver.finish(&record, baseline.as_ref());
        // Free the way for the next test before saying that this one is over.
        drop(lock);
        let mut status = lock_status(&self.status);
        status.ended = Some(reason);
        status.result = Some(result);
    }

    /// The worker may have found an error while it was being stopped.
    fn hear_last_words(&mut self) {
        // One deadline for all of it: sensor readings keep arriving here too.
        let deadline = Instant::now() + INTERVAL;
        while !self.worker_gone {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.inbox.recv_timeout(left) {
                Ok(Event::Worker(
                    message @ (FromWorker::CalcError { .. }
                    | FromWorker::DeviceLost
                    | FromWorker::Unresponsive
                    | FromWorker::Progress { .. }),
                )) => {
                    self.hear(message);
                }
                Ok(Event::WorkerGone) | Err(_) => return,
                Ok(_) if left.is_zero() => return,
                Ok(_) => {}
            }
        }
    }

    fn watch(&mut self) -> StopReason {
        // If the sensors stay silent for this long, look without readings. That
        // withholds the heartbeat and lets the watchdog run out of patience.
        let silence = INTERVAL * 2;
        let mut quiet_until = Instant::now() + silence;
        loop {
            let elapsed = self.start.elapsed();
            lock_status(&self.status).elapsed = elapsed.min(self.duration);
            if elapsed > self.duration + OVERTIME {
                self.detail("The test did not stop when its time was up.");
                return StopReason::WorkerCrashed;
            }
            let wait = quiet_until.saturating_duration_since(Instant::now());
            let outcome = match self.inbox.recv_timeout(wait) {
                Ok(Event::Readings(at, readings)) => {
                    quiet_until = Instant::now() + silence;
                    // Readings that waited too long say nothing about now.
                    let fresh = self.start.elapsed().saturating_sub(at) < PATIENCE / 2;
                    let outcome = self.look(if fresh { &readings } else { &[] });
                    let sample = Arc::new(Sample { at, readings });
                    self.saver.add(sample.clone());
                    lock_status(&self.status).samples.push(sample);
                    outcome
                }
                Err(RecvTimeoutError::Timeout) => {
                    quiet_until = Instant::now() + silence;
                    self.look(&[])
                }
                Ok(Event::Worker(message)) => self.hear(message),
                Ok(Event::WorkerGone) => {
                    self.worker_gone = true;
                    Some(StopReason::WorkerCrashed)
                }
                Ok(Event::UserStop) | Err(RecvTimeoutError::Disconnected) => {
                    Some(StopReason::UserStopped)
                }
            };
            if let Some(reason) = outcome {
                return reason;
            }
        }
    }

    fn look(&mut self, readings: &[(SensorId, Reading)]) -> Option<StopReason> {
        let action = self
            .watchdog
            .observe(self.start.elapsed(), SystemTime::now(), readings);
        self.last_held = action == Action::Hold;
        match action {
            Action::Heartbeat => self.order(ToWorker::Heartbeat),
            Action::Hold => {}
            Action::Stop(reason) => return Some(reason),
        }
        None
    }

    fn hear(&mut self, message: FromWorker) -> Option<StopReason> {
        Some(match message {
            FromWorker::Ready => return None,
            FromWorker::Progress { blocks } => {
                lock_status(&self.status).blocks = blocks;
                return None;
            }
            FromWorker::CalcError { detail } => {
                lock_status(&self.status).calculation_errors += 1;
                self.detail(&detail);
                StopReason::CalculationError
            }
            FromWorker::DeviceLost => {
                lock_status(&self.status).device_lost = true;
                StopReason::DeviceLost
            }
            FromWorker::Unresponsive => {
                self.detail("The work did not stop when it should have, so it may have hung.");
                StopReason::WorkerCrashed
            }
            FromWorker::Checked => return None,
            FromWorker::Failed { detail } => {
                self.detail(&detail);
                StopReason::WorkerCrashed
            }
            // Heartbeats stop for a reason: usually a sensor that went missing.
            FromWorker::HeartbeatLost if self.last_held => StopReason::SensorLost,
            FromWorker::HeartbeatLost => StopReason::Interrupted,
            FromWorker::Done if self.start.elapsed() + INTERVAL * 2 >= self.duration => {
                StopReason::Finished
            }
            FromWorker::Done => {
                self.detail("The test stopped early without saying why.");
                StopReason::WorkerCrashed
            }
        })
    }

    fn order(&self, message: ToWorker) {
        if let Some(orders) = &self.orders {
            let _ = orders.send(message);
        }
    }

    fn detail(&self, text: &str) {
        lock_status(&self.status).detail = Some(text.into());
    }

    /// Ends the worker, by force if needed. Returns when it is gone.
    fn end_worker(&mut self) {
        self.order(ToWorker::Stop);
        // Also closes the pipe, which is a second way of saying stop.
        self.orders = None;
        if self.gone_within(FAREWELL) {
            return;
        }
        let _ = self.child.kill();
        // A driver that hangs inside the kernel can delay even this.
        if !self.gone_within(FAREWELL) {
            self.detail("The test process could not be ended. Restart the PC to be safe.");
        }
    }

    fn gone_within(&mut self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        true
    }
}

fn lock_status(status: &Mutex<Status>) -> MutexGuard<'_, Status> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

fn give_orders(mut input: ChildStdin) -> Sender<ToWorker> {
    let (sender, orders) = mpsc::channel::<ToWorker>();
    thread::spawn(move || {
        for order in orders {
            let Ok(line) = serde_json::to_string(&order) else {
                continue;
            };
            if writeln!(input, "{line}").is_err() {
                return;
            }
        }
    });
    sender
}

fn listen(output: ChildStdout, events: Sender<Event>) {
    thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if let Ok(message) = serde_json::from_str(&line)
                && events.send(Event::Worker(message)).is_err()
            {
                return;
            }
        }
        let _ = events.send(Event::WorkerGone);
    });
}

/// Reads the sensors until the test is over.
fn sample(mut provider: Box<dyn Provider>, start: Instant, events: Sender<Event>) {
    thread::spawn(move || {
        let mut next = Instant::now();
        loop {
            let readings = provider.sample();
            if events
                .send(Event::Readings(start.elapsed(), readings))
                .is_err()
            {
                return;
            }
            next = (next + INTERVAL).max(Instant::now());
            thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    });
}

fn info(request: &TestRequest, sensors: &[SensorInfo]) -> TestInfo {
    let device = sensors.iter().find(|s| s.device == request.device);
    TestInfo {
        part: request.part,
        device: request.device.clone(),
        device_name: device.map(|s| s.device_name.clone()).unwrap_or_default(),
        workload: request.workload.clone(),
        test_version: request.test_version,
        seconds: request.duration.as_secs(),
        started: jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        room_temperature: request.room_temperature,
        user_limit: request.user_limit,
        system: ds_platform::system(),
        app_version: env!("CARGO_PKG_VERSION").into(),
    }
}

/// The command that runs this same program as a worker.
pub fn worker_command(workload: &str, device: &str, duration: Duration) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    let seconds = duration.as_secs().to_string();
    command.args([
        "--worker",
        workload,
        "--device",
        device,
        "--seconds",
        &seconds,
    ]);
    Ok(command)
}
