//! A supervised stress test from the command line, for trying out a new workload
//! before it is offered in the window. Debug builds only.

use crate::results::baselines;
use crate::supervisor::{Supervisor, TestRequest, worker_command};
use ds_core::display::format_reading;
use ds_core::reading::{Component, Kind};
use std::path::Path;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

/// Runs `workload` on the first part it fits, and saves the report in `data`. A
/// run that passes can also become the baseline for later ones.
pub fn run(workload: &str, seconds: u64, data: &str, save_baseline: bool) -> ExitCode {
    let part = if workload == "gpu" {
        Component::Gpu
    } else {
        Component::Cpu
    };
    let duration = Duration::from_secs(seconds);
    let sensors = ds_platform::provider().discover();
    let main = sensors
        .iter()
        .find(|s| s.component == part && s.kind == Kind::Temperature && s.primary);
    let Some(main) = main else {
        eprintln!("No readable temperature for this part.");
        return ExitCode::FAILURE;
    };
    let request = TestRequest {
        part,
        device: main.device.clone(),
        duration,
        user_limit: None,
        on_battery: ds_platform::on_battery(),
        workload: workload.into(),
        test_version: ds_stress::TEST_VERSION,
        room_temperature: None,
        data: data.into(),
    };
    let started = worker_command(workload, &main.device, duration)
        .map_err(|e| vec![e.to_string()])
        .and_then(|worker| {
            Supervisor::start(request, ds_platform::provider(), worker)
                .map_err(|refusals| refusals.iter().map(ToString::to_string).collect())
        });
    let test = match started {
        Ok(test) => test,
        Err(reasons) => {
            eprintln!("{}", reasons.join("\n"));
            return ExitCode::FAILURE;
        }
    };

    let shown: Vec<_> = test
        .sensors()
        .iter()
        .filter(|s| s.device == main.device)
        .filter(|s| {
            s.kind == Kind::Temperature && s.component == Component::Gpu
                || s.primary
                    && matches!(
                        s.kind,
                        Kind::Temperature | Kind::Clock | Kind::Usage | Kind::Power
                    )
        })
        .collect();
    loop {
        let status = test.status();
        if let Some(sample) = status.samples.last() {
            let values: Vec<String> = shown
                .iter()
                .filter_map(|s| {
                    Some(format!(
                        "{} {}",
                        s.label,
                        format_reading(s.kind, sample.get(&s.id)?)
                    ))
                })
                .collect();
            println!(
                "{:>4} s  {}  {} blocks",
                status.elapsed.as_secs(),
                values.join(", "),
                status.blocks
            );
        }
        if let (Some(reason), Some(result)) = (status.ended, status.result) {
            println!(
                "{reason:?}\n{:?}: {}",
                result.verdict.level,
                result.verdict.reasons.join(" ")
            );
            println!("{}", result.folder.display());
            if let Some(comparison) = result.comparison {
                println!("{comparison}");
            }
            if save_baseline {
                match result
                    .candidate
                    .map(|c| c.save(&baselines(Path::new(data))))
                {
                    Some(Ok(())) => println!("Saved as the baseline"),
                    Some(Err(e)) => println!("Could not save the baseline: {e}"),
                    None => println!("Not a pass, so not saved as a baseline"),
                }
            }
            return ExitCode::SUCCESS;
        }
        sleep(Duration::from_secs(1));
    }
}
