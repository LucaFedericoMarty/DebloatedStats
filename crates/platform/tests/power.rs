#![cfg(target_os = "linux")]

mod common;

use common::Fixture;
use ds_platform::linux::on_battery;

fn pc(supplies: &[(&str, &str, &str, &str)]) -> Fixture {
    let pc = Fixture::new("");
    for (name, kind, scope, status) in supplies {
        let dir = format!("sys/class/power_supply/{name}");
        pc.write(&format!("{dir}/type"), format!("{kind}\n"));
        pc.write(&format!("{dir}/status"), format!("{status}\n"));
        if !scope.is_empty() {
            pc.write(&format!("{dir}/scope"), format!("{scope}\n"));
        }
    }
    pc
}

#[test]
fn a_desktop_is_never_on_battery() {
    assert!(!on_battery(&pc(&[]).path("")));
}

#[test]
fn a_wireless_mouse_is_not_the_pc() {
    let desktop = pc(&[("hidpp_battery_0", "Battery", "Device", "Discharging")]);
    assert!(!on_battery(&desktop.path("")));
}

#[test]
fn a_laptop_counts_only_while_discharging() {
    for (status, expected) in [
        ("Discharging", true),
        ("Charging", false),
        ("Full", false),
        ("Not charging", false),
    ] {
        let laptop = pc(&[
            ("BAT0", "Battery", "", status),
            ("hidpp_battery_0", "Battery", "Device", "Discharging"),
        ]);
        assert_eq!(on_battery(&laptop.path("")), expected, "{status}");
    }
}

#[test]
fn a_backup_power_supply_in_use_counts() {
    assert!(on_battery(
        &pc(&[("ups", "UPS", "System", "Discharging")]).path("")
    ));
}
