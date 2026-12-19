//! Saves what happens during a test, and its report afterwards.

use ds_core::baseline::{Baseline, compare};
use ds_core::reading::{Sample, SensorId, SensorInfo};
use ds_core::recorder::{Recorder, clear_marker, recover};
use ds_core::report::write_report;
use ds_core::run::{RunRecord, TestInfo};
use ds_core::verdict::{Verdict, judge};
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

/// How long to wait for a slow disk before giving up on it.
const SLOW_DISK: Duration = Duration::from_secs(5);

/// How a test turned out.
#[derive(Debug, Clone)]
pub struct TestResult {
    pub verdict: Verdict,
    /// Where the report is.
    pub folder: PathBuf,
    /// Why some of it could not be saved, if so.
    pub save_error: Option<String>,
    /// How it compares with the saved baseline, if it can be compared.
    pub comparison: Option<String>,
    /// This run as a baseline, if it passed.
    pub candidate: Option<Baseline>,
}

/// Folder of the saved baselines.
pub fn baselines(data: &Path) -> PathBuf {
    data.join("baselines")
}

fn reports(data: &Path) -> PathBuf {
    data.join("reports")
}

/// Takes the lock that allows one test at a time. Returns `None` if another test
/// holds it. The system releases it even if the app crashes.
pub fn lock(data: &Path) -> io::Result<Option<File>> {
    fs::create_dir_all(data)?;
    let file = File::create(data.join("test.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Saves samples on a thread of its own, so a slow disk never delays a heartbeat.
pub struct Saver {
    samples: Sender<Arc<Sample>>,
    finished: Receiver<io::Result<()>>,
    folder: PathBuf,
}

impl Saver {
    pub fn start(
        data: &Path,
        info: &TestInfo,
        sensors: &[SensorInfo],
        limits: &[(SensorId, f64)],
    ) -> io::Result<Saver> {
        let (folder, mut recorder) = new_folder(data, info, sensors, limits)?;
        let (samples, inbox) = mpsc::channel::<Arc<Sample>>();
        let (done, finished) = mpsc::channel();
        thread::spawn(move || {
            let saved = inbox.iter().try_for_each(|sample| recorder.add(&sample));
            let _ = done.send(saved.and_then(|()| recorder.finish()));
        });
        Ok(Saver {
            samples,
            finished,
            folder,
        })
    }

    pub fn add(&self, sample: Arc<Sample>) {
        let _ = self.samples.send(sample);
    }

    /// Writes the report. A problem with the disk never hides the verdict.
    pub fn finish(self, run: &RunRecord, baseline: Option<&Baseline>) -> TestResult {
        drop(self.samples);
        let samples = self
            .finished
            .recv_timeout(SLOW_DISK)
            .unwrap_or_else(|_| Err(io::Error::new(ErrorKind::TimedOut, "the disk is too slow")));
        conclude(run, baseline, self.folder, samples)
    }

    /// Removes the folder again, for a test that never began.
    pub fn discard(self) {
        drop(self.samples);
        let _ = self.finished.recv_timeout(SLOW_DISK);
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Creates a folder named after the time and part, with a number if that exists.
fn new_folder(
    data: &Path,
    info: &TestInfo,
    sensors: &[SensorInfo],
    limits: &[(SensorId, f64)],
) -> io::Result<(PathBuf, Recorder)> {
    let name = format!("{} {}", info.started.replace(':', "-"), info.workload);
    let mut folder = reports(data).join(&name);
    for n in 2.. {
        if !folder.exists() {
            break;
        }
        folder = reports(data).join(format!("{name} {n}"));
    }
    let recorder = Recorder::create(&folder, info, sensors, limits)?;
    Ok((folder, recorder))
}

fn conclude(
    run: &RunRecord,
    baseline: Option<&Baseline>,
    folder: PathBuf,
    samples: io::Result<()>,
) -> TestResult {
    let verdict = judge(run, baseline);
    let saved = samples.and(write_report(run, &verdict, baseline, &folder));
    // The test is over even if its report could not be written.
    let saved = saved.and(clear_marker(&folder));
    TestResult {
        comparison: baseline
            .and_then(|b| compare(run, b).ok())
            .map(|c| c.describe()),
        candidate: Baseline::from_run(run, &verdict).ok(),
        verdict,
        folder,
        save_error: saved.err().map(|e| e.to_string()),
    }
}

/// Writes the report of a test that was cut off by a crash, if there is one.
pub fn recover_interrupted(data: &Path) -> Option<TestResult> {
    // While the lock is taken, the test is not cut off but still running.
    let _lock = lock(data).ok()??;
    let (folder, run) = recover(&reports(data))?;
    Some(conclude(&run, None, folder, Ok(())))
}
