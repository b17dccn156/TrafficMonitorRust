use crate::storage;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

const MAX_DAYS: usize = 400;
pub const CSV_HEADER: &str = "date,download_bytes,upload_bytes\n";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DailyTraffic {
    pub download: u64,
    pub upload: u64,
}

pub struct HistoryStore {
    path: PathBuf,
    days: BTreeMap<String, DailyTraffic>,
    dirty: bool,
}

impl HistoryStore {
    pub fn load(path: &Path) -> io::Result<Self> {
        let days = match storage::read_bounded(path, 256 * 1024) {
            Ok(text) => Self::parse(&text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        let mut store = Self {
            path: path.to_owned(),
            days,
            dirty: false,
        };
        store.trim();
        Ok(store)
    }

    pub fn add(&mut self, date: &str, download: u64, upload: u64) {
        if !valid_date(date) || (download == 0 && upload == 0) {
            return;
        }
        let day = self.days.entry(date.to_owned()).or_default();
        day.download = day.download.saturating_add(download);
        day.upload = day.upload.saturating_add(upload);
        self.dirty = true;
        self.trim();
    }

    pub fn today(&self, date: &str) -> DailyTraffic {
        self.days.get(date).copied().unwrap_or_default()
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        storage::write_atomic(&self.path, self.to_csv().as_bytes())?;
        self.dirty = false;
        Ok(())
    }

    pub fn export(&self, destination: &Path) -> io::Result<()> {
        storage::write_atomic(destination, self.to_csv().as_bytes())
    }

    fn to_csv(&self) -> String {
        let mut csv = String::with_capacity(self.days.len() * 60 + CSV_HEADER.len());
        csv.push_str(CSV_HEADER);
        for (date, day) in &self.days {
            use std::fmt::Write;
            let _ = writeln!(csv, "{date},{},{}", day.download, day.upload);
        }
        csv
    }

    fn trim(&mut self) {
        while self.days.len() > MAX_DAYS {
            self.days.pop_first();
            self.dirty = true;
        }
    }

    fn parse(csv: &str) -> io::Result<BTreeMap<String, DailyTraffic>> {
        let invalid = || {
            io::Error::new(io::ErrorKind::InvalidData, "Invalid traffic-history.csv; original file preserved. Close the app and repair or rename this file.")
        };
        let mut lines = csv.lines();
        if lines.next().map(str::trim) != Some(CSV_HEADER.trim()) {
            return Err(invalid());
        }
        let mut result = BTreeMap::new();
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let mut fields = line.split(',');
            let date = fields.next().ok_or_else(invalid)?;
            if !valid_date(date) {
                return Err(invalid());
            }
            let download = fields
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(invalid)?;
            let upload = fields
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(invalid)?;
            if fields.next().is_some()
                || result
                    .insert(date.to_owned(), DailyTraffic { download, upload })
                    .is_some()
            {
                return Err(invalid());
            }
        }
        Ok(result)
    }
}

fn valid_date(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || b.iter()
            .enumerate()
            .any(|(i, v)| i != 4 && i != 7 && !v.is_ascii_digit())
    {
        return false;
    }
    let year = value[..4].parse::<u32>().unwrap_or(0);
    let month = value[5..7].parse::<u32>().unwrap_or(0);
    let day = value[8..].parse::<u32>().unwrap_or(0);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    year >= 1601 && day >= 1 && day <= days
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_preserves_daily_totals_across_restart_and_clock_change() {
        let dir = std::env::temp_dir().join(format!("tm-rust-history-test-{}", std::process::id()));
        let path = dir.join("traffic.csv");
        let mut store = HistoryStore::load(&path).unwrap();
        store.add("2026-12-24", 100, 50);
        store.add("2026-12-25", 200, 25);
        store.add("2026-12-24", 10, 5);
        store.flush().unwrap();
        let restored = HistoryStore::load(&path).unwrap();
        assert_eq!(
            restored.today("2026-12-24"),
            DailyTraffic {
                download: 110,
                upload: 55
            }
        );
        assert_eq!(restored.today("2026-12-25").download, 200);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn corrupt_history_is_rejected_instead_of_silently_overwritten() {
        assert!(HistoryStore::parse("date,download_bytes,upload_bytes\n2026-02-30,1,2\n").is_err());
        assert!(
            HistoryStore::parse("date,download_bytes,upload_bytes\n2026-12-24,-1,2\n").is_err()
        );
        assert!(HistoryStore::parse(
            "date,download_bytes,upload_bytes\n2026-12-24,1,2\n2026-12-24,3,4\n"
        )
        .is_err());
        assert!(HistoryStore::parse("\u{feff}unknown header").is_err());
    }
    #[test]
    fn export_contains_unflushed_totals_and_keeps_persistence_independent() {
        let dir = std::env::temp_dir().join(format!("tm-rust-export-test-{}", std::process::id()));
        let path = dir.join("traffic.csv");
        let export = dir.join("exports/copy.csv");
        let mut store = HistoryStore::load(&path).unwrap();
        store.add("2026-12-24", 123, 456);
        store.export(&export).unwrap();
        assert!(!path.exists());
        assert_eq!(
            HistoryStore::load(&export)
                .unwrap()
                .today("2026-12-24")
                .download,
            123
        );
        store.flush().unwrap();
        store.add("2026-12-24", 100, 1);
        store.flush().unwrap();
        assert_eq!(
            HistoryStore::load(&export)
                .unwrap()
                .today("2026-12-24")
                .download,
            123
        );
        assert_eq!(
            HistoryStore::load(&path)
                .unwrap()
                .today("2026-12-24")
                .download,
            223
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn dates_validate_leap_year_and_unicode_without_panicking() {
        assert!(valid_date("2024-02-29"));
        assert!(!valid_date("2100-02-29"));
        assert!(!valid_date("日本語---"));
        assert!(!valid_date("2026-00-01"));
    }
    #[test]
    fn history_memory_is_bounded_and_counters_saturate() {
        let mut store = HistoryStore {
            path: PathBuf::new(),
            days: BTreeMap::new(),
            dirty: false,
        };
        for year in 2020..2023 {
            for month in 1..=12 {
                for day in 1..=28 {
                    store.add(&format!("{year}-{month:02}-{day:02}"), 1, 1);
                }
            }
        }
        assert_eq!(store.days.len(), MAX_DAYS);
        store.add("2026-12-24", u64::MAX, 2);
        store.add("2026-12-24", 1, 2);
        assert_eq!(store.today("2026-12-24").download, u64::MAX);
    }
}
