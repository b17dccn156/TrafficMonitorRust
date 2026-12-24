//! Optional Open-Meteo geocoding and current temperature.
//! HTTPS is delegated to Windows' bundled curl.exe on a background thread.
//! No shell, API key, location permission, or additional Rust dependency.
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone, Default)]
pub struct Weather {
    pub query: String,
    pub city: String,
    pub temp_c: Option<f64>,
    pub error: String,
}

#[derive(Debug, Clone)]
struct Location { city: String, latitude: f64, longitude: f64 }

pub fn background(shared: Arc<Mutex<Weather>>, stop: Arc<AtomicBool>) {
    let mut previous = String::new();
    let mut location: Option<Location> = None;
    let mut last = Instant::now() - Duration::from_secs(1800);
    while !stop.load(Ordering::Acquire) {
        let query = shared.lock().map(|w| w.query.clone()).unwrap_or_default();
        if query != previous {
            previous = query.clone();
            location = None;
            last = Instant::now() - Duration::from_secs(1800);
            if let Ok(mut w) = shared.lock() { w.city.clear(); w.temp_c = None; w.error.clear(); }
        }
        if !query.is_empty() && last.elapsed() >= Duration::from_secs(900) {
            last = Instant::now();
            if location.is_none() {
                location = find_city(&query);
            }
            let result = location.as_ref().and_then(|p| current_temperature(p.latitude, p.longitude));
            if let Ok(mut w) = shared.lock() {
                // Never publish an outdated response after user changes the city.
                if w.query == query {
                    w.city = location.as_ref().map(|p| p.city.clone()).unwrap_or_default();
                    w.temp_c = result;
                    w.error = if location.is_none() { "City not found, check spelling or network".into() }
                        else if result.is_none() { "Weather unavailable; retry in 15 minutes".into() }
                        else { String::new() };
                }
            }
        }
        // A short bounded sleep allows prompt exit without polling weather APIs.
        for _ in 0..10 {
            if stop.load(Ordering::Acquire) { return; }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn https_get(url: &str) -> Option<String> {
    let output = Command::new("curl.exe")
        .args(["--fail", "--silent", "--show-error", "--location", "--max-redirs", "2", "--connect-timeout", "3", "--max-time", "6", "--max-filesize", "65536", url])
        .creation_flags(CREATE_NO_WINDOW)
        .output().ok()?;
    if !output.status.success() || output.stdout.len() > 65536 { return None; }
    String::from_utf8(output.stdout).ok()
}

fn encode_query(input: &str) -> String {
    let mut result = String::new();
    for c in input.as_bytes() {
        if c.is_ascii_alphanumeric() || b"-._~".contains(c) { result.push(*c as char); }
        else { result.push_str(&format!("%{c:02X}")); }
    }
    result
}

fn find_city(query: &str) -> Option<Location> {
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=en&format=json", encode_query(query));
    parse_location(&https_get(&url)?)
}

fn current_temperature(lat: f64, lon: f64) -> Option<f64> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) { return None; }
    let url = format!("https://api.open-meteo.com/v1/forecast?latitude={lat:.5}&longitude={lon:.5}&current=temperature_2m&temperature_unit=celsius");
    let body = https_get(&url)?;
    let current = body.split_once("\"current\":")?.1;
    let value = get_number(current, "temperature_2m")?;
    if value.is_finite() && (-100.0..=70.0).contains(&value) { Some(value) } else { None }
}

fn parse_location(json: &str) -> Option<Location> {
    // Inspect only the first result object. API response is bounded to 64 KiB.
    let first = json.split_once("\"results\"")?.1;
    let first = first.split_once('{')?.1;
    let obj = first.split_once('}')?.0;
    let name = get_string(obj, "name")?;
    let country = get_string(obj, "country_code").unwrap_or_default();
    let city = if country.is_empty() { name } else { format!("{name}, {country}") };
    Some(Location { city, latitude: get_number(obj, "latitude")?, longitude: get_number(obj, "longitude")? })
}

fn get_number(s: &str, key: &str) -> Option<f64> {
    let tail = s.split_once(&format!("\"{key}\""))?.1;
    let text = tail.split_once(':')?.1.trim_start();
    let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E')).unwrap_or(text.len());
    text[..end].parse().ok()
}

fn get_string(s: &str, key: &str) -> Option<String> {
    let tail = s.split_once(&format!("\"{key}\""))?.1;
    let text = tail.split_once(':')?.1.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut it = text.chars();
    while let Some(c) = it.next() {
        if c == '"' { return Some(out); }
        if c == '\\' {
            match it.next()? {
                '"' => out.push('"'), '\\' => out.push('\\'), '/' => out.push('/'),
                'n' => out.push(' '), 't' => out.push(' '),
                // Names with unicode escapes fall back to the API's English names.
                _ => return None,
            }
        } else { out.push(c); }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn geocode_and_weather_parse() {
        let json = r#"{"results":[{"id":1,"name":"Osaka","latitude":34.69,"longitude":135.5,"country_code":"JP"}]}"#;
        let loc = parse_location(json).unwrap();
        assert_eq!(loc.city, "Osaka, JP");
        assert_eq!(loc.latitude, 34.69);
        assert_eq!(get_number(r#"{"current":{"temperature_2m":-1.5}}"#, "temperature_2m"), Some(-1.5));
        assert_eq!(encode_query("Hà Nội, Vietnam"), "H%C3%A0%20N%E1%BB%99i%2C%20Vietnam");
        assert!(parse_location(r#"{"results":[]}"#).is_none());
    }
}
