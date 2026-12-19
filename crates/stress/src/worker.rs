//! The worker process. It creates the load, so it trusts nobody: it only works
//! while heartbeats keep arriving, and ends itself in every other case.

use crate::gpu::GpuWorkload;
use crate::protocol::{FromWorker, ToWorker};
use ds_core::safety::PATIENCE;
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// No test is ever longer than this, whatever is asked for.
pub const LONGEST: Duration = Duration::from_secs(60 * 60);
/// How long the workload gets to finish its current block and tidy up.
const GRACE: Duration = Duration::from_millis(400);

/// Something that creates load.
pub trait Workload: Send {
    /// Works until `stop` is set, reporting progress and errors. Must end with
    /// [`FromWorker::Checked`] if all results were checked and right.
    fn run(&mut self, stop: &AtomicBool, events: &Sender<FromWorker>);
}

/// The device to use, for workloads that have a choice.
#[derive(Debug, Clone, Copy, Default)]
pub struct Device<'a> {
    /// For graphics cards, the PCI address.
    pub id: &'a str,
    /// Free memory in bytes, if known.
    pub free_memory: Option<u64>,
}

fn find(name: &str, device: &Device) -> Option<Box<dyn Workload>> {
    #[cfg(debug_assertions)]
    if let Some(dummy) = crate::dummy::find(name) {
        return Some(dummy);
    }
    match name {
        "cpu" => Some(Box::new(crate::cpu::CpuWorkload::new())),
        "gpu" => Some(Box::new(GpuWorkload::new(device.id, device.free_memory))),
        _ => None,
    }
}

/// Runs a workload by name for this many seconds, guided by stdin.
pub fn main(workload: &str, device: &Device, seconds: u64) -> ExitCode {
    let duration = Duration::from_secs(seconds);
    if duration.is_zero() || duration > LONGEST {
        eprintln!("a test lasts between 1 and {} seconds", LONGEST.as_secs());
        return ExitCode::from(2);
    }
    let Some(workload) = find(workload, device) else {
        eprintln!("unknown workload {workload:?}");
        return ExitCode::from(2);
    };
    control(workload, duration)
}

enum Event {
    Heard(ToWorker),
    /// The app closed the pipe or is gone.
    Closed,
    Reported(FromWorker),
    /// The workload returned or panicked.
    WorkloadEnded,
}

/// The control loop. It never waits for the workload, the pipes or a driver, so
/// none of them can keep the load going.
fn control(workload: Box<dyn Workload>, duration: Duration) -> ! {
    let (events, inbox) = mpsc::channel();
    listen(events.clone());
    let (say, spoken) = speak();
    let _ = say.send(FromWorker::Ready);

    let stop = Arc::new(AtomicBool::new(false));
    let mut waiting = Some(workload);
    let mut running = false;
    let mut started = false;
    let mut patience_ends = Instant::now() + PATIENCE;
    let mut time_is_up = None;

    let last_words = loop {
        // Looked at before every message, so a flood of messages cannot hide it.
        let now = Instant::now();
        if time_is_up.is_some_and(|end| now >= end) {
            break Some(FromWorker::Done);
        }
        if now >= patience_ends {
            break Some(FromWorker::HeartbeatLost);
        }
        let next = time_is_up.map_or(patience_ends, |end: Instant| end.min(patience_ends));
        match inbox.recv_timeout(next - now) {
            Ok(Event::Heard(ToWorker::Heartbeat)) => {
                patience_ends = Instant::now() + PATIENCE;
                if let Some(workload) = waiting.take() {
                    time_is_up = Some(Instant::now() + duration);
                    work(workload, stop.clone(), events.clone());
                    running = true;
                    started = true;
                }
            }
            Ok(Event::Heard(ToWorker::Stop)) => break Some(FromWorker::Done),
            Ok(Event::Reported(progress @ FromWorker::Progress { .. })) => {
                let _ = say.send(progress);
            }
            Ok(Event::Reported(problem)) => break Some(problem),
            Ok(Event::WorkloadEnded) => {
                running = false;
                break None;
            }
            Ok(Event::Closed) | Err(RecvTimeoutError::Disconnected) => break None,
            Err(RecvTimeoutError::Timeout) => {}
        }
    };

    stop.store(true, Ordering::SeqCst);
    let grace_ends = Instant::now() + GRACE;
    let mut checked = false;
    while running && !checked {
        let left = grace_ends.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match inbox.recv_timeout(left) {
            Ok(Event::Reported(FromWorker::Checked)) => checked = true,
            // A problem found while stopping still counts.
            Ok(Event::Reported(message)) => {
                let _ = say.send(message);
            }
            Ok(Event::WorkloadEnded) => running = false,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    // "Done" promises that everything was checked, so never say it on a guess.
    let last_words = match last_words {
        Some(FromWorker::Done) if !checked && started => Some(FromWorker::Unresponsive),
        other => other,
    };

    let code = match last_words {
        Some(FromWorker::Done) => 0,
        _ => 1,
    };
    if let Some(words) = last_words {
        let _ = say.send(words);
    }
    drop(say);
    // The app may have stopped reading, so do not wait for it for long.
    let _ = spoken.recv_timeout(GRACE);
    end_process(code)
}

/// Ends the process without running exit handlers. Those belong to libraries
/// such as graphics drivers, and may wait for a thread that hangs.
fn end_process(code: i32) -> ! {
    #[cfg(unix)]
    // SAFETY: `_exit` takes any value, touches no memory and never returns.
    unsafe {
        libc::_exit(code)
    }
    #[cfg(not(unix))]
    std::process::exit(code)
}

/// Reads messages from stdin on a thread of its own.
fn listen(events: Sender<Event>) {
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            // Anything that is not a proper message is ignored, which can only
            // make the worker stop sooner.
            if let Ok(message) = serde_json::from_str(&line)
                && events.send(Event::Heard(message)).is_err()
            {
                return;
            }
        }
        let _ = events.send(Event::Closed);
    });
}

/// Writes messages to stdout on a thread of its own. The receiver hears when
/// everything has been written.
fn speak() -> (Sender<FromWorker>, Receiver<()>) {
    let (say, messages) = mpsc::channel::<FromWorker>();
    let (done, spoken) = mpsc::channel::<()>();
    thread::spawn(move || {
        let _done = done;
        for message in messages {
            let Ok(line) = serde_json::to_string(&message) else {
                continue;
            };
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                return;
            }
        }
    });
    (say, spoken)
}

fn work(mut workload: Box<dyn Workload>, stop: Arc<AtomicBool>, events: Sender<Event>) {
    let (report, reports) = mpsc::channel();
    // Ends by itself when the workload lets go of `report`, even by panicking.
    thread::spawn(move || {
        for message in reports {
            let _ = events.send(Event::Reported(message));
        }
        let _ = events.send(Event::WorkloadEnded);
    });
    thread::spawn(move || workload.run(&stop, &report));
}
