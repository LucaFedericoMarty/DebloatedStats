#![cfg(target_os = "linux")]

mod common;

use common::{Fixture, INTEL_AMD};
use ds_core::reading::{Component, Kind, Reading};

const CORETEMP: &str = "sys/devices/platform/coretemp.0/hwmon/hwmon6";
const PACKAGE: &str = "coretemp.0/Package id 0";
const CPU0: &str = "sys/devices/system/cpu/cpu0";
const ENERGY: &str = "sys/devices/virtual/powercap/intel-rapl/intel-rapl:0/energy_uj";

#[test]
fn reads_package_temperature_and_its_critical_value() {
    let pc = Fixture::new(INTEL_AMD);
    pc.write(&format!("{CORETEMP}/temp1_input"), "33000\n");
    let mut run = pc.start();

    let info = run.info(PACKAGE);
    assert_eq!(info.component, Component::Cpu);
    assert_eq!(info.kind, Kind::Temperature);
    assert_eq!(info.critical, Some(100.0));
    assert_eq!(info.device_name, "12th Gen Intel Core i5-12400F");
    assert_eq!(info.label, "Package temperature");
    assert_eq!(run.info("coretemp.0/Core 0").label, "Core 0 temperature");
    assert!(info.primary);
    assert!(!run.info("coretemp.0/Core 0").primary);
    assert_eq!(run.sample().get(PACKAGE), &Reading::Value(33.0));
}

#[test]
fn sensor_identity_survives_hwmon_renumbering() {
    let swapped = INTEL_AMD
        .replace("hwmon6", "hwmonX")
        .replace("hwmon2", "hwmon6")
        .replace("hwmonX", "hwmon2");
    assert_ne!(swapped, INTEL_AMD);

    let (before, after) = (
        Fixture::new(INTEL_AMD).start(),
        Fixture::new(&swapped).start(),
    );
    let sorted = |run: &common::Running| {
        let mut ids: Vec<String> = run.ids().into_iter().map(String::from).collect();
        ids.sort();
        ids
    };
    assert!(before.ids().contains(&PACKAGE));
    assert_eq!(sorted(&before), sorted(&after));
}

#[test]
fn usage_is_the_busy_share_between_two_snapshots() {
    let pc = Fixture::new(INTEL_AMD);
    // user nice system idle iowait irq softirq steal
    pc.write(
        "proc/stat",
        "cpu 100 0 100 700 100 0 0 0 0 0\ncpu0 100 0 100 700 100 0 0 0 0 0\n",
    );
    let mut run = pc.start();
    pc.write(
        "proc/stat",
        "cpu 150 0 150 750 150 0 0 0 0 0\ncpu0 175 0 100 725 100 0 0 0 0 0\n",
    );

    let now = run.sample();
    assert!(run.info("cpu/usage").primary);
    assert_eq!(now.get("cpu/usage"), &Reading::Value(50.0));
    assert_eq!(now.get("cpu/thread0/usage"), &Reading::Value(75.0));
}

#[test]
fn usage_without_a_second_snapshot_is_not_zero() {
    let mut run = Fixture::new(INTEL_AMD).start();
    assert!(matches!(run.sample().get("cpu/usage"), Reading::Error(_)));
}

#[test]
fn core_clock_is_its_fastest_thread() {
    let pc = Fixture::new(INTEL_AMD);
    pc.write(&format!("{CPU0}/cpufreq/scaling_cur_freq"), "1200000\n");
    pc.write(
        "sys/devices/system/cpu/cpu1/cpufreq/scaling_cur_freq",
        "3900000\n",
    );
    let mut run = pc.start();
    assert_eq!(run.sample().get("cpu/core0/clock"), &Reading::Value(3900.0));
}

#[test]
fn average_clock_is_the_mean_of_all_cores() {
    let pc = Fixture::new(INTEL_AMD);
    for cpu in 0..12 {
        let mhz = if cpu < 6 { 2000 } else { 4000 };
        let path = format!("sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_cur_freq");
        pc.write(&path, format!("{}\n", mhz * 1000));
    }
    let mut run = pc.start();
    assert!(run.info("cpu/clock").primary);
    assert_eq!(run.sample().get("cpu/clock"), &Reading::Value(3000.0));
}

#[test]
fn power_without_access_needs_permission() {
    let mut run = Fixture::new(INTEL_AMD).start();
    assert_eq!(run.sample().get("cpu/power"), &Reading::NeedsPermission);
}

#[test]
fn power_is_measured_once_access_is_granted() {
    let pc = Fixture::new(INTEL_AMD);
    let mut run = pc.start();
    pc.allow(ENERGY);
    pc.write(ENERGY, "1000000\n");
    run.sample();
    std::thread::sleep(std::time::Duration::from_millis(20));
    pc.write(ENERGY, "2000000\n");
    let watts = run.sample().get("cpu/power").value().unwrap();
    assert!(
        watts > 0.0 && watts <= 50.0,
        "1 J over at least 20 ms gave {watts} W"
    );
}

#[test]
fn power_survives_the_energy_counter_wrapping() {
    let pc = Fixture::new(INTEL_AMD);
    pc.allow(ENERGY);
    // The counter wraps at 262143328850, so this is exactly one joule.
    pc.write(ENERGY, "262143328000\n");
    let mut run = pc.start();
    std::thread::sleep(std::time::Duration::from_millis(20));
    pc.write(ENERGY, "999150\n");
    let watts = run.sample().get("cpu/power").value().unwrap();
    assert!(
        watts > 0.0 && watts <= 50.0,
        "1 J over at least 20 ms gave {watts} W"
    );
}

#[test]
fn power_is_not_supported_without_an_energy_counter() {
    let without: String = INTEL_AMD
        .lines()
        .filter(|l| !l.contains("powercap"))
        .map(|l| format!("{l}\n"))
        .collect();
    let mut run = Fixture::new(&without).start();
    assert_eq!(run.sample().get("cpu/power"), &Reading::NotSupported);
}

#[test]
fn throttle_count_adds_the_package_and_each_core_once() {
    let pc = Fixture::new(INTEL_AMD);
    for cpu in 0..12 {
        let dir = format!("sys/devices/system/cpu/cpu{cpu}/thermal_throttle");
        pc.write(&format!("{dir}/package_throttle_count"), "2\n");
        // Both threads of core 0 report the same events.
        let core = if cpu < 2 { "3\n" } else { "0\n" };
        pc.write(&format!("{dir}/core_throttle_count"), core);
    }
    let mut run = pc.start();
    assert_eq!(run.sample().get("cpu/throttle"), &Reading::Value(5.0));
}

#[test]
fn amd_cpu_has_no_critical_value_or_throttle_count() {
    let amd: String = INTEL_AMD
        .lines()
        .filter(|l| !l.contains("coretemp") && !l.contains("thermal_throttle"))
        .map(|l| format!("{l}\n"))
        .collect();
    let dir = "sys/devices/pci0000:00/0000:00:18.3/hwmon/hwmon6";
    let amd = format!(
        "{amd}l\tsys/class/hwmon/hwmon6\t../../devices/pci0000:00/0000:00:18.3/hwmon/hwmon6\n\
         l\t{dir}/device\t../../../0000:00:18.3\n\
         f\t{dir}/name\tk10temp\\n\n\
         f\t{dir}/temp1_input\t61250\\n\n\
         f\t{dir}/temp1_label\tTctl\\n\n\
         f\t{dir}/temp3_input\t58000\\n\n\
         f\t{dir}/temp3_label\tTccd1\\n\n"
    );
    let mut run = Fixture::new(&amd).start();

    let tctl = run.info("0000:00:18.3/Tctl");
    assert!(tctl.device_name.ends_with("(AMD support is untested)"));
    assert!(tctl.primary);
    assert_eq!(tctl.label, "Package temperature");
    assert_eq!(tctl.critical, None);
    assert!(!run.info("0000:00:18.3/Tccd1").primary);
    let now = run.sample();
    assert_eq!(now.get("0000:00:18.3/Tctl"), &Reading::Value(61.25));
    assert_eq!(now.get("cpu/throttle"), &Reading::NotSupported);
}

#[test]
fn memory_is_reported_in_bytes() {
    let pc = Fixture::new(INTEL_AMD);
    pc.write(
        "proc/meminfo",
        "MemTotal: 16000 kB\nMemFree: 1000 kB\nMemAvailable: 12000 kB\n\
         SwapTotal: 8000 kB\nSwapFree: 7000 kB\n",
    );
    let mut run = pc.start();
    assert!(run.info("ram/used").primary);
    let now = run.sample();
    let kib = |n: f64| Reading::Value(n * 1024.0);
    assert_eq!(now.get("ram/used"), &kib(4000.0));
    assert_eq!(now.get("ram/available"), &kib(12000.0));
    assert_eq!(now.get("ram/total"), &kib(16000.0));
    assert_eq!(now.get("ram/swap used"), &kib(1000.0));
}
