use crate::{model::AdapterSelection, storage, i18n::Language};
use std::{io, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarRateUnit {
    AutoBytes, AutoBits, Bps, Kbps, Mbps, Gbps,
    KBps, MBps, GBps, KiBps, MiBps, GiBps,
}
impl TaskbarRateUnit {
    pub const ALL: [Self; 12] = [
        Self::AutoBytes, Self::AutoBits, Self::Bps, Self::Kbps, Self::Mbps,
        Self::Gbps, Self::KBps, Self::MBps, Self::GBps, Self::KiBps,
        Self::MiBps, Self::GiBps,
    ];
    pub const LABELS: [&'static str; 12] = [
        "Auto B/s (binary)", "Auto bps (decimal)", "bps", "Kbps", "Mbps",
        "Gbps", "kB/s", "MB/s", "GB/s", "KiB/s", "MiB/s", "GiB/s",
    ];
    pub fn from_index(index: usize) -> Option<Self> { Self::ALL.get(index).copied() }
    pub fn index(self) -> usize { Self::ALL.iter().position(|x| *x == self).unwrap_or(0) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub interval_ms: u32,
    pub selection: AdapterSelection,
    pub adapter_guid: Option<String>,
    pub compact: bool,
    pub always_on_top: bool,
    pub show_graph: bool,
    pub bits: bool,
    pub taskbar_rate_unit: TaskbarRateUnit,
    pub theme: Theme,
    pub language: Language,
    pub x: i32,
    pub y: i32,
    pub dock: bool,
    pub show_taskbar: bool,
    pub taskbar_transparent: bool,
    pub taskbar_metrics: u8,
    pub taskbar_font_size: u8,
    pub taskbar_font: String,
    pub weather_city: String,
    pub fahrenheit: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_ms: 1000,
            selection: AdapterSelection::Auto,
            adapter_guid: None,
            compact: false,
            always_on_top: true,
            show_graph: true,
            bits: false,
            taskbar_rate_unit: TaskbarRateUnit::AutoBytes,
            theme: Theme::Dark,
            language: Language::English,
            x: i32::MIN,
            y: i32::MIN,
            dock: false,
            show_taskbar: true,
            taskbar_transparent: true,
            taskbar_metrics: 15,
            taskbar_font_size: 13,
            taskbar_font: "Auto".into(),
            weather_city: String::new(),
            fahrenheit: false,
        }
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(root) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        PathBuf::from(root).join("TrafficMonitorRust")
    } else if let Some(root) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        PathBuf::from(root).join("TrafficMonitorRust")
    } else {
        std::env::temp_dir().join("TrafficMonitorRust")
    }
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = storage::read_bounded(&data_dir().join("settings.ini"), 16 * 1024)
            .map(|contents| Self::parse(&contents))
            .unwrap_or_default();
        // A bare LUID from an older/manual config is not a durable preference.
        // Only restore a manual adapter when its persistent GUID is present.
        if settings.adapter_guid.is_none() {
            settings.selection = AdapterSelection::Auto;
        }
        settings
    }

    pub fn save(&self) -> io::Result<()> {
        storage::write_atomic(
            &data_dir().join("settings.ini"),
            self.serialize().as_bytes(),
        )
    }

    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "interval_ms" => {
                    if let Ok(interval @ (250 | 500 | 1000 | 2000)) = value.parse() {
                        settings.interval_ms = interval;
                    }
                }
                "adapter_luid" => {
                    if let Ok(id) = value.parse::<u64>() {
                        settings.selection = if id == 0 {
                            AdapterSelection::Auto
                        } else {
                            AdapterSelection::Interface(id)
                        };
                    }
                }
                "adapter_guid" => settings.adapter_guid = normalize_guid(value),
                "compact" => parse_bool(value, &mut settings.compact),
                "always_on_top" => parse_bool(value, &mut settings.always_on_top),
                "show_graph" => parse_bool(value, &mut settings.show_graph),
                "bits" => parse_bool(value, &mut settings.bits),
                "taskbar_rate_unit" => { if let Ok(i) = value.parse::<usize>() { if let Some(u) = TaskbarRateUnit::from_index(i) { settings.taskbar_rate_unit = u; } } },
                "dock" => parse_bool(value, &mut settings.dock),
                "show_taskbar" => parse_bool(value, &mut settings.show_taskbar),
                "taskbar_transparent" => parse_bool(value, &mut settings.taskbar_transparent),
                "taskbar_metrics" => { if let Ok(mask) = value.parse::<u8>() { settings.taskbar_metrics = mask & 127; } }
                "taskbar_font_size" => { if let Ok(size @ 9..=22) = value.parse::<u8>() { settings.taskbar_font_size = size; } }
                "taskbar_font" => { if valid_font(value) { settings.taskbar_font = value.to_string(); } }
                "language" => { if let Some(lang) = Language::from_tag(value) { settings.language = lang; } }
                "weather_city" => { if valid_city(value) { settings.weather_city = value.to_string(); } }
                "fahrenheit" => parse_bool(value, &mut settings.fahrenheit),
                "theme" if value == "light" => settings.theme = Theme::Light,
                "theme" if value == "dark" => settings.theme = Theme::Dark,
                "x" => {
                    if let Ok(x) = value.parse() {
                        settings.x = x;
                    }
                }
                "y" => {
                    if let Ok(y) = value.parse() {
                        settings.y = y;
                    }
                }
                _ => {}
            }
        }
        settings
    }

    pub fn serialize(&self) -> String {
        let luid = match self.selection {
            AdapterSelection::Auto => 0,
            AdapterSelection::Interface(id) => id,
        };
        let theme = match self.theme {
            Theme::Dark => "dark",
            Theme::Light => "light",
        };
        format!(
            "# Traffic Monitor Rust settings; change while the app is closed.\n# adapter_luid=0 selects one interface automatically. Manual choice is restored by GUID.\ninterval_ms={}\nadapter_luid={}\nadapter_guid={}\ncompact={}\nalways_on_top={}\nshow_graph={}\nbits={}\ntaskbar_rate_unit={}\ntheme={}\nlanguage={}\nx={}\ny={}\ndock={}\nshow_taskbar={}\ntaskbar_transparent={}\ntaskbar_metrics={}\ntaskbar_font_size={}\ntaskbar_font={}\nweather_city={}\nfahrenheit={}\n",
            self.interval_ms, luid, self.adapter_guid.as_deref().unwrap_or(""), self.compact, self.always_on_top, self.show_graph, self.bits, self.taskbar_rate_unit.index(), theme, self.language.tag(), self.x, self.y, self.dock, self.show_taskbar, self.taskbar_transparent, self.taskbar_metrics, self.taskbar_font_size, self.taskbar_font, self.weather_city, self.fahrenheit
        )
    }
}

/// Max LF_FACESIZE is 32 UTF-16 units including NUL. Prevent malformed INI fields.
pub fn valid_font(name: &str) -> bool {
    let len = name.encode_utf16().count();
    (1..=31).contains(&len) && name == name.trim() &&
        !name.chars().any(|ch| ch.is_control() || ch == '=')
}

pub fn valid_city(value: &str) -> bool {
    value.chars().count() <= 90 && !value.chars().any(|c| c == '\n' || c == '\r' || c == '=') &&
        !value.chars().any(|c| c.is_control())
}

pub fn temperature(value: f64, fahrenheit: bool) -> f64 {
    if fahrenheit { value * 1.8 + 32.0 } else { value }
}

fn normalize_guid(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    for (index, byte) in bytes.iter().enumerate() {
        if [8, 13, 18, 23].contains(&index) {
            if *byte != b'-' {
                return None;
            }
        } else if !byte.is_ascii_hexdigit() {
            return None;
        }
    }
    Some(value.to_ascii_lowercase())
}

fn parse_bool(text: &str, output: &mut bool) {
    match text {
        "true" | "1" => *output = true,
        "false" | "0" => *output = false,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_preserves_large_luid_and_negative_monitor_position() {
        let input = Settings {
            selection: AdapterSelection::Interface(u64::MAX),
            x: -1920,
            y: 25,
            bits: true,
            theme: Theme::Light,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&input.serialize()), input);
    }

    #[test]
    fn weather_settings_roundtrip_and_conversion() {
        let data = Settings { weather_city: "Osaka, Japan".into(), fahrenheit: true, taskbar_metrics: 127, ..Settings::default() };
        assert_eq!(Settings::parse(&data.serialize()), data);
        assert!((temperature(0.0, true) - 32.0).abs() < 0.001);
        assert!((temperature(100.0, true) - 212.0).abs() < 0.001);
        assert_eq!(temperature(35.0, false), 35.0);
    }
    #[test]
    fn taskbar_setting_is_persistent_and_on_by_default() {
        assert!(Settings::default().show_taskbar);
        // Respect an explicit opt-out from settings.ini, including old installs.
        let disabled = Settings { show_taskbar: false, ..Settings::default() };
        assert_eq!(Settings::parse(&disabled.serialize()), disabled);
        assert!(Settings::parse("").show_taskbar);
    }
    #[test]
    fn corrupt_or_extreme_settings_do_not_create_busy_loop() {
        let settings = Settings::parse(
            "interval_ms=0\nx=999999999999\ncompact=perhaps\nadapter_luid=-5\nunknown=ignored",
        );
        assert_eq!(settings, Settings::default());
    }
    #[test]
    fn persistent_guid_is_canonical_and_rejects_invalid_identity() {
        let settings =
            Settings::parse("adapter_luid=123\nadapter_guid=01234567-89AB-CDEF-0123-456789ABCDEF");
        assert_eq!(
            settings.adapter_guid.as_deref(),
            Some("01234567-89ab-cdef-0123-456789abcdef")
        );
        assert_eq!(Settings::parse(&settings.serialize()), settings);
        assert_eq!(
            Settings::parse("adapter_guid=not-a-guid").adapter_guid,
            None
        );
    }
}

#[cfg(test)]
mod rate_setting_tests {
    use super::*;
    #[test]
    fn persisted_rate_selection_and_out_of_range() {
        for value in TaskbarRateUnit::ALL {
            let settings = Settings { taskbar_rate_unit: value, ..Settings::default() };
            assert_eq!(Settings::parse(&settings.serialize()), settings);
        }
        assert_eq!(Settings::parse("taskbar_rate_unit=100").taskbar_rate_unit, TaskbarRateUnit::AutoBytes);
    }
}

#[cfg(test)]
mod locale_font_tests {
    use super::*;
    #[test]
    fn languages_and_custom_fonts_roundtrip() {
        for lang in Language::ALL {
            let options = Settings { language: lang, taskbar_font: "Noto Sans CJK JP".into(), ..Settings::default() };
            assert_eq!(Settings::parse(&options.serialize()), options);
        }
        assert_eq!(Settings::default().language, Language::English);
    }
    #[test]
    fn font_family_is_sanitized_and_older_config_is_readable() {
        assert!(valid_font("游ゴシック"));
        assert!(valid_font("Segoe UI"));
        assert!(!valid_font(""));
        assert!(!valid_font("Bad\nfont"));
        assert!(!valid_font("Bad=font"));
        assert!(!valid_font(&"a".repeat(32)));
        assert_eq!(Settings::parse("taskbar_font=Consolas").taskbar_font, "Consolas");
        assert_eq!(Settings::parse("language=garbage").language, Language::English);
    }
}
