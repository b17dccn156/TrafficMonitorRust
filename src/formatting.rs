use crate::config::TaskbarRateUnit;
pub fn format_rate(bytes_per_second: Option<f64>, bits: bool) -> String {
    let Some(value) = bytes_per_second.filter(|v| v.is_finite() && *v >= 0.0) else {
        return "--".into();
    };
    if bits {
        scaled(
            value * 8.0,
            1000.0,
            &["b/s", "Kb/s", "Mb/s", "Gb/s", "Tb/s"],
        )
    } else {
        scaled(value, 1024.0, &["B/s", "KiB/s", "MiB/s", "GiB/s", "TiB/s"])
    }
}

pub fn format_bytes(value: u64) -> String {
    scaled(
        value as f64,
        1024.0,
        &["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"],
    )
}

pub fn format_percent(value: Option<f64>) -> String {
    value
        .filter(|v| v.is_finite())
        .map(|v| format!("{:.0}%", v.clamp(0.0, 100.0)))
        .unwrap_or_else(|| "--".into())
}

fn scaled(mut value: f64, base: f64, units: &[&str]) -> String {
    let mut unit = 0;
    while value >= base && unit + 1 < units.len() {
        value /= base;
        unit += 1;
    }
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {}", units[unit])
    } else if value >= 10.0 {
        format!("{value:.1} {}", units[unit])
    } else {
        format!("{value:.2} {}", units[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bits_use_decimal_and_bytes_use_binary_without_confusing_units() {
        assert_eq!(format_rate(Some(125_000.0), true), "1.00 Mb/s");
        assert_eq!(format_rate(Some(1_048_576.0), false), "1.00 MiB/s");
        assert_eq!(format_rate(None, false), "--");
        assert_eq!(format_rate(Some(f64::NAN), true), "--");
    }
}

/// Unit is chosen independently from the main window. Fixed units never change
/// their label or numeric scale as traffic rises/falls.
pub fn format_taskbar_rate(bytes_per_second: Option<f64>, unit: TaskbarRateUnit) -> String {
    let Some(bytes) = bytes_per_second.filter(|n| n.is_finite() && *n >= 0.0) else {
        return "--".to_owned();
    };
    match unit {
        TaskbarRateUnit::AutoBytes => format_rate(Some(bytes), false),
        TaskbarRateUnit::AutoBits => format_rate(Some(bytes), true),
        _ => {
            let (divisor, suffix) = match unit {
                TaskbarRateUnit::Bps => (1.0 / 8.0, "bps"),
                TaskbarRateUnit::Kbps => (1000.0 / 8.0, "Kbps"),
                TaskbarRateUnit::Mbps => (1_000_000.0 / 8.0, "Mbps"),
                TaskbarRateUnit::Gbps => (1_000_000_000.0 / 8.0, "Gbps"),
                TaskbarRateUnit::KBps => (1000.0, "kB/s"),
                TaskbarRateUnit::MBps => (1_000_000.0, "MB/s"),
                TaskbarRateUnit::GBps => (1_000_000_000.0, "GB/s"),
                TaskbarRateUnit::KiBps => (1024.0, "KiB/s"),
                TaskbarRateUnit::MiBps => (1_048_576.0, "MiB/s"),
                TaskbarRateUnit::GiBps => (1_073_741_824.0, "GiB/s"),
                _ => unreachable!(),
            };
            format!("{:.2} {suffix}", bytes / divisor)
        }
    }
}

#[cfg(test)]
mod taskbar_unit_tests {
    use super::*;
    #[test]
    fn fixed_units_are_different_and_do_not_autoscale() {
        assert_eq!(format_taskbar_rate(Some(125_000.0), TaskbarRateUnit::Mbps), "1.00 Mbps");
        assert_eq!(format_taskbar_rate(Some(1_000_000.0), TaskbarRateUnit::MBps), "1.00 MB/s");
        assert_eq!(format_taskbar_rate(Some(1_048_576.0), TaskbarRateUnit::MiBps), "1.00 MiB/s");
        assert_eq!(format_taskbar_rate(None, TaskbarRateUnit::Gbps), "--");
    }
}
