//! Made-up sensors that misbehave on purpose, to test the safety system without
//! heating anything.

use ds_core::reading::{Component, Kind, Provider, Reading, SensorId, SensorInfo};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behaviour {
    /// Warms up to a safe temperature.
    Safe,
    /// Passes every limit after a second.
    Overheats,
    /// Cannot be read after a second.
    Vanishes,
    /// Reading it never returns after a second.
    Freezes,
}

pub struct FakeCpu {
    behaviour: Behaviour,
    start: Instant,
}

impl FakeCpu {
    pub fn new(behaviour: Behaviour) -> FakeCpu {
        FakeCpu {
            behaviour,
            start: Instant::now(),
        }
    }
}

impl Provider for FakeCpu {
    fn discover(&mut self) -> Vec<SensorInfo> {
        vec![
            SensorInfo::new(Component::Cpu, "cpu", "Made-up CPU", "fake/temp".into())
                .measures(Kind::Temperature, "Package temperature")
                .primary(true)
                .critical(Some(100.0)),
        ]
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        let seconds = self.start.elapsed().as_secs_f64();
        let triggered = seconds >= 1.0;
        let reading = match self.behaviour {
            Behaviour::Freezes if triggered => loop {
                std::thread::sleep(Duration::from_secs(60));
            },
            Behaviour::Vanishes if triggered => Reading::Error("gone".into()),
            Behaviour::Overheats if triggered => Reading::Value(97.0),
            _ => Reading::Value(40.0 + seconds.min(20.0)),
        };
        vec![(SensorId("fake/temp".into()), reading)]
    }
}

/// A whole app with a running test, for drills that kill or freeze the app.
/// Prints the worker's process id.
pub fn run() -> std::process::ExitCode {
    use crate::supervisor::{Supervisor, TestRequest, worker_command};
    let duration = Duration::from_secs(60);
    let request = TestRequest {
        part: Component::Cpu,
        device: "cpu".into(),
        duration,
        user_limit: None,
        on_battery: false,
        lock_file: std::env::temp_dir().join(format!("ds-drill-{}.lock", std::process::id())),
    };
    let lock_file = request.lock_file.clone();
    let provider = Box::new(FakeCpu::new(Behaviour::Safe));
    let started = worker_command("dummy", duration)
        .map_err(|e| format!("{e}"))
        .and_then(|w| Supervisor::start(request, provider, w).map_err(|r| format!("{r:?}")));
    let supervisor = match started {
        Ok(supervisor) => supervisor,
        Err(why) => {
            eprintln!("{why}");
            return std::process::ExitCode::FAILURE;
        }
    };
    // Still locked while open, and leaves nothing behind when killed.
    let _ = std::fs::remove_file(lock_file);
    println!("{}", supervisor.worker_pid());
    while supervisor.status().ended.is_none() {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::process::ExitCode::SUCCESS
}
