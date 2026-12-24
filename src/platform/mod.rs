mod draw;
mod taskbar;
mod font;
mod nvml;
mod sensor_bridge;
mod weather;
pub mod metrics;
pub mod ui;
pub mod worker;

use crate::config::data_dir;
use std::{io, path::Path};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HINSTANCE};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL,
};

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub fn show_error(text: &str) {
    // SAFETY: allocated UTF-16 buffers outlive this synchronous call; no window ownership.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide("Traffic Monitor Rust").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "TrafficMonitorRust";

struct RegistryKey(HKEY);
impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

pub fn startup_enabled() -> bool {
    let mut key = std::ptr::null_mut();
    // SAFETY: output handle and NUL-terminated paths are valid during each call.
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let key = RegistryKey(key);
        let mut size = 0;
        let mut kind = 0;
        if RegQueryValueExW(
            key.0,
            wide(RUN_VALUE).as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut size,
        ) != ERROR_SUCCESS
            || kind != REG_SZ
            || size > 65536
            || size % 2 != 0
        {
            return false;
        }
        let mut stored = vec![0u16; size as usize / 2 + 1];
        if RegQueryValueExW(
            key.0,
            wide(RUN_VALUE).as_ptr(),
            std::ptr::null(),
            &mut kind,
            stored.as_mut_ptr().cast(),
            &mut size,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let Some(end) = stored.iter().position(|&v| v == 0) else {
            return false;
        };
        let Ok(expected) = startup_command() else {
            return false;
        };
        String::from_utf16_lossy(&stored[..end])
            .eq_ignore_ascii_case(&String::from_utf16_lossy(&expected[..expected.len() - 1]))
    }
}

fn startup_command() -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let executable = std::env::current_exe()?;
    Ok(std::iter::once('"' as u16)
        .chain(executable.as_os_str().encode_wide())
        .chain(['"' as u16, 0])
        .collect())
}

pub fn set_startup(enabled: bool) -> io::Result<()> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: this changes only this app's own HKCU Run value following the user's menu action.
    unsafe {
        let result = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut raw,
            std::ptr::null_mut(),
        );
        if result != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let key = RegistryKey(raw);
        let result = if enabled {
            let command = startup_command()?;
            RegSetValueExW(
                key.0,
                wide(RUN_VALUE).as_ptr(),
                0,
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        } else {
            RegDeleteValueW(key.0, wide(RUN_VALUE).as_ptr())
        };
        if result == ERROR_SUCCESS || (!enabled && result == 2) {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result as i32))
        }
    }
}

fn shell_open(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    struct ComApartment;
    impl Drop for ComApartment {
        fn drop(&mut self) {
            // SAFETY: created only after successful COM initialization on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
    // Shell file associations can use COM extensions; initialize only for this
    // explicit user action, outside any borrowed UI state, as the SDK requires.
    let result = unsafe {
        CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    if result < 0 {
        return Err(io::Error::other(format!(
            "Could not initialize Windows file opening (HRESULT 0x{:08x})",
            result as u32
        )));
    }
    let _apartment = ComApartment;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: Unicode arguments are valid and there are no additional shell parameters.
    let result: HINSTANCE = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(io::Error::other(
            "Windows could not open the file or folder. Use Open data folder to view it manually.",
        ))
    } else {
        Ok(())
    }
}

pub fn open_data_folder() -> io::Result<()> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    shell_open(&dir)
}

pub fn open_export(path: &Path) -> io::Result<()> {
    shell_open(path)
}
