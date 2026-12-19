use debloatedstats::paths::Paths;
use debloatedstats::ui::{FULL_SIZE, TestBench, Window};
use ds_core::display::format_reading;
use ds_core::reading::Reading;
use ds_stress::worker::Device;
use std::collections::HashMap;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--print"] => {
            print_readings();
            ExitCode::SUCCESS
        }
        [] => open_window(),
        // Not for people: the app starts itself this way to run a stress test.
        ["--worker", workload, "--seconds", seconds] => {
            ds_stress::worker::main(workload, &Device::default(), seconds.parse().unwrap_or(0))
        }
        [
            "--worker",
            workload,
            "--device",
            device,
            "--seconds",
            seconds,
        ] => {
            let free_memory = ds_platform::free_graphics_memory(device);
            let device = Device {
                id: device,
                free_memory,
            };
            ds_stress::worker::main(workload, &device, seconds.parse().unwrap_or(0))
        }
        #[cfg(debug_assertions)]
        ["--trial", workload, "--seconds", seconds, "--data", folder] => {
            debloatedstats::trial::run(workload, seconds.parse().unwrap_or(0), folder, false)
        }
        #[cfg(debug_assertions)]
        [
            "--trial",
            workload,
            "--seconds",
            seconds,
            "--data",
            folder,
            "--save-baseline",
        ] => debloatedstats::trial::run(workload, seconds.parse().unwrap_or(0), folder, true),
        #[cfg(debug_assertions)]
        ["--drill", folder] => debloatedstats::drill::run(folder),
        _ => {
            eprintln!("usage: debloatedstats [--print]");
            ExitCode::from(2)
        }
    }
}

fn open_window() -> ExitCode {
    let Some(paths) = Paths::of_user() else {
        eprintln!("No home folder found, so there is nowhere to keep settings.");
        return ExitCode::FAILURE;
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("debloatedstats")
            .with_inner_size(FULL_SIZE)
            .with_min_inner_size([320.0, 240.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "DebloatedStats",
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            let window = Window::new(
                ds_platform::provider(),
                TestBench::real(),
                paths,
                move || {
                    ctx.request_repaint();
                },
            );
            if window.size() != FULL_SIZE {
                let size = egui::ViewportCommand::InnerSize(window.size());
                cc.egui_ctx.send_viewport_cmd(size);
            }
            Ok(Box::new(window))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Could not open the window: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Lists every reading once as text.
fn print_readings() {
    let mut provider = ds_platform::provider();
    let sensors = provider.discover();
    // Usage and power are measured between two moments.
    sleep(Duration::from_millis(500));
    let readings: HashMap<_, _> = provider.sample().into_iter().collect();

    let mut device = None;
    for sensor in &sensors {
        let heading = (sensor.component, &sensor.device);
        if device != Some(heading) {
            println!("\n{:?}: {}", sensor.component, sensor.device_name);
            device = Some(heading);
        }
        let reading = readings.get(&sensor.id).unwrap_or(&Reading::NotSupported);
        let limit = sensor
            .critical
            .map(|c| format!("  (critical {c:.0})"))
            .unwrap_or_default();
        println!(
            "  {:<26} {}{limit}",
            sensor.label,
            format_reading(sensor.kind, reading)
        );
    }
}
