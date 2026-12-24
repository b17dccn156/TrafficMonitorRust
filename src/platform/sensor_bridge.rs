//! Direct LibreHardwareMonitorLib.dll CPU sensor reader, hosted by a tiny .NET
//! helper started elevated on demand. The GUI itself stays unelevated.
//!
//! ShellExecuteEx("runas") cannot redirect stdin/stdout, so the elevated
//! helper sends measurements to a loopback-only, short-lived TCP listener.
//! No sensor log or periodic disk-backed mailbox is created. The listener
//! never binds to a non-loopback interface and accepts no privileged commands.
use std::io::Read;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
use windows_sys::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteExW, SHELLEXECUTEINFOW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NOASYNC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Sample {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
}

fn parse_value(text: &str) -> Option<f64> {
    let value = text.trim().parse::<f64>().ok()?;
    (value.is_finite() && (-20.0..150.0).contains(&value)).then_some(value)
}

fn parse_reply(line: &str) -> Result<Sample, String> {
    let mut fields = line.trim().split('|');
    match fields.next() {
        Some("OK") => {
            let cpu = fields.next().ok_or("Missing CPU field")?;
            let gpu = fields.next().ok_or("Missing GPU field")?;
            if fields.next().is_some() { return Err("Extra sensor fields".into()); }
            Ok(Sample { cpu: parse_value(cpu), gpu: parse_value(gpu) })
        }
        Some("ERR") => Err(fields.next().unwrap_or("Sensor library failed").to_owned()),
        _ => Err("Unexpected sensor service response".into()),
    }
}

fn service_candidates(executable: &Path) -> Vec<PathBuf> {
    let mut paths = vec![executable.with_file_name("TrafficMonitorRustSensorService.exe")];
    if let Some(release) = executable.parent() {
        if release.file_name().is_some_and(|n| n.to_str().is_some_and(|n| n.eq_ignore_ascii_case("release"))) {
            if let Some(target) = release.parent() {
                if target.file_name().is_some_and(|n| n.to_str().is_some_and(|n| n.eq_ignore_ascii_case("target"))) {
                    if let Some(root) = target.parent() {
                        paths.push(root.join("dist").join("TrafficMonitorRustSensorService.exe"));
                    }
                }
            }
        }
    }
    paths
}

fn service_executable() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let candidates = service_candidates(&exe);
    candidates.iter().find(|p| p.is_file()).cloned().ok_or_else(||
        format!("Elevated sensor service missing. Expected {}. Build using build-release.bat; keep all dist files together.",
            candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(" or ")))
}

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain(Some(0)).collect()
}

fn start_elevated(executable: &Path, parameters: &str) -> Result<HANDLE, String> {
    // ShellExecuteEx is called on the background sensor thread, not the UI.
    // COM initialization is required for shell extensions on some Windows builds.
    let hr = unsafe {
        CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32)
    };
    if hr < 0 { return Err(format!("Cannot initialize COM for sensor elevation: 0x{:08X}", hr as u32)); }
    let result = (|| {
        let file = wide(executable.as_os_str());
        let args = wide(std::ffi::OsStr::new(parameters));
        let parent = executable.parent().map(|p| wide(p.as_os_str()));
        let mut info: SHELLEXECUTEINFOW = unsafe { zeroed() };
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = windows_sys::w!("runas");
        info.lpFile = file.as_ptr();
        info.lpParameters = args.as_ptr();
        info.lpDirectory = parent.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());
        info.nShow = SW_HIDE;
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            let code = unsafe { GetLastError() };
            return Err(if code == 1223 {
                "User canceled UAC elevation for the CPU sensor service".into()
            } else {
                format!("Cannot elevate CPU sensor service (Win32 error {code})")
            });
        }
        if info.hProcess.is_null() {
            return Err("UAC succeeded but no CPU sensor process handle was returned".into());
        }
        Ok(info.hProcess)
    })();
    unsafe { CoUninitialize() };
    result
}

pub struct SensorBridge {
    process: HANDLE,
    listener: TcpListener,
    stream: Option<TcpStream>,
    session: String,
    authenticated: bool,
    incoming: Vec<u8>,
    latest: Option<(Sample, Instant)>,
    cold_start: bool,
}

impl SensorBridge {
    pub fn start(cpu: bool, gpu: bool) -> Result<Self, String> {
        let exe = service_executable()?;
        // Ephemeral localhost port: no network exposure or persistent listener.
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("Cannot start local CPU sensor channel: {e}"))?;
        listener.set_nonblocking(true)
            .map_err(|e| format!("Cannot configure CPU sensor channel: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let pid = std::process::id();
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?.as_nanos();
        let session = format!("{nanos:032x}{pid:08x}");
        // The session value identifies this invocation. It is NOT a security
        // boundary: only temperature measurements arrive from localhost.
        let args = format!("--service {pid} {session} {port} {} {}",
            if cpu { 1 } else { 0 }, if gpu { 1 } else { 0 });
        let process = start_elevated(&exe, &args)?;
        Ok(Self {
            process, listener, stream: None, session, authenticated: false,
            incoming: Vec::with_capacity(512), latest: None, cold_start: true,
        })
    }

    fn poll(&mut self) -> Result<(), String> {
        if self.stream.is_none() {
            match self.listener.accept() {
                Ok((stream, address)) => {
                    if !address.ip().is_loopback() {
                        return Err("CPU sensor channel rejected a non-local peer".into());
                    }
                    stream.set_nonblocking(true)
                        .map_err(|e| format!("Cannot configure CPU sensor connection: {e}"))?;
                    self.stream = Some(stream);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(format!("CPU sensor connection failed: {error}")),
            }
        }
        let mut buffer = [0u8; 1024];
        loop {
            let received = match self.stream.as_mut().expect("connected stream").read(&mut buffer) {
                Ok(0) => return Err("CPU sensor service disconnected".into()),
                Ok(n) => n,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(format!("CPU sensor stream error: {error}")),
            };
            self.incoming.extend_from_slice(&buffer[..received]);
            if self.incoming.len() > 8192 {
                return Err("CPU sensor response exceeded 8192 bytes".into());
            }
            while let Some(end) = self.incoming.iter().position(|&c| c == b'\n') {
                let bytes: Vec<u8> = self.incoming.drain(..=end).collect();
                let line = std::str::from_utf8(&bytes[..bytes.len() - 1])
                    .map_err(|_| "Invalid UTF-8 from CPU sensor service")?
                    .trim_end_matches('\r');
                if !self.authenticated {
                    if line != format!("HELLO|{}", self.session) {
                        return Err("CPU sensor session mismatch".into());
                    }
                    self.authenticated = true;
                } else {
                    let sample = parse_reply(line)?;
                    self.latest = Some((sample, Instant::now()));
                }
            }
        }
        Ok(())
    }

    pub fn sample(&mut self) -> Result<Sample, String> {
        let timeout = if self.cold_start { Duration::from_secs(90) } else { Duration::from_secs(3) };
        self.cold_start = false;
        let started = Instant::now();
        loop {
            self.poll()?;
            if let Some((sample, at)) = self.latest {
                if at.elapsed() < Duration::from_secs(20) {
                    return Ok(sample);
                }
            }
            if unsafe { WaitForSingleObject(self.process, 0) } == 0 {
                return Err("Elevated sensor helper stopped. Verify the DLL files and UAC permission.".into());
            }
            if started.elapsed() >= timeout {
                return Err("CPU sensor helper did not return a recent reading".into());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

impl Drop for SensorBridge {
    fn drop(&mut self) {
        // A closed socket asks the sensor service to release driver handles.
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if unsafe { WaitForSingleObject(self.process, 3000) } != 0 {
            unsafe { TerminateProcess(self.process, 0) };
            unsafe { WaitForSingleObject(self.process, 1000) };
        }
        unsafe { CloseHandle(self.process) };
    }
}

pub fn diagnostic() -> String {
    "CPU temperature: LibreHardwareMonitorLib.dll (CPU Core Tctl/Tdie preferred).\n\n\
     The application starts TrafficMonitorRustSensorService.exe on demand.\n\
     Hardware access may trigger a Windows UAC confirmation.\n\
     All sensor updates are exchanged in memory over a localhost connection.\n\
     No persistent logs or recurring sensor files are written.\n\
     For on-demand troubleshooting, run scripts\\probe-direct-sensor.bat in a console."
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_cpu_temperature_and_unavailable_sensor() {
        assert_eq!(parse_reply("OK|80.75|-\n").unwrap(),
            Sample { cpu: Some(80.75), gpu: None });
        assert_eq!(parse_reply("OK|-|46.00\n").unwrap(),
            Sample { cpu: None, gpu: Some(46.0) });
        assert!(parse_reply("ERR|Driver unavailable").is_err());
        assert!(parse_reply("OK|99|11|unexpected").is_err());
    }
    #[test]
    fn elevated_service_is_located_beside_the_app() {
        let paths = service_candidates(Path::new(r"C:\Work\dist\TrafficMonitorRust.exe"));
        assert!(paths[0].to_string_lossy().ends_with("TrafficMonitorRustSensorService.exe"));
        assert_eq!(paths.len(), 1);
        let from_target = service_candidates(&Path::new("project").join("target").join("release")
            .join("traffic-monitor-rs.exe"));
        assert_eq!(from_target[1], Path::new("project").join("dist")
            .join("TrafficMonitorRustSensorService.exe"));
    }
}
