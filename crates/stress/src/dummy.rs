//! Workloads that create no load, for testing the safety system. They only
//! sleep, and some of them misbehave on purpose.

use crate::protocol::FromWorker;
use crate::worker::Workload;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::sleep;
use std::time::Duration;

enum Dummy {
    Good,
    /// Never looks at the stop signal.
    Hangs,
    /// Reports a wrong result.
    Wrong,
    /// Reports a wrong result while being stopped.
    WrongAtTheEnd,
    Crashes,
}

pub fn find(name: &str) -> Option<Box<dyn Workload>> {
    Some(Box::new(match name {
        "dummy" => Dummy::Good,
        "dummy-hang" => Dummy::Hangs,
        "dummy-wrong" => Dummy::Wrong,
        "dummy-late-wrong" => Dummy::WrongAtTheEnd,
        "dummy-crash" => Dummy::Crashes,
        _ => return None,
    }))
}

impl Workload for Dummy {
    fn run(&mut self, stop: &AtomicBool, events: &Sender<FromWorker>) {
        for blocks in 1.. {
            sleep(Duration::from_millis(50));
            let _ = events.send(FromWorker::Progress { blocks });
            match self {
                Dummy::Good if stop.load(Ordering::SeqCst) => return,
                Dummy::WrongAtTheEnd if stop.load(Ordering::SeqCst) => {
                    let detail = "made-up late error".into();
                    let _ = events.send(FromWorker::CalcError { detail });
                    return;
                }
                Dummy::Hangs => loop {
                    sleep(Duration::from_secs(60));
                },
                Dummy::Wrong if blocks == 5 => {
                    let detail = "made-up error for testing".into();
                    let _ = events.send(FromWorker::CalcError { detail });
                }
                Dummy::Crashes if blocks == 5 => panic!("crashing on purpose"),
                _ => {}
            }
        }
    }
}
