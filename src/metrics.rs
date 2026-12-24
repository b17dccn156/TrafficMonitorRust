//! Platform-independent arithmetic for cumulative operating-system counters.
//!
//! A missing value is different from a measured zero. The first observation,
//! counter resets, interface changes and long gaps produce no rate. A later
//! valid observation establishes the normal delta again.

use std::time::{Duration, Instant};

/// Resume, paused monitoring or a stalled driver must not become a speed spike.
pub const MAX_SAMPLE_GAP: Duration = Duration::from_secs(30);

/// Format SDK GUID fields without relying on their little-endian memory layout.
pub fn format_interface_guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> String {
    format!(
        "{data1:08x}-{data2:04x}-{data3:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        data4[0], data4[1], data4[2], data4[3], data4[4], data4[5], data4[6], data4[7]
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetworkCounters {
    pub interface_id: u64,
    pub received: u64,
    pub sent: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NetworkRate {
    pub download_bps: Option<f64>,
    pub upload_bps: Option<f64>,
    pub received_delta: u64,
    pub sent_delta: u64,
    pub elapsed: Duration,
}

#[derive(Default)]
pub struct NetworkTracker {
    previous: Option<(NetworkCounters, Instant)>,
}

impl NetworkTracker {
    pub fn reset(&mut self) {
        self.previous = None;
    }

    pub fn observe(&mut self, current: NetworkCounters, now: Instant) -> NetworkRate {
        let Some((previous, before)) = self.previous else {
            self.previous = Some((current, now));
            return NetworkRate::default();
        };
        if current.interface_id != previous.interface_id {
            self.previous = Some((current, now));
            return NetworkRate::default();
        }
        let Some(elapsed) = now.checked_duration_since(before) else {
            self.previous = Some((current, now));
            return NetworkRate::default();
        };
        if elapsed.is_zero() {
            // Keep the earlier counters so the next real interval loses no bytes.
            return NetworkRate::default();
        }
        self.previous = Some((current, now));
        let invalid = NetworkRate {
            elapsed,
            ..NetworkRate::default()
        };
        if elapsed > MAX_SAMPLE_GAP {
            return invalid;
        }
        let (Some(received_delta), Some(sent_delta)) = (
            current.received.checked_sub(previous.received),
            current.sent.checked_sub(previous.sent),
        ) else {
            // Driver reset or a re-created interface. Never wrap or saturate
            // a decrease into a plausible-looking but incorrect throughput.
            return invalid;
        };
        let seconds = elapsed.as_secs_f64();
        NetworkRate {
            download_bps: Some(received_delta as f64 / seconds),
            upload_bps: Some(sent_delta as f64 / seconds),
            received_delta,
            sent_delta,
            elapsed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuTimes {
    pub idle: u64,
    /// Windows' kernel counter already includes the idle counter.
    pub kernel: u64,
    pub user: u64,
}

#[derive(Default)]
pub struct CpuTracker {
    previous: Option<(CpuTimes, Instant)>,
}

impl CpuTracker {
    pub fn reset(&mut self) {
        self.previous = None;
    }

    pub fn observe(&mut self, current: CpuTimes, now: Instant) -> Option<f64> {
        let Some((previous, before)) = self.previous else {
            self.previous = Some((current, now));
            return None;
        };
        let Some(elapsed) = now.checked_duration_since(before) else {
            self.previous = Some((current, now));
            return None;
        };
        if elapsed.is_zero() {
            return None;
        }
        self.previous = Some((current, now));
        if elapsed > MAX_SAMPLE_GAP {
            return None;
        }
        let idle = current.idle.checked_sub(previous.idle)?;
        let kernel = current.kernel.checked_sub(previous.kernel)?;
        let user = current.user.checked_sub(previous.user)?;
        if idle > kernel {
            return None;
        }
        let total = kernel.checked_add(user)?;
        if total == 0 {
            return None;
        }
        Some((100.0 * (total - idle) as f64 / total as f64).clamp(0.0, 100.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_guid_uses_canonical_field_order_and_zero_padding() {
        assert_eq!(
            format_interface_guid(
                0x12345678,
                0x9abc,
                0xdef0,
                [0x12, 0x34, 0x56, 0x78, 0x90, 0xab, 0xcd, 0xef]
            ),
            "12345678-9abc-def0-1234-567890abcdef"
        );
        assert_eq!(
            format_interface_guid(1, 2, 3, [0, 0, 0, 0, 0, 0, 0, 4]),
            "00000001-0002-0003-0000-000000000004"
        );
    }

    fn counters(interface_id: u64, received: u64, sent: u64) -> NetworkCounters {
        NetworkCounters {
            interface_id,
            received,
            sent,
        }
    }

    #[test]
    fn first_network_sample_is_baseline_not_traffic_since_boot() {
        let mut tracker = NetworkTracker::default();
        let sample = tracker.observe(counters(1, 8_000_000_000, 900_000_000), Instant::now());
        assert_eq!(sample.download_bps, None);
        assert_eq!(sample.received_delta, 0);
    }

    #[test]
    fn rate_uses_actual_elapsed_time_and_full_64_bit_counters() {
        let mut tracker = NetworkTracker::default();
        let t = Instant::now();
        let start = u32::MAX as u64 + 100;
        tracker.observe(counters(7, start, start), t);
        let sample = tracker.observe(
            counters(7, start + 5_000, start + 1_000),
            t + Duration::from_millis(2_500),
        );
        assert_eq!(sample.download_bps, Some(2_000.0));
        assert_eq!(sample.upload_bps, Some(400.0));
        assert_eq!(sample.received_delta, 5_000);
        assert_eq!(sample.sent_delta, 1_000);
    }

    #[test]
    fn counter_reset_rebases_both_directions_without_false_traffic() {
        let mut tracker = NetworkTracker::default();
        let t = Instant::now();
        tracker.observe(counters(1, 9_000, 7_000), t);
        let reset = tracker.observe(counters(1, 2, 7_100), t + Duration::from_secs(1));
        assert_eq!(reset.download_bps, None);
        assert_eq!(reset.upload_bps, None);
        assert_eq!(reset.received_delta, 0);
        assert_eq!(reset.sent_delta, 0);
        let resumed = tracker.observe(counters(1, 102, 7_300), t + Duration::from_secs(2));
        assert_eq!(resumed.download_bps, Some(100.0));
        assert_eq!(resumed.upload_bps, Some(200.0));
    }

    #[test]
    fn changed_interface_is_never_subtracted_from_previous_adapter() {
        let mut tracker = NetworkTracker::default();
        let t = Instant::now();
        tracker.observe(counters(1, 100, 200), t);
        let changed = tracker.observe(counters(2, 9_000, 8_000), t + Duration::from_secs(1));
        assert_eq!(changed.download_bps, None);
        assert_eq!(changed.received_delta, 0);
        let resumed = tracker.observe(counters(2, 9_100, 8_000), t + Duration::from_secs(2));
        assert_eq!(resumed.download_bps, Some(100.0));
        assert_eq!(resumed.upload_bps, Some(0.0));
    }

    #[test]
    fn zero_time_does_not_divide_by_zero_or_discard_bytes() {
        let mut tracker = NetworkTracker::default();
        let t = Instant::now();
        tracker.observe(counters(1, 100, 200), t);
        assert_eq!(tracker.observe(counters(1, 150, 300), t).download_bps, None);
        let sample = tracker.observe(counters(1, 200, 400), t + Duration::from_secs(1));
        assert_eq!(sample.download_bps, Some(100.0));
        assert_eq!(sample.upload_bps, Some(200.0));
    }

    #[test]
    fn long_gap_rebases_and_does_not_count_unobserved_interval() {
        let mut tracker = NetworkTracker::default();
        let t = Instant::now();
        tracker.observe(counters(1, 0, 0), t);
        let sample = tracker.observe(counters(1, 1_000_000, 2_000), t + Duration::from_secs(31));
        assert_eq!(sample.download_bps, None);
        assert_eq!(sample.received_delta, 0);
        assert_eq!(
            tracker
                .observe(counters(1, 1_000_100, 2_000), t + Duration::from_secs(32))
                .download_bps,
            Some(100.0)
        );
    }

    #[test]
    fn explicit_reset_discards_old_counter_baseline() {
        let mut tracker = NetworkTracker::default();
        let t = Instant::now();
        tracker.observe(counters(1, 100, 200), t);
        tracker.reset();
        assert_eq!(
            tracker
                .observe(counters(1, 5_000, 6_000), t + Duration::from_secs(1))
                .download_bps,
            None
        );
    }

    #[test]
    fn unchanged_counters_are_valid_zero_traffic() {
        let mut tracker = NetworkTracker::default();
        let t = Instant::now();
        tracker.observe(counters(1, 123, 456), t);
        let sample = tracker.observe(counters(1, 123, 456), t + Duration::from_secs(1));
        assert_eq!(sample.download_bps, Some(0.0));
        assert_eq!(sample.upload_bps, Some(0.0));
    }

    #[test]
    fn cpu_subtracts_idle_once_from_kernel_plus_user() {
        let mut tracker = CpuTracker::default();
        let t = Instant::now();
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 400,
                    kernel: 600,
                    user: 200
                },
                t
            ),
            None
        );
        // Delta: idle 50, kernel 80 (including idle), user 20 => 50% busy.
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 450,
                    kernel: 680,
                    user: 220
                },
                t + Duration::from_secs(1)
            ),
            Some(50.0)
        );
    }

    #[test]
    fn cpu_zero_total_reset_and_invalid_idle_are_not_valid_zero_usage() {
        let t = Instant::now();
        let mut tracker = CpuTracker::default();
        let baseline = CpuTimes {
            idle: 10,
            kernel: 20,
            user: 5,
        };
        tracker.observe(baseline, t);
        assert_eq!(tracker.observe(baseline, t + Duration::from_secs(1)), None);
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 1,
                    kernel: 2,
                    user: 1
                },
                t + Duration::from_secs(2)
            ),
            None
        );
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 100,
                    kernel: 4,
                    user: 2
                },
                t + Duration::from_secs(3)
            ),
            None
        );
    }

    #[test]
    fn cpu_sleep_and_explicit_reset_require_a_new_baseline() {
        let t = Instant::now();
        let mut tracker = CpuTracker::default();
        tracker.observe(
            CpuTimes {
                idle: 0,
                kernel: 0,
                user: 0,
            },
            t,
        );
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 10,
                    kernel: 20,
                    user: 20
                },
                t + Duration::from_secs(31)
            ),
            None
        );
        tracker.reset();
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 20,
                    kernel: 40,
                    user: 40
                },
                t + Duration::from_secs(32)
            ),
            None
        );
    }

    #[test]
    fn cpu_zero_timestamp_keeps_original_baseline() {
        let t = Instant::now();
        let mut tracker = CpuTracker::default();
        tracker.observe(
            CpuTimes {
                idle: 10,
                kernel: 20,
                user: 0,
            },
            t,
        );
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 20,
                    kernel: 50,
                    user: 10
                },
                t
            ),
            None
        );
        assert_eq!(
            tracker.observe(
                CpuTimes {
                    idle: 30,
                    kernel: 50,
                    user: 10
                },
                t + Duration::from_secs(1)
            ),
            Some(50.0)
        );
    }
}
