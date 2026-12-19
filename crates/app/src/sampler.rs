//! Reads the sensors on a thread of its own, so a slow window never delays a
//! reading.

use ds_core::reading::{Provider, Sample, SensorInfo};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How many samples are kept for the graphs.
pub const HISTORY: usize = 300;

pub struct Sampler {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    /// Signalled when the refresh changes or the sampler should stop.
    changed: Condvar,
}

struct State {
    sensors: Arc<[SensorInfo]>,
    history: VecDeque<Arc<Sample>>,
    refresh: Duration,
    stop: bool,
}

impl Shared {
    /// The lock is only ever held for short copies, never while reading sensors
    /// or drawing.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until the next reading is due. Returns false when it should stop.
    fn wait_for_turn(&self, last: Instant) -> bool {
        let mut state = self.lock();
        loop {
            if state.stop {
                return false;
            }
            let Some(left) = state
                .refresh
                .checked_sub(last.elapsed())
                .filter(|d| !d.is_zero())
            else {
                return true;
            };
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Sampler {
    /// Starts reading. `on_sample` runs after every new sample.
    pub fn spawn(
        mut provider: Box<dyn Provider>,
        refresh: Duration,
        on_sample: impl Fn() + Send + 'static,
    ) -> Sampler {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                sensors: Arc::new([]),
                history: VecDeque::with_capacity(HISTORY),
                refresh,
                stop: false,
            }),
            changed: Condvar::new(),
        });

        let worker = shared.clone();
        thread::spawn(move || {
            let sensors = provider.discover();
            worker.lock().sensors = sensors.into();
            let start = Instant::now();
            loop {
                let now = Instant::now();
                let sample = Sample {
                    at: now - start,
                    readings: provider.sample(),
                };
                {
                    let mut state = worker.lock();
                    if state.history.len() == HISTORY {
                        state.history.pop_front();
                    }
                    state.history.push_back(Arc::new(sample));
                }
                on_sample();
                if !worker.wait_for_turn(now) {
                    return;
                }
            }
        });
        Sampler { shared }
    }

    /// The sensors found, empty until the first look is finished.
    pub fn sensors(&self) -> Arc<[SensorInfo]> {
        self.shared.lock().sensors.clone()
    }

    /// Recent samples, oldest first.
    pub fn history(&self) -> Vec<Arc<Sample>> {
        self.shared.lock().history.iter().cloned().collect()
    }

    pub fn latest(&self) -> Option<Arc<Sample>> {
        self.shared.lock().history.back().cloned()
    }

    /// Takes effect immediately.
    pub fn set_refresh(&self, refresh: Duration) {
        self.shared.lock().refresh = refresh;
        self.shared.changed.notify_all();
    }
}

impl Drop for Sampler {
    /// Does not wait for the thread: a sensor may be slow to answer.
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ds_core::reading::{Component, Reading, SensorId};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    /// Counts how often it is read.
    struct Counter(Arc<AtomicUsize>);

    impl Provider for Counter {
        fn discover(&mut self) -> Vec<SensorInfo> {
            vec![SensorInfo::new(
                Component::Cpu,
                "cpu",
                "CPU",
                "count".into(),
            )]
        }

        fn sample(&mut self) -> Vec<(SensorId, Reading)> {
            let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
            vec![(SensorId("count".into()), Reading::Value(n as f64))]
        }
    }

    fn start(refresh: Duration) -> (Sampler, Arc<AtomicUsize>) {
        let reads = Arc::new(AtomicUsize::new(0));
        let sampler = Sampler::spawn(Box::new(Counter(reads.clone())), refresh, || {});
        (sampler, reads)
    }

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    const FAST: Duration = Duration::from_millis(1);
    const SLOW: Duration = Duration::from_secs(3600);

    #[test]
    fn keeps_reading_when_nobody_is_looking() {
        let (sampler, reads) = start(FAST);
        wait_until("20 reads", || reads.load(Ordering::SeqCst) >= 20);
        assert_eq!(sampler.sensors().len(), 1);
        let history = sampler.history();
        assert!(
            history.windows(2).all(|w| w[0].at < w[1].at),
            "oldest first"
        );
    }

    #[test]
    fn history_never_grows_past_its_limit() {
        let (sampler, reads) = start(Duration::ZERO);
        wait_until("the history overflows", || {
            reads.load(Ordering::SeqCst) > HISTORY * 2
        });
        let history = sampler.history();
        assert_eq!(history.len(), HISTORY);
        let newest = history[HISTORY - 1].readings[0].1.value().unwrap();
        assert!(newest >= (HISTORY * 2) as f64, "keeps the newest samples");
    }

    #[test]
    fn the_first_reading_does_not_wait_for_a_long_refresh() {
        let (sampler, _) = start(SLOW);
        wait_until("a first sample", || sampler.history().len() == 1);
    }

    #[test]
    fn a_new_refresh_takes_effect_immediately() {
        let (sampler, reads) = start(SLOW);
        wait_until("a first sample", || sampler.history().len() == 1);
        sampler.set_refresh(FAST);
        wait_until("more reads", || reads.load(Ordering::SeqCst) >= 5);
    }

    #[test]
    fn dropping_it_stops_the_reading() {
        let (sampler, reads) = start(SLOW);
        wait_until("a first sample", || sampler.history().len() == 1);
        drop(sampler);
        // The thread owns the other handle and lets go of it when it ends.
        wait_until("the thread ends", || Arc::strong_count(&reads) == 1);
    }

    #[test]
    fn announces_every_sample() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let reads = Arc::new(AtomicUsize::new(0));
        let sampler = Sampler::spawn(Box::new(Counter(reads)), FAST, move || {
            seen.fetch_add(1, Ordering::SeqCst);
        });
        wait_until("3 announcements", || calls.load(Ordering::SeqCst) >= 3);
        assert!(sampler.history().len() >= 3);
    }
}
