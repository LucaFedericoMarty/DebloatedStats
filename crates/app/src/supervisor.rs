//! Runs a stress test: starts the worker, watches the temperatures and stops
//! the worker when anything is wrong.
//!
//! The supervising thread never reads a sensor or writes to a pipe itself, so
//! nothing that hangs can stop it from ending the test.

use ds_core::reading::{Component, Provider, Reading, Sample, SensorId, SensorInfo};
use ds_core::safety::{Action, PATIENCE, PreflightInput, Refusal, StopReason, Watchdog, preflight};
use ds_stress::protocol::{FromWorker, ToWorker};
use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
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
    /// Held while a test runs, so there is only ever one.
    pub lock_file: PathBuf,
}

/// What is known about a test so far.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub elapsed: Duration,
    pub blocks: u64,
    pub samples: Vec<Arc<Sample>>,
    /// Details of an error, if there was one.
    pub detail: Option<String>,
    /// Set once the worker is gone.
    pub ended: Option<StopReason>,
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
        let lock =
            lock(&request.lock_file).map_err(|e| vec![Refusal::CannotSave(e.to_string())])?;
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

        let cannot_start = |e: io::Error| vec![Refusal::CannotStart(e.to_string())];
        let mut child = worker
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(cannot_start)?;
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
            last_held: false,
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
    /// Whether the latest look at the sensors was not good enough.
    last_held: bool,
}

impl Supervision {
    fn run(mut self, lock: Option<File>) {
        let reason = self.watch();
        self.end_worker();
        // Free the way for the next test before saying that this one is over.
        drop(lock);
        lock_status(&self.status).ended = Some(reason);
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
                    lock_status(&self.status).samples.push(sample);
                    outcome
                }
                Err(RecvTimeoutError::Timeout) => {
                    quiet_until = Instant::now() + silence;
                    self.look(&[])
                }
                Ok(Event::Worker(message)) => self.hear(message),
                Ok(Event::WorkerGone) => Some(StopReason::WorkerCrashed),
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
                self.detail(&detail);
                StopReason::CalculationError
            }
            FromWorker::DeviceLost => StopReason::DeviceLost,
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

/// Returns `None` if another test holds the lock. The system releases it even if
/// the app crashes.
fn lock(path: &Path) -> io::Result<Option<File>> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let file = File::create(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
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

/// The command that runs this same program as a worker.
pub fn worker_command(workload: &str, duration: Duration) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    let seconds = duration.as_secs().to_string();
    command.args(["--worker", workload, "--seconds", &seconds]);
    Ok(command)
}
