#![cfg(target_os = "linux")]

mod common;

use common::{Fixture, INTEL_AMD};
use ds_core::reading::{Component, Kind, Reading};

const GPU: &str = "sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/0000:02:00.0/0000:03:00.0";
const HWMON: &str = "hwmon/hwmon3";
const SSD: &str = "sys/devices/pci0000:00/0000:00:1a.0/0000:05:00.0/nvme/nvme0";

/// Puts `status` where format 1.3 keeps the hardware-independent throttle bits.
fn set_throttle(pc: &Fixture, status: u64) {
    let file = format!("{GPU}/gpu_metrics");
    let mut metrics = std::fs::read(pc.path(&file)).unwrap();
    metrics[112..120].copy_from_slice(&status.to_le_bytes());
    pc.write(&file, metrics);
}

#[test]
fn reads_gpu_temperatures_with_their_critical_values() {
    let mut run = Fixture::new(INTEL_AMD).start();
    let junction = run.info("0000:03:00.0/junction");
    assert_eq!(junction.component, Component::Gpu);
    assert_eq!(junction.device, "0000:03:00.0");
    assert_eq!(junction.critical, Some(110.0));
    assert!(
        junction.primary,
        "junction is the hottest point of the chip"
    );
    assert!(!run.info("0000:03:00.0/edge").primary);
    assert_eq!(run.info("0000:03:00.0/mem").critical, Some(100.0));

    let now = run.sample();
    assert_eq!(now.get("0000:03:00.0/junction"), &Reading::Value(58.0));
    assert_eq!(now.get("0000:03:00.0/edge"), &Reading::Value(57.0));
}

#[test]
fn reads_the_other_gpu_sensors_in_their_units() {
    let pc = Fixture::new(INTEL_AMD);
    pc.write(&format!("{GPU}/gpu_busy_percent"), "97\n");
    pc.write(&format!("{GPU}/{HWMON}/freq1_input"), "2491000000\n");
    pc.write(&format!("{GPU}/{HWMON}/in0_input"), "743\n");
    pc.write(&format!("{GPU}/{HWMON}/fan1_input"), "1450\n");
    let mut run = pc.start();
    let now = run.sample();
    let expect = [
        ("usage", Kind::Usage, 97.0),
        ("vram used", Kind::Memory, 928333824.0),
        ("vram total", Kind::Memory, 8573157376.0),
        ("core clock", Kind::Clock, 2491.0),
        ("memory clock", Kind::Clock, 875.0),
        ("power", Kind::Power, 20.0),
        ("fan", Kind::Fan, 1450.0),
        ("voltage", Kind::Voltage, 0.743),
    ];
    for (name, kind, value) in expect {
        let id = format!("0000:03:00.0/{name}");
        assert_eq!(run.info(&id).kind, kind, "{id}");
        assert_eq!(now.get(&id), &Reading::Value(value), "{id}");
    }
    assert!(run.info("0000:03:00.0/usage").primary);
    assert!(run.info("0000:03:00.0/core clock").primary);
}

#[test]
fn newer_cards_that_only_report_instant_power_are_read() {
    let newer = INTEL_AMD.replace("power1_average", "power1_input");
    let mut run = Fixture::new(&newer).start();
    assert_eq!(
        run.sample().get("0000:03:00.0/power"),
        &Reading::Value(20.0)
    );
}

#[test]
fn gpu_is_named_from_the_pci_database() {
    let pc = Fixture::new(INTEL_AMD);
    assert_eq!(
        pc.start().info("0000:03:00.0/usage").device_name,
        "AMD GPU 73ff"
    );
    pc.write(
        "usr/share/hwdata/pci.ids",
        "# comment\n10de  NVIDIA Corporation\n\t73ff  Wrong vendor\n\
         1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73ff  Navi 23 [Radeon RX 6600]\n\
         \t\t148c 2413  A board\n",
    );
    assert_eq!(
        pc.start().info("0000:03:00.0/usage").device_name,
        "AMD Radeon RX 6600"
    );
}

#[test]
fn gpu_throttling_counts_heat_but_not_power_limits() {
    const THROTTLE: &str = "0000:03:00.0/throttle";
    const POWER_LIMIT: u64 = 1 << 0;
    const HOTSPOT: u64 = 1 << 36;

    let pc = Fixture::new(INTEL_AMD);
    let mut run = pc.start();
    set_throttle(&pc, POWER_LIMIT);
    assert_eq!(run.sample().get(THROTTLE), &Reading::Value(0.0));
    set_throttle(&pc, POWER_LIMIT | HOTSPOT);
    assert_eq!(run.sample().get(THROTTLE), &Reading::Value(1.0));
    assert_eq!(run.sample().get(THROTTLE), &Reading::Value(2.0));
    set_throttle(&pc, 0);
    assert_eq!(run.sample().get(THROTTLE), &Reading::Value(2.0));
}

#[test]
fn unknown_throttle_data_is_not_supported() {
    const THROTTLE: &str = "0000:03:00.0/throttle";
    let pc = Fixture::new(INTEL_AMD);
    let file = format!("{GPU}/gpu_metrics");
    let known = std::fs::read(pc.path(&file)).unwrap();

    let mut other_format = known.clone();
    other_format[2] = 9;
    pc.write(&file, other_format);
    assert_eq!(pc.start().sample().get(THROTTLE), &Reading::NotSupported);

    pc.write(&file, &known[..60]);
    assert_eq!(pc.start().sample().get(THROTTLE), &Reading::NotSupported);

    // All ones is how the driver marks a field the hardware does not fill in.
    pc.write(&file, &known);
    set_throttle(&pc, u64::MAX);
    assert_eq!(pc.start().sample().get(THROTTLE), &Reading::NotSupported);
}

#[test]
fn a_sensor_that_disappears_only_affects_itself() {
    let pc = Fixture::new(INTEL_AMD);
    let mut run = pc.start();
    pc.remove(&format!("{GPU}/{HWMON}/temp1_input"));
    let now = run.sample();
    assert!(matches!(now.get("0000:03:00.0/edge"), Reading::Error(_)));
    assert_eq!(now.get("0000:03:00.0/junction"), &Reading::Value(58.0));
}

#[test]
fn other_gpu_brands_are_listed_as_not_supported() {
    for (vendor, name) in [("0x10de", "NVIDIA GPU 73ff"), ("0x8086", "Intel GPU 73ff")] {
        let pc = Fixture::new(INTEL_AMD);
        pc.write(&format!("{GPU}/vendor"), vendor);
        let mut run = pc.start();
        let gpu: Vec<_> = run
            .sensors
            .iter()
            .filter(|s| s.component == Component::Gpu)
            .cloned()
            .collect();
        assert_eq!(gpu.len(), 1);
        assert_eq!(gpu[0].device_name, name);
        assert_eq!(run.sample().get(&gpu[0].id.0), &Reading::NotSupported);
    }
}

#[test]
fn reads_drive_temperatures_under_a_stable_name() {
    let mut run = Fixture::new(INTEL_AMD).start();
    let main = run.info("0000:05:00.0/Composite");
    assert_eq!(main.component, Component::Storage);
    assert_eq!(main.device_name, "SAMSUNG MZVL2256HCHQ-00BH1");
    assert_eq!(main.critical, Some(84.85));
    assert!(main.primary);
    assert!(!run.info("0000:05:00.0/Sensor 1").primary);
    assert_eq!(main.label, "Temperature");
    assert_eq!(
        run.info("0000:05:00.0/Sensor 1").label,
        "Sensor 1 temperature"
    );
    assert_eq!(
        run.sample().get("0000:05:00.0/Composite"),
        &Reading::Value(40.85)
    );
}

#[test]
fn drive_speed_comes_from_two_snapshots() {
    let pc = Fixture::new(INTEL_AMD);
    let stats = |read: u64, written: u64| {
        format!("259 0 nvme0n1 10 0 {read} 5 10 0 {written} 5 0 5 5 0 0 0 0 0 0\n")
    };
    pc.write("proc/diskstats", stats(1000, 5000));
    let mut run = pc.start();
    std::thread::sleep(std::time::Duration::from_millis(20));
    pc.write("proc/diskstats", stats(3048, 5000));

    let now = run.sample();
    // 2048 sectors of 512 bytes is 1 MiB, over at least 20 ms.
    let read = now.get("0000:05:00.0/read").value().unwrap();
    assert!(read > 0.0 && read <= 52_428_800.0, "{read} B/s");
    assert_eq!(now.get("0000:05:00.0/write"), &Reading::Value(0.0));
}

#[test]
fn sata_drives_report_speed_only() {
    let pc = Fixture::new(INTEL_AMD);
    let disk = "sys/devices/pci0000:00/0000:00:17.0/ata1/host0/target0:0:0/0:0:0:0";
    pc.write(&format!("{disk}/block/sda/size"), "1000\n");
    pc.write(&format!("{disk}/model"), "Samsung SSD 860 \n");
    std::os::unix::fs::symlink(
        "../../../0:0:0:0",
        pc.path(&format!("{disk}/block/sda/device")),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        pc.path(&format!("{disk}/block/sda")),
        pc.path("sys/block/sda"),
    )
    .unwrap();
    pc.write(
        "proc/diskstats",
        "8 0 sda 1 0 8 1 1 0 8 1 0 1 1 0 0 0 0 0 0\n",
    );
    let mut run = pc.start();
    assert_eq!(run.info("0:0:0:0/read").device_name, "Samsung SSD 860");
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert_eq!(run.sample().get("0:0:0:0/read"), &Reading::Value(0.0));
}

#[test]
fn model_files_of_drives_are_the_only_identity_read() {
    // Serial numbers sit next to the model; make sure they never reach a label.
    let pc = Fixture::new(INTEL_AMD);
    pc.write(&format!("{SSD}/serial"), "SECRET123\n");
    let run = pc.start();
    assert!(!format!("{:?}", run.sensors).contains("SECRET123"));
}

#[test]
fn free_graphics_memory_is_what_is_left() {
    use ds_platform::linux::free_graphics_memory;
    let pc = Fixture::new(INTEL_AMD);
    let free = free_graphics_memory(&pc.path(""), "0000:03:00.0");
    assert_eq!(free, Some(8573157376 - 928333824));
    assert_eq!(free_graphics_memory(&pc.path(""), "0000:99:00.0"), None);
}
