use ds_core::display::format_reading;
use ds_core::reading::Reading;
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
        _ => {
            eprintln!("usage: debloatedstats --print");
            ExitCode::from(2)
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
