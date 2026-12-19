//! Turning readings into text. Always uses a decimal point, whatever the
//! system language.

use crate::reading::{Component, Kind, Reading};

pub fn component_name(component: Component) -> &'static str {
    match component {
        Component::Cpu => "CPU",
        Component::Gpu => "Graphics",
        Component::Ram => "Memory",
        Component::Storage => "Storage",
    }
}

pub fn format_value(kind: Kind, value: f64) -> String {
    let (number, unit) = match kind {
        Kind::Memory | Kind::Throughput => return format_bytes(value, kind.unit()),
        Kind::Usage | Kind::Temperature | Kind::Power => (format!("{value:.1}"), kind.unit()),
        Kind::Clock | Kind::Fan | Kind::ThrottleCount => (format!("{value:.0}"), kind.unit()),
        Kind::Voltage => (format!("{value:.3}"), kind.unit()),
    };
    format!("{number} {unit}").trim_end().to_string()
}

pub fn format_reading(kind: Kind, reading: &Reading) -> String {
    match reading {
        Reading::Value(v) if v.is_finite() => format_value(kind, *v),
        Reading::Value(_) => "error: invalid value".into(),
        Reading::NeedsPermission => "needs permission".into(),
        Reading::NotSupported => "not supported".into(),
        Reading::Error(reason) => format!("error: {reason}"),
    }
}

/// A length of time, such as "4 min 12 s".
pub fn format_duration(duration: std::time::Duration) -> String {
    let seconds = duration.as_secs();
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// `unit` is `B` or `B/s`.
fn format_bytes(bytes: f64, unit: &str) -> String {
    if bytes < 1024.0 {
        return format!("{bytes:.0} {unit}");
    }
    let mut scaled = bytes / 1024.0;
    let mut prefix = "Ki";
    for next in ["Mi", "Gi", "Ti"] {
        if scaled < 1024.0 {
            break;
        }
        scaled /= 1024.0;
        prefix = next;
    }
    format!("{scaled:.2} {prefix}{unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_have_a_sensible_precision_and_unit() {
        assert_eq!(format_value(Kind::Temperature, 61.25), "61.2 °C");
        assert_eq!(format_value(Kind::Usage, 7.04), "7.0 %");
        assert_eq!(format_value(Kind::Clock, 3899.6), "3900 MHz");
        assert_eq!(format_value(Kind::Power, 64.96), "65.0 W");
        assert_eq!(format_value(Kind::Fan, 1200.0), "1200 RPM");
        assert_eq!(format_value(Kind::Voltage, 0.743), "0.743 V");
        assert_eq!(format_value(Kind::ThrottleCount, 3.0), "3");
    }

    #[test]
    fn durations_are_written_in_minutes_and_seconds() {
        let show = |s| format_duration(std::time::Duration::from_secs(s));
        assert_eq!(
            [show(45), show(120), show(252)],
            ["45 s", "2 min", "4 min 12 s"]
        );
    }

    #[test]
    fn bytes_are_scaled_to_a_readable_size() {
        assert_eq!(format_value(Kind::Memory, 512.0), "512 B");
        assert_eq!(format_value(Kind::Memory, 8573157376.0), "7.98 GiB");
        assert_eq!(format_value(Kind::Throughput, 1572864.0), "1.50 MiB/s");
    }

    #[test]
    fn missing_data_says_why_instead_of_showing_a_number() {
        let show = |r| format_reading(Kind::Power, &r);
        assert_eq!(show(Reading::Value(20.0)), "20.0 W");
        assert_eq!(show(Reading::NeedsPermission), "needs permission");
        assert_eq!(show(Reading::NotSupported), "not supported");
        assert_eq!(show(Reading::Error("gone".into())), "error: gone");
        assert_eq!(show(Reading::Value(f64::NAN)), "error: invalid value");
    }
}
