//! Optional lightweight NVIDIA temperature fallback, using the installed driver
//! NVML DLL directly (no extra executable, polling process, or bundled driver).
//! Load exclusively from System32 to avoid DLL search-path hijacking.
use std::ffi::c_void;
use std::mem::transmute;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

type Init = unsafe extern "system" fn() -> i32;
type Shutdown = unsafe extern "system" fn() -> i32;
type GetCount = unsafe extern "system" fn(*mut u32) -> i32;
type GetHandle = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
type GetTemperature = unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32;

pub struct NvmlGpu {
    module: *mut c_void,
    shutdown: Shutdown,
    temperature: GetTemperature,
    gpu: *mut c_void,
}

impl NvmlGpu {
    pub fn open() -> Option<Self> {
        // SAFETY: each symbol is loaded from the NVIDIA driver DLL with the
        // published NVML calling convention/signature, and the module stays
        // loaded until the function pointers are no longer used.
        unsafe {
            let module = LoadLibraryExW(
                windows_sys::w!("nvml.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if module.is_null() { return None; }
            let functions = (|| {
                let init: Init = transmute(GetProcAddress(module, b"nvmlInit_v2\0".as_ptr())?);
                let shutdown: Shutdown = transmute(GetProcAddress(module, b"nvmlShutdown\0".as_ptr())?);
                let count: GetCount = transmute(GetProcAddress(module, b"nvmlDeviceGetCount_v2\0".as_ptr())?);
                let handle: GetHandle = transmute(GetProcAddress(module, b"nvmlDeviceGetHandleByIndex_v2\0".as_ptr())?);
                let temp: GetTemperature = transmute(GetProcAddress(module, b"nvmlDeviceGetTemperature\0".as_ptr())?);
                Some((init, shutdown, count, handle, temp))
            })();
            let Some((init, shutdown, count, handle, temperature)) = functions else {
                FreeLibrary(module);
                return None;
            };
            if init() != 0 { FreeLibrary(module); return None; }
            let mut total = 0u32;
            if count(&mut total) == 0 {
                // Pick the first accessible NVML device with a supported GPU
                // core temperature; this is usually the discrete NVIDIA card.
                for index in 0..total.min(16) {
                    let mut gpu = null_mut();
                    if handle(index, &mut gpu) != 0 || gpu.is_null() { continue; }
                    let mut raw = 0u32;
                    if temperature(gpu, 0, &mut raw) == 0 && (1..150).contains(&raw) {
                        return Some(Self { module, shutdown, temperature, gpu });
                    }
                }
            }
            shutdown();
            FreeLibrary(module);
            None
        }
    }

    pub fn read_celsius(&self) -> Option<f64> {
        let mut raw = 0u32;
        // SAFETY: handle and module remain live for this NvmlGpu instance.
        let status = unsafe { (self.temperature)(self.gpu, 0, &mut raw) };
        (status == 0 && (1..150).contains(&raw)).then_some(raw as f64)
    }
}

impl Drop for NvmlGpu {
    fn drop(&mut self) {
        // SAFETY: initialization succeeded and function pointers are from
        // this still-loaded module. Exactly one shutdown for each init.
        unsafe {
            (self.shutdown)();
            FreeLibrary(self.module);
        }
    }
}
