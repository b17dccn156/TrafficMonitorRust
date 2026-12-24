#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use traffic_monitor_rs::{config::Settings, platform};
    if let Err(error) = platform::ui::run(Settings::load()) {
        platform::show_error(&error);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Traffic Monitor Rust is a native Windows 10/11 application.\nThe portable core and its unit tests can be built on this platform.");
}
